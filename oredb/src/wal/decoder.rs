//! WAL stream decoding: turn the raw WAL byte stream into whole records.
//!
//! Adapted from Neon's `libs/postgres_ffi/src/waldecoder_handler.rs`
//! (https://github.com/neondatabase/neon), Apache License 2.0 — see
//! THIRD_PARTY_NOTICES.md. Changes from the original:
//!   * no bindgen structs: page and record headers are read field by field
//!     (PostgreSQL 16 layout, src/wal/consts.rs)
//!   * a stream may start at any page boundary, not only at a record: the
//!     tail of a record that began before the start is skipped using the
//!     page header's xlp_rem_len (`WalDecoder::at_page_boundary`)
//!   * records come back with both their start and end positions
//!   * the page magic is checked against a version adapter (version.rs),
//!     or used to pick one when the version isn't known yet
//!
//! WAL is a sequence of 8 KiB pages. Every page starts with a header (a
//! longer one at the start of each segment). Records are packed after the
//! header at 8-byte aligned positions and may continue across pages; a
//! continued page says so with XLP_FIRST_IS_CONTRECORD and tells how many
//! bytes of the record are still to come (xlp_rem_len).

use super::consts::*;
use super::version::{self, WalFormat};
use crate::lsn::Lsn;
use bytes::{Buf, BufMut, Bytes, BytesMut};
use std::cmp::min;

#[derive(Debug)]
pub struct WalDecodeError {
    pub msg: String,
    pub lsn: Lsn,
}

impl std::fmt::Display for WalDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "WAL decode error at {}: {}", self.lsn, self.msg)
    }
}

impl std::error::Error for WalDecodeError {}

/// A complete record: where it starts, where the next one starts, its bytes.
pub struct RawRecord {
    pub lsn: Lsn,
    pub end_lsn: Lsn,
    pub data: Bytes,
}

enum State {
    /// at a page boundary at the very start of the stream: the first page
    /// may begin with the tail of an earlier record
    StartOfStream,
    /// skipping `remaining` bytes of a record that started before the stream
    SkippingContinuation { remaining: u32 },
    WaitingForRecord,
    ReassemblingRecord { recordbuf: BytesMut, contlen: u32, start: Lsn },
    SkippingEverything { skip_until_lsn: Lsn },
}

pub struct WalDecoder {
    lsn: Lsn,
    seg_size: u64,
    format: Option<&'static dyn WalFormat>,
    inputbuf: BytesMut,
    state: State,
}

struct PageHeader {
    magic: u16,
    info: u16,
    pageaddr: u64,
    rem_len: u32,
}

impl WalDecoder {
    /// Decode a stream whose first byte is the first byte of a record.
    /// `format`: the server's WAL format, or None to detect it from the
    /// first page header.
    pub fn at_record(lsn: Lsn, seg_size: u64, format: Option<&'static dyn WalFormat>) -> WalDecoder {
        WalDecoder { lsn, seg_size, format, inputbuf: BytesMut::new(), state: State::WaitingForRecord }
    }

    /// Decode a stream that starts at a page boundary (any page): records
    /// continued from before the start are skipped.
    pub fn at_page_boundary(lsn: Lsn, seg_size: u64, format: Option<&'static dyn WalFormat>) -> WalDecoder {
        assert_eq!(lsn.page_offset(), 0, "stream must start at a page boundary");
        WalDecoder { lsn, seg_size, format, inputbuf: BytesMut::new(), state: State::StartOfStream }
    }

