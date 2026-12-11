//! WAL format adapters: one per PostgreSQL major version.
//!
//! The WAL format changes between major versions. Everything version
//! specific that oredb needs sits behind the `WalFormat` trait; the rest of
//! the WAL reader (decoder.rs, record.rs, xact.rs) only talks to the trait.
//! Supporting a new major version means adding one adapter here.
//!
//! What differs between the versions oredb reads (verified against each
//! version's REL_x_STABLE sources, PostgreSQL License):
//!
//! | major | XLOG_PAGE_MAGIC | block-image flags                  | dropped-stats item (commit/abort) | run live |
//! |-------|-----------------|------------------------------------|-----------------------------------|----------|
//! | 14    | 0xD10D          | APPLY 0x04, IS_COMPRESSED 0x02     | (section does not exist)          | no       |
//! | 15    | 0xD110          | APPLY 0x02, COMPRESS_PGLZ/LZ4/ZSTD | 12 bytes                          | no       |
//! | 16    | 0xD113          | APPLY 0x02, COMPRESS_PGLZ/LZ4/ZSTD | 12 bytes                          | yes      |
//! | 17    | 0xD116          | APPLY 0x02, COMPRESS_PGLZ/LZ4/ZSTD | 12 bytes                          | yes      |
//! | 18    | 0xD118          | APPLY 0x02, COMPRESS_PGLZ/LZ4/ZSTD | 16 bytes (objid became 64-bit)    | no       |
//!
//! Shared by all of them (and kept in consts.rs): the page header and record
//! header layouts, block reference ids and flags, resource manager ids,
//! XLOG_SWITCH, XLOG_SMGR_CREATE, the commit record section order
//! (RelFileNode in 14/15 and RelFileLocator in 16+ are the same 12 bytes).
//!
//! Adding a version: copy its constants from REL_x_STABLE (xlog_internal.h,
//! xlogrecord.h, xact.h), override the trait methods that differ, add it to
//! FORMATS, then run tests/live.rs and the pg_waldump comparison against it.
//!
//! The format is picked from the server's version (`SHOW
//! server_version_num` on the replication connection) and cross-checked
//! with the magic number on every WAL page.

use std::fmt;

/// Everything version-specific the WAL reader needs.
pub trait WalFormat: Sync + Send {
    /// PostgreSQL major version, e.g. 16
    fn major(&self) -> u32;
    /// XLOG_PAGE_MAGIC: every WAL page header starts with it
    fn page_magic(&self) -> u16;

    /// Block image header (XLogRecordBlockImageHeader.bimg_info): must the
    /// image be restored on replay (BKPIMAGE_APPLY)?
    fn image_apply(&self, bimg_info: u8) -> bool {
        bimg_info & 0x02 != 0
    }
    /// ... is the image compressed (PGLZ, LZ4 or ZSTD)?
    fn image_compressed(&self, bimg_info: u8) -> bool {
        bimg_info & (0x04 | 0x08 | 0x10) != 0
    }

    /// Commit/abort records: size of one xl_xact_stats_item in the
    /// XACT_XINFO_HAS_DROPPED_STATS section, or None if the version has no
    /// such section.
    fn dropped_stats_item_size(&self) -> Option<usize> {
        Some(12) // int kind, Oid dboid, Oid objoid
    }

    /// Has oredb been run against a live server of this version?
    fn tested_live(&self) -> bool;
}

impl fmt::Debug for dyn WalFormat {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "PostgreSQL {} WAL (magic {:#06X})", self.major(), self.page_magic())
    }
}

pub struct Pg14;
impl WalFormat for Pg14 {
    fn major(&self) -> u32 {
        14
    }
    fn page_magic(&self) -> u16 {
        0xD10D
    }
    fn image_apply(&self, bimg_info: u8) -> bool {
        bimg_info & 0x04 != 0 // BKPIMAGE_APPLY moved to 0x02 in PG15
    }
    fn image_compressed(&self, bimg_info: u8) -> bool {
        bimg_info & 0x02 != 0 // a single BKPIMAGE_IS_COMPRESSED bit (pglz only)
    }
    fn dropped_stats_item_size(&self) -> Option<usize> {
        None // XACT_XINFO_HAS_DROPPED_STATS arrived in PG15
    }
    fn tested_live(&self) -> bool {
        false
    }
}

