//! Decoding one WAL record: its header, the pages (blocks) it touches, and
//! its main data.
//!
//! Adapted from Neon's `decode_wal_record` in
//! `libs/postgres_ffi/src/walrecord.rs` (https://github.com/neondatabase/neon),
//! Apache License 2.0, which follows PostgreSQL's `DecodeXLogRecord`
//! (src/backend/access/transam/xlogreader.c, PostgreSQL License) — see
//! THIRD_PARTY_NOTICES.md. Changes: a standalone struct instead of bindgen
//! types, errors instead of TODOs for malformed input, version differences
//! through the WalFormat adapter (version.rs).
//!
//! Record layout (xlogrecord.h):
//!   XLogRecord header (24 bytes)
//!   XLogRecordBlockHeader per touched block, each optionally followed by
//!     an XLogRecordBlockImageHeader (full-page image) and a RelFileLocator
//!     (unless BKPBLOCK_SAME_REL), then the block number
//!   XLogRecordDataHeader[Short|Long] for the main data
//!   the block images and per-block data, in order
//!   the main data (always last)

use super::consts::*;
use super::version::WalFormat;
use crate::lsn::Lsn;
use bytes::{Buf, Bytes};

/// Which relation file a block belongs to (tablespace, database, relfilenode).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, PartialOrd, Ord)]
pub struct RelFileLocator {
    pub spc: u32,
    pub db: u32,
    pub rel: u32,
}

impl std::fmt::Display for RelFileLocator {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}/{}/{}", self.spc, self.db, self.rel)
    }
}

#[derive(Clone, Debug)]
pub struct BlockRef {
    pub id: u8,
    pub rel: RelFileLocator,
    pub fork: u8,
    pub blkno: u32,
    /// carries a full-page image
    pub has_image: bool,
    /// the image must be restored on replay (not just for consistency checks)
    pub apply_image: bool,
    pub image_compressed: bool,
    pub has_data: bool,
    pub will_init: bool,
    pub data_len: u16,
    pub image_len: u16,
}

pub struct DecodedRecord {
    pub lsn: Lsn,
    pub end_lsn: Lsn,
    pub tot_len: u32,
    pub xid: u32,
    pub prev: Lsn,
    pub info: u8,
    pub rmid: u8,
    pub blocks: Vec<BlockRef>,
    pub main_data: Bytes,
    pub toplevel_xid: Option<u32>,
}

impl DecodedRecord {
    /// the rmgr-specific part of xl_info
    pub fn rmgr_info(&self) -> u8 {
        self.info & XLR_RMGR_INFO_MASK
    }
}

fn need(buf: &Bytes, n: usize, lsn: Lsn, what: &str) -> Result<(), String> {
    if buf.remaining() < n {
        return Err(format!("record at {lsn} is truncated while reading {what}"));
    }
    Ok(())
}

pub fn decode_record(lsn: Lsn, end_lsn: Lsn, record: Bytes, fmt: &dyn WalFormat) -> Result<DecodedRecord, String> {
    let mut buf = record.clone();
    need(&buf, SIZE_OF_XLOG_RECORD, lsn, "the record header")?;
    let tot_len = buf.get_u32_le();
    let xid = buf.get_u32_le();
    let prev = Lsn(buf.get_u64_le());
    let info = buf.get_u8();
    let rmid = buf.get_u8();
    buf.advance(2); // padding
    let _crc = buf.get_u32_le();
    if tot_len as usize != record.len() {
        return Err(format!("record at {lsn}: xl_tot_len {tot_len} but {} bytes", record.len()));
    }

    let mut blocks: Vec<BlockRef> = Vec::new();
    let mut last_rel: Option<RelFileLocator> = None;
    let mut main_data_len: u32 = 0;
    let mut datatotal: u32 = 0;
    let mut toplevel_xid = None;
    let mut max_block_id: i32 = -1;

    // the headers, until only the payload (images, block data, main data) is left
    while buf.remaining() > datatotal as usize {
        let block_id = buf.get_u8();
        match block_id {
            XLR_BLOCK_ID_DATA_SHORT => {
                need(&buf, 1, lsn, "a short data header")?;
                main_data_len = buf.get_u8() as u32;
                datatotal += main_data_len;
            }
            XLR_BLOCK_ID_DATA_LONG => {
                need(&buf, 4, lsn, "a long data header")?;
                main_data_len = buf.get_u32_le();
                datatotal += main_data_len;
            }
            XLR_BLOCK_ID_ORIGIN => {
                need(&buf, 2, lsn, "the origin")?;
                buf.advance(2);
            }
            XLR_BLOCK_ID_TOPLEVEL_XID => {
                need(&buf, 4, lsn, "the top-level xid")?;
                toplevel_xid = Some(buf.get_u32_le());
            }
            id if id <= XLR_MAX_BLOCK_ID => {
                if (id as i32) <= max_block_id {
                    return Err(format!("record at {lsn}: out-of-order block id {id}"));
                }
                max_block_id = id as i32;
                need(&buf, 3, lsn, "a block header")?;
                let fork_flags = buf.get_u8();
                let data_len = buf.get_u16_le();
                let has_data = fork_flags & BKPBLOCK_HAS_DATA != 0;
                if has_data != (data_len > 0) {
                    return Err(format!("record at {lsn}: BKPBLOCK_HAS_DATA does not match data length {data_len}"));
                }
                datatotal += data_len as u32;

                let has_image = fork_flags & BKPBLOCK_HAS_IMAGE != 0;
                let (mut image_len, mut apply_image, mut image_compressed) = (0u16, false, false);
                if has_image {
                    need(&buf, 5, lsn, "a block image header")?;
                    image_len = buf.get_u16_le();
                    let _hole_offset = buf.get_u16_le();
                    let bimg_info = buf.get_u8();
                    apply_image = fmt.image_apply(bimg_info);
                    image_compressed = fmt.image_compressed(bimg_info);
                    if image_compressed && bimg_info & BKPIMAGE_HAS_HOLE != 0 {
                        need(&buf, 2, lsn, "a compressed-image hole length")?;
                        let _hole_length = buf.get_u16_le();
                    }
                    datatotal += image_len as u32;
                }

                let rel = if fork_flags & BKPBLOCK_SAME_REL == 0 {
                    need(&buf, SIZE_OF_REL_FILE_LOCATOR, lsn, "a relation")?;
                    let r = RelFileLocator { spc: buf.get_u32_le(), db: buf.get_u32_le(), rel: buf.get_u32_le() };
                    last_rel = Some(r);
                    r
                } else {
                    last_rel.ok_or_else(|| format!("record at {lsn}: BKPBLOCK_SAME_REL without an earlier relation"))?
                };
                need(&buf, 4, lsn, "a block number")?;
                let blkno = buf.get_u32_le();
                blocks.push(BlockRef {
                    id,
                    rel,
                    fork: fork_flags & BKPBLOCK_FORK_MASK,
                    blkno,
                    has_image,
                    apply_image,
                    image_compressed,
                    has_data,
                    will_init: fork_flags & BKPBLOCK_WILL_INIT != 0,
                    data_len,
                    image_len,
                });
            }
            other => return Err(format!("record at {lsn}: invalid block id {other}")),
        }
    }
    if buf.remaining() != datatotal as usize {
        return Err(format!("record at {lsn}: {} payload bytes, headers announce {datatotal}", buf.remaining()));
    }
    // the main data is always last
    let main_data = record.slice(record.len() - main_data_len as usize..);
    Ok(DecodedRecord { lsn, end_lsn, tot_len, xid, prev, info, rmid, blocks, main_data, toplevel_xid })
}
