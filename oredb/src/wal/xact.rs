//! Transaction records: which transaction committed or aborted, with its
//! subtransactions.
//!
//! Ported from PostgreSQL REL_14..REL_17_STABLE `ParseCommitRecord` /
//! `ParseAbortRecord` (src/backend/access/rmgrdesc/xactdesc.c) and the
//! xl_xact_* structs (src/include/access/xact.h), PostgreSQL License — see
//! THIRD_PARTY_NOTICES.md.

use super::consts::*;
use super::record::{DecodedRecord, RelFileLocator};
use super::version::WalFormat;
use bytes::Buf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XactKind {
    Commit,
    Abort,
    /// PREPARE TRANSACTION: neither committed nor aborted yet
    Prepare,
    CommitPrepared,
    AbortPrepared,
}

#[derive(Debug, Clone)]
pub struct XactRecord {
    pub kind: XactKind,
    /// the top-level transaction this decides (for *_PREPARED: the prepared one)
    pub xid: u32,
    pub subxacts: Vec<u32>,
    /// relations whose files are dropped by this commit/abort
    pub dropped_rels: Vec<RelFileLocator>,
    /// the database, when the record says (XACT_XINFO_HAS_DBINFO)
    pub db: Option<u32>,
    /// commit/abort time: microseconds since 2000-01-01 UTC (0 for PREPARE)
    pub time: i64,
}

/// microseconds between the Unix epoch and PostgreSQL's (2000-01-01)
const PG_EPOCH_US: i64 = 946_684_800_000_000;

impl XactRecord {
    /// the commit/abort time as nanoseconds since the Unix epoch
    pub fn unix_ns(&self) -> i64 {
        (self.time + PG_EPOCH_US).saturating_mul(1000)
    }
}

fn take(data: &mut &[u8], n: usize, what: &str) -> Result<(), String> {
    if data.remaining() < n {
        return Err(format!("transaction record truncated in {what}"));
    }
    Ok(())
}

/// Parse an RM_XACT_ID record; None for records that decide nothing
/// (assignments, invalidations).
pub fn parse_xact(rec: &DecodedRecord, fmt: &dyn WalFormat) -> Result<Option<XactRecord>, String> {
    let info = rec.rmgr_info();
    let kind = match info & XLOG_XACT_OPMASK {
        XLOG_XACT_COMMIT => XactKind::Commit,
        XLOG_XACT_ABORT => XactKind::Abort,
        XLOG_XACT_PREPARE => XactKind::Prepare,
        XLOG_XACT_COMMIT_PREPARED => XactKind::CommitPrepared,
        XLOG_XACT_ABORT_PREPARED => XactKind::AbortPrepared,
        _ => return Ok(None),
    };
    if kind == XactKind::Prepare {
        // xl_xact_prepare carries its own layout; the record's xid is the prepared xact
        return Ok(Some(XactRecord { kind, xid: rec.xid, subxacts: Vec::new(), dropped_rels: Vec::new(), db: None, time: 0 }));
    }

    let mut data: &[u8] = &rec.main_data;
    take(&mut data, 8, "xact_time")?;
    let time = data.get_i64_le(); // TimestampTz xact_time
    let mut xinfo: u32 = 0;
    if info & XLOG_XACT_HAS_INFO != 0 {
        take(&mut data, 4, "xinfo")?;
        xinfo = data.get_u32_le();
    }
    let mut out = XactRecord { kind, xid: rec.xid, subxacts: Vec::new(), dropped_rels: Vec::new(), db: None, time };
    if xinfo & XACT_XINFO_HAS_DBINFO != 0 {
        take(&mut data, 8, "dbinfo")?;
        out.db = Some(data.get_u32_le());
        let _ts = data.get_u32_le();
    }
    if xinfo & XACT_XINFO_HAS_SUBXACTS != 0 {
        take(&mut data, 4, "subxacts")?;
        let n = data.get_i32_le().max(0) as usize;
        take(&mut data, n * 4, "subxacts")?;
        out.subxacts = (0..n).map(|_| data.get_u32_le()).collect();
    }
    if xinfo & XACT_XINFO_HAS_RELFILELOCATORS != 0 {
        take(&mut data, 4, "relfilelocators")?;
        let n = data.get_i32_le().max(0) as usize;
        take(&mut data, n * SIZE_OF_REL_FILE_LOCATOR, "relfilelocators")?;
        out.dropped_rels = (0..n)
            .map(|_| RelFileLocator { spc: data.get_u32_le(), db: data.get_u32_le(), rel: data.get_u32_le() })
            .collect();
    }
    if xinfo & XACT_XINFO_HAS_DROPPED_STATS != 0 {
        let item = fmt.dropped_stats_item_size().ok_or_else(|| {
            format!("dropped-stats section in PostgreSQL {} WAL, which has none", fmt.major())
        })?;
        take(&mut data, 4, "dropped stats")?;
        let n = data.get_i32_le().max(0) as usize;
        take(&mut data, n * item, "dropped stats")?;
        data.advance(n * item);
    }
    if xinfo & XACT_XINFO_HAS_INVALS != 0 && matches!(kind, XactKind::Commit | XactKind::CommitPrepared) {
        // commit records only: aborts carry no invalidation messages
        take(&mut data, 4, "invalidations")?;
        let n = data.get_i32_le().max(0) as usize;
        take(&mut data, n * SIZE_OF_INVAL_MSG, "invalidations")?;
        data.advance(n * SIZE_OF_INVAL_MSG);
    }
    if xinfo & XACT_XINFO_HAS_TWOPHASE != 0 {
        take(&mut data, 4, "twophase xid")?;
        out.xid = data.get_u32_le();
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsn::Lsn;
    use crate::wal::version::{Pg16, Pg18};
    use bytes::{BufMut, Bytes, BytesMut};

    /// A commit record with one subxact and one dropped-stats item of `item` bytes.
    fn commit(item: usize) -> DecodedRecord {
        let mut d = BytesMut::new();
        d.put_i64_le(0); // xact_time
        d.put_u32_le(XACT_XINFO_HAS_SUBXACTS | XACT_XINFO_HAS_DROPPED_STATS);
        d.put_i32_le(1); // nsubxacts
        d.put_u32_le(777);
        d.put_i32_le(1); // nstats
        d.put_bytes(0xAB, item);
        DecodedRecord {
            lsn: Lsn(0),
            end_lsn: Lsn(0),
            tot_len: 0,
            xid: 700,
            prev: Lsn(0),
            info: XLOG_XACT_COMMIT | XLOG_XACT_HAS_INFO,
            rmid: RM_XACT_ID,
            blocks: vec![],
            main_data: Bytes::from(d),
            toplevel_xid: None,
        }
    }

    #[test]
    fn dropped_stats_size_comes_from_the_adapter() {
        let x = parse_xact(&commit(12), &Pg16).unwrap().unwrap();
        assert_eq!((x.kind, x.subxacts.clone()), (XactKind::Commit, vec![777]));
        assert!(parse_xact(&commit(16), &Pg18).unwrap().is_some());
        // a PG18 record read as PG16 is 4 bytes too long: harmless here (the
        // parser stops at the last section it needs), but a PG16 record read
        // as PG18 is too short and must be an error, not a misread
        assert!(parse_xact(&commit(12), &Pg18).is_err());
    }
}