pub struct Pg15;
impl WalFormat for Pg15 {
    fn major(&self) -> u32 {
        15
    }
    fn page_magic(&self) -> u16 {
        0xD110
    }
    fn tested_live(&self) -> bool {
        false
    }
}

pub struct Pg16;
impl WalFormat for Pg16 {
    fn major(&self) -> u32 {
        16
    }
    fn page_magic(&self) -> u16 {
        0xD113
    }
    fn tested_live(&self) -> bool {
        true
    }
}

pub struct Pg17;
impl WalFormat for Pg17 {
    fn major(&self) -> u32 {
        17
    }
    fn page_magic(&self) -> u16 {
        0xD116
    }
    fn tested_live(&self) -> bool {
        true
    }
}

pub struct Pg18;
impl WalFormat for Pg18 {
    fn major(&self) -> u32 {
        18
    }
    fn page_magic(&self) -> u16 {
        0xD118
    }
    fn dropped_stats_item_size(&self) -> Option<usize> {
        Some(16) // int kind, Oid dboid, uint32 objid_lo, uint32 objid_hi
    }
    fn tested_live(&self) -> bool {
        false
    }
}

/// Every adapter oredb knows, oldest first.
pub static FORMATS: &[&dyn WalFormat] = &[&Pg14, &Pg15, &Pg16, &Pg17, &Pg18];

/// The adapter for a server version: `server_version_num` (e.g. 160015) or a major (16).
pub fn for_server_version(v: u32) -> Result<&'static dyn WalFormat, String> {
    let major = if v >= 100_000 { v / 10_000 } else { v };
    FORMATS.iter().copied().find(|f| f.major() == major).ok_or_else(|| {
        format!("PostgreSQL {major} is not supported by oredb's WAL reader (supported: {})", supported())
    })
}

/// The adapter that writes pages with this XLOG_PAGE_MAGIC.
pub fn for_page_magic(magic: u16) -> Option<&'static dyn WalFormat> {
    FORMATS.iter().copied().find(|f| f.page_magic() == magic)
}

pub fn supported() -> String {
    let v: Vec<String> = FORMATS
        .iter()
        .map(|f| format!("{}{}", f.major(), if f.tested_live() { "" } else { " (untested)" }))
        .collect();
    v.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_by_version_and_magic() {
        assert_eq!(for_server_version(160015).unwrap().major(), 16);
        assert_eq!(for_server_version(17).unwrap().page_magic(), 0xD116);
        assert!(for_server_version(130000).is_err());
        assert_eq!(for_server_version(180001).unwrap().dropped_stats_item_size(), Some(16));
        assert_eq!(for_server_version(14).unwrap().dropped_stats_item_size(), None);
        assert_eq!(for_page_magic(0xD113).unwrap().major(), 16);
        assert!(for_page_magic(0xBEEF).is_none());
        // the magic numbers must be unique, or detection is ambiguous
        let mut magics: Vec<u16> = FORMATS.iter().map(|f| f.page_magic()).collect();
        magics.sort();
        magics.dedup();
        assert_eq!(magics.len(), FORMATS.len());
    }

    #[test]
    fn block_image_flags_differ_before_15() {
        // PG14: 0x04 = apply, 0x02 = compressed; PG15+: 0x02 = apply, 0x04.. = compressed
        assert!(Pg14.image_apply(0x04) && !Pg14.image_compressed(0x04));
        assert!(Pg14.image_compressed(0x02) && !Pg14.image_apply(0x02));
        assert!(Pg16.image_apply(0x02) && !Pg16.image_compressed(0x02));
        assert!(Pg16.image_compressed(0x08) && Pg16.image_compressed(0x10));
    }
}