    /// The WAL format adapter in use (None until the first page header if
    /// it was not given).
    pub fn format(&self) -> Option<&'static dyn WalFormat> {
        self.format
    }

    /// The position of the next byte the decoder expects.
    pub fn lsn(&self) -> Lsn {
        self.lsn
    }

    pub fn feed_bytes(&mut self, buf: &[u8]) {
        self.inputbuf.extend_from_slice(buf);
    }

    fn err<T>(&self, msg: impl Into<String>) -> Result<T, WalDecodeError> {
        Err(WalDecodeError { msg: msg.into(), lsn: self.lsn })
    }

    fn read_page_header(&mut self, long: bool) -> PageHeader {
        let mut b = &self.inputbuf[..];
        let magic = b.get_u16_le();
        let info = b.get_u16_le();
        let _tli = b.get_u32_le();
        let pageaddr = b.get_u64_le();
        let rem_len = b.get_u32_le();
        let size = if long { SIZE_OF_XLOG_LONG_PHD } else { SIZE_OF_XLOG_SHORT_PHD };
        self.inputbuf.advance(size);
        self.lsn += size as u64;
        PageHeader { magic, info, pageaddr, rem_len }
    }

    fn validate_page_header(&self, hdr: &PageHeader, page_lsn: Lsn) -> Result<(), WalDecodeError> {
        let bad = |msg: String| Err(WalDecodeError { msg, lsn: page_lsn });
        let fmt = self.format.expect("format is set before validation");
        if hdr.magic != fmt.page_magic() {
            let actual = match version::for_page_magic(hdr.magic) {
                Some(f) => format!("PostgreSQL {}", f.major()),
                None => "an unknown version".to_string(),
            };
            return bad(format!(
                "page magic {:#06X} ({actual}), expected {:#06X} (PostgreSQL {})",
                hdr.magic,
                fmt.page_magic(),
                fmt.major()
            ));
        }
        if hdr.pageaddr != page_lsn.0 {
            return bad(format!("page header says it is at {}, expected {}", Lsn(hdr.pageaddr), page_lsn));
        }
        let cont = hdr.info & XLP_FIRST_IS_CONTRECORD != 0;
        match &self.state {
            State::StartOfStream => Ok(()),
            State::SkippingContinuation { remaining } => {
                if !cont || hdr.rem_len != *remaining {
                    return bad(format!("expected a continuation of {remaining} bytes, page says {}", hdr.rem_len));
                }
                Ok(())
            }
            State::WaitingForRecord => {
                if cont || hdr.rem_len != 0 {
                    return bad("unexpected XLP_FIRST_IS_CONTRECORD".into());
                }
                Ok(())
            }
            State::ReassemblingRecord { contlen, .. } => {
                if !cont || hdr.rem_len != *contlen {
                    return bad(format!("xlp_rem_len {}, expected {contlen}", hdr.rem_len));
                }
                Ok(())
            }
            State::SkippingEverything { .. } => unreachable!(),
        }
    }

    /// Decode the next complete record, or Ok(None) if more bytes are needed.
    pub fn poll_decode(&mut self) -> Result<Option<RawRecord>, WalDecodeError> {
        loop {
            // page headers, at every page boundary we cross
            if !matches!(self.state, State::SkippingEverything { .. }) && self.lsn.page_offset() == 0 {
                let long = self.lsn.segment_offset(self.seg_size) == 0;
                let need = if long { SIZE_OF_XLOG_LONG_PHD } else { SIZE_OF_XLOG_SHORT_PHD };
                if self.inputbuf.remaining() < need {
                    return Ok(None);
                }
                let page_lsn = self.lsn;
                let hdr = self.read_page_header(long);
                if self.format.is_none() {
                    self.format = Some(version::for_page_magic(hdr.magic).ok_or_else(|| WalDecodeError {
                        msg: format!(
                            "unknown WAL page magic {:#06X}: not a PostgreSQL version oredb supports ({})",
                            hdr.magic,
                            version::supported()
                        ),
                        lsn: page_lsn,
                    })?);
                }
                self.validate_page_header(&hdr, page_lsn)?;
                if let State::StartOfStream = self.state {
                    self.state = if hdr.info & XLP_FIRST_IS_CONTRECORD != 0 && hdr.rem_len > 0 {
                        State::SkippingContinuation { remaining: hdr.rem_len }
                    } else {
                        State::WaitingForRecord
                    };
                }
            }

            // page contents
            match &mut self.state {
                State::StartOfStream => unreachable!("handled with the page header"),
                State::SkippingContinuation { remaining } => {
                    let n = min(*remaining as u64, self.lsn.remaining_in_page()) as usize;
                    if self.inputbuf.remaining() < n {
                        return Ok(None);
                    }
                    self.inputbuf.advance(n);
                    self.lsn += n as u64;
                    *remaining -= n as u32;
                    if *remaining == 0 {
                        // the next record starts at the next 8-byte boundary
                        self.state = State::SkippingEverything { skip_until_lsn: self.lsn.align() };
                    }
                }
                State::WaitingForRecord => {
                    if self.inputbuf.remaining() < 4 {
                        return Ok(None);
                    }
                    let xl_tot_len = (&self.inputbuf[0..4]).get_u32_le();
                    if (xl_tot_len as usize) < SIZE_OF_XLOG_RECORD {
                        return self.err(format!("invalid xl_tot_len {xl_tot_len}"));
                    }
                    let start = self.lsn;
                    let pageleft = self.lsn.remaining_in_page() as u32;
                    if self.inputbuf.remaining() >= xl_tot_len as usize && xl_tot_len <= pageleft {
                        // fast path: the whole record is on this page
                        self.lsn += xl_tot_len as u64;
                        let recordbuf = self.inputbuf.split_to(xl_tot_len as usize).freeze();
                        return Ok(Some(self.complete_record(recordbuf, start)?));
                    }
                    self.state = State::ReassemblingRecord {
                        recordbuf: BytesMut::with_capacity(xl_tot_len as usize),
                        contlen: xl_tot_len,
                        start,
                    };
                }
                State::ReassemblingRecord { recordbuf, contlen, start } => {
                    let pageleft = self.lsn.remaining_in_page() as u32;
                    let n = min(*contlen, pageleft) as usize;
                    if self.inputbuf.remaining() < n {
                        return Ok(None);
                    }
                    recordbuf.put(self.inputbuf.split_to(n));
                    self.lsn += n as u64;
                    *contlen -= n as u32;
                    if *contlen == 0 {
                        let start = *start;
                        let recordbuf = std::mem::take(recordbuf).freeze();
                        return Ok(Some(self.complete_record(recordbuf, start)?));
                    }
                }
                State::SkippingEverything { skip_until_lsn } => {
                    let n = skip_until_lsn.0 - self.lsn.0;
                    if self.inputbuf.remaining() < n as usize {
                        return Ok(None);
                    }
                    self.inputbuf.advance(n as usize);
                    self.lsn += n;
                    self.state = State::WaitingForRecord;
                }
            }
        }
    }

    fn complete_record(&mut self, recordbuf: Bytes, start: Lsn) -> Result<RawRecord, WalDecodeError> {
        let xl_crc = (&recordbuf[XLOG_RECORD_CRC_OFFS..XLOG_RECORD_CRC_OFFS + 4]).get_u32_le();
        // the CRC covers the payload first, then the header up to xl_crc
        let mut crc = crc32c::crc32c(&recordbuf[SIZE_OF_XLOG_RECORD..]);
        crc = crc32c::crc32c_append(crc, &recordbuf[0..XLOG_RECORD_CRC_OFFS]);
        if crc != xl_crc {
            return self.err(format!("record CRC mismatch for the record at {start}"));
        }
        let rmid = recordbuf[17];
        let info = recordbuf[16];
        // XLOG_SWITCH: the rest of the segment is padding
        let next_lsn = if rmid == RM_XLOG_ID && info & XLR_RMGR_INFO_MASK == XLOG_SWITCH {
            self.lsn + self.lsn.padding_to_segment_end(self.seg_size)
        } else {
            self.lsn.align()
        };
        self.state = State::SkippingEverything { skip_until_lsn: next_lsn };
        Ok(RawRecord { lsn: start, end_lsn: self.lsn, data: recordbuf })
    }
}
