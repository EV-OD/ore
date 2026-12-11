//! Log sequence numbers: byte positions in the WAL, printed like Postgres
//! does (`0/3000148` = high 32 bits / low 32 bits, in hex).

use std::fmt;
use std::str::FromStr;

/// Size of one WAL page (XLOG_BLCKSZ in a default PostgreSQL build).
pub const WAL_PAGE_SIZE: u64 = 8192;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Debug)]
pub struct Lsn(pub u64);

impl Lsn {
    /// Offset of this position inside its WAL segment.
    pub fn segment_offset(self, seg_size: u64) -> u64 {
        self.0 % seg_size
    }
    /// Offset of this position inside its 8 KiB WAL page.
    pub fn page_offset(self) -> u64 {
        self.0 % WAL_PAGE_SIZE
    }
    /// Bytes left on the current WAL page.
    pub fn remaining_in_page(self) -> u64 {
        WAL_PAGE_SIZE - self.page_offset()
    }
    /// The start of the page containing this position.
    pub fn page_start(self) -> Lsn {
        Lsn(self.0 - self.page_offset())
    }
    /// Round up to the 8-byte boundary records start on (MAXALIGN).
    pub fn align(self) -> Lsn {
        Lsn((self.0 + 7) & !7)
    }
    /// Bytes from here to the end of the current segment (XLOG_SWITCH padding).
    pub fn padding_to_segment_end(self, seg_size: u64) -> u64 {
        let off = self.segment_offset(seg_size);
        if off == 0 { 0 } else { seg_size - off }
    }
}

impl std::ops::Add<u64> for Lsn {
    type Output = Lsn;
    fn add(self, n: u64) -> Lsn {
        Lsn(self.0 + n)
    }
}

impl std::ops::AddAssign<u64> for Lsn {
    fn add_assign(&mut self, n: u64) {
        self.0 += n;
    }
}

impl fmt::Display for Lsn {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:X}/{:X}", self.0 >> 32, self.0 & 0xFFFF_FFFF)
    }
}

impl FromStr for Lsn {
    type Err = String;
    fn from_str(s: &str) -> Result<Lsn, String> {
        let (hi, lo) = s.trim().split_once('/').ok_or_else(|| format!("bad LSN `{s}` (want like 0/3000148)"))?;
        let hi = u64::from_str_radix(hi, 16).map_err(|_| format!("bad LSN `{s}`"))?;
        let lo = u64::from_str_radix(lo, 16).map_err(|_| format!("bad LSN `{s}`"))?;
        Ok(Lsn((hi << 32) | lo))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_and_parse_round_trip() {
        let l: Lsn = "1/3000148".parse().unwrap();
        assert_eq!(l.0, 0x1_0300_0148);
        assert_eq!(l.to_string(), "1/3000148");
        assert_eq!(Lsn(0x2001).page_start(), Lsn(0x2000));
        assert_eq!(Lsn(9).align(), Lsn(16));
        assert_eq!(Lsn(8192 + 24).remaining_in_page(), 8192 - 24);
    }
}
