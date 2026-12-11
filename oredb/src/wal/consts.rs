//! WAL format constants shared by every PostgreSQL major version oredb reads
//! (14 and later). Constants that differ between versions live in the
//! adapters in version.rs.
//!
//! Adapted from PostgreSQL REL_14..REL_17_STABLE (src/include/access/
//! xlog_internal.h, xlogrecord.h, xact.h, rmgrlist.h, storage_xlog.h),
//! under the PostgreSQL License — see THIRD_PARTY_NOTICES.md.

#![allow(dead_code)]

/// XLogPageHeaderData, MAXALIGNed: magic u16, info u16, tli u32, pageaddr u64, rem_len u32 (+4 pad)
pub const SIZE_OF_XLOG_SHORT_PHD: usize = 24;
/// XLogLongPageHeaderData, MAXALIGNed: the short header + sysid u64, seg_size u32, xlog_blcksz u32
pub const SIZE_OF_XLOG_LONG_PHD: usize = 40;

// xlp_info flags
pub const XLP_FIRST_IS_CONTRECORD: u16 = 0x0001;
pub const XLP_LONG_HEADER: u16 = 0x0002;
pub const XLP_BKP_REMOVABLE: u16 = 0x0004;
pub const XLP_FIRST_IS_OVERWRITE_CONTRECORD: u16 = 0x0008;

/// XLogRecord: tot_len u32, xid u32, prev u64, info u8, rmid u8, 2 pad, crc u32
pub const SIZE_OF_XLOG_RECORD: usize = 24;
/// offset of xl_crc inside XLogRecord
pub const XLOG_RECORD_CRC_OFFS: usize = 20;

pub const XLR_INFO_MASK: u8 = 0x0F;
pub const XLR_RMGR_INFO_MASK: u8 = 0xF0;

// block reference ids (xlogrecord.h)
pub const XLR_MAX_BLOCK_ID: u8 = 32;
pub const XLR_BLOCK_ID_DATA_SHORT: u8 = 255;
pub const XLR_BLOCK_ID_DATA_LONG: u8 = 254;
pub const XLR_BLOCK_ID_ORIGIN: u8 = 253;
pub const XLR_BLOCK_ID_TOPLEVEL_XID: u8 = 252;

// XLogRecordBlockHeader.fork_flags
pub const BKPBLOCK_FORK_MASK: u8 = 0x0F;
pub const BKPBLOCK_HAS_IMAGE: u8 = 0x10;
pub const BKPBLOCK_HAS_DATA: u8 = 0x20;
pub const BKPBLOCK_WILL_INIT: u8 = 0x40;
pub const BKPBLOCK_SAME_REL: u8 = 0x80;

// XLogRecordBlockImageHeader.bimg_info (the other bits are version specific: version.rs)
pub const BKPIMAGE_HAS_HOLE: u8 = 0x01;

/// Fork numbers: only the main fork holds table rows
pub const MAIN_FORKNUM: u8 = 0;

/// DEFAULTTABLESPACE_OID: pg_class.reltablespace = 0 means this in WAL
pub const DEFAULT_TABLESPACE_OID: u32 = 1663;

// resource manager ids (rmgrlist.h order)
pub const RM_XLOG_ID: u8 = 0;
pub const RM_XACT_ID: u8 = 1;
pub const RM_SMGR_ID: u8 = 2;
pub const RM_CLOG_ID: u8 = 3;
pub const RM_DBASE_ID: u8 = 4;
pub const RM_TBLSPC_ID: u8 = 5;
pub const RM_MULTIXACT_ID: u8 = 6;
pub const RM_RELMAP_ID: u8 = 7;
pub const RM_STANDBY_ID: u8 = 8;
pub const RM_HEAP2_ID: u8 = 9;
pub const RM_HEAP_ID: u8 = 10;

pub const RMGR_NAMES: [&str; 22] = [
    "XLOG", "Transaction", "Storage", "CLOG", "Database", "Tablespace", "MultiXact", "RelMap", "Standby",
    "Heap2", "Heap", "Btree", "Hash", "Gin", "Gist", "Sequence", "SPGist", "BRIN", "CommitTs",
    "ReplicationOrigin", "Generic", "LogicalMessage",
];

pub fn rmgr_name(id: u8) -> &'static str {
    RMGR_NAMES.get(id as usize).copied().unwrap_or("?")
}

// XLOG rmgr
pub const XLOG_SWITCH: u8 = 0x40;

// storage rmgr (catalog/storage_xlog.h)
pub const XLOG_SMGR_CREATE: u8 = 0x10;
pub const XLOG_SMGR_TRUNCATE: u8 = 0x20;

// transaction rmgr (access/xact.h)
pub const XLOG_XACT_COMMIT: u8 = 0x00;
pub const XLOG_XACT_PREPARE: u8 = 0x10;
pub const XLOG_XACT_ABORT: u8 = 0x20;
pub const XLOG_XACT_COMMIT_PREPARED: u8 = 0x30;
pub const XLOG_XACT_ABORT_PREPARED: u8 = 0x40;
pub const XLOG_XACT_ASSIGNMENT: u8 = 0x50;
pub const XLOG_XACT_INVALIDATIONS: u8 = 0x60;
pub const XLOG_XACT_OPMASK: u8 = 0x70;
pub const XLOG_XACT_HAS_INFO: u8 = 0x80;

pub const XACT_XINFO_HAS_DBINFO: u32 = 1 << 0;
pub const XACT_XINFO_HAS_SUBXACTS: u32 = 1 << 1;
pub const XACT_XINFO_HAS_RELFILELOCATORS: u32 = 1 << 2;
pub const XACT_XINFO_HAS_INVALS: u32 = 1 << 3;
pub const XACT_XINFO_HAS_TWOPHASE: u32 = 1 << 4;
pub const XACT_XINFO_HAS_ORIGIN: u32 = 1 << 5;
pub const XACT_XINFO_HAS_AE_LOCKS: u32 = 1 << 6;
pub const XACT_XINFO_HAS_GID: u32 = 1 << 7;
pub const XACT_XINFO_HAS_DROPPED_STATS: u32 = 1 << 8;

/// sizeof(SharedInvalidationMessage)
pub const SIZE_OF_INVAL_MSG: usize = 16;
/// sizeof(RelFileLocator): spcOid, dbOid, relNumber
pub const SIZE_OF_REL_FILE_LOCATOR: usize = 12;
