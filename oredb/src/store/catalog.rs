//! The catalog: which parts exist, the stream index, and how far the WAL
//! is covered by parts. One SQLite file (WAL journal, synchronous=FULL);
//! every change is one transaction, so a crash leaves either the old or the
//! new set of parts, never a mix.

use super::enc::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

pub struct Catalog {
    db: Connection,
}

#[derive(Debug, Clone)]
pub struct PartRec {
    pub id: u64,
    pub file: String,
    pub level: u32,
    pub rows: u64,
    pub bytes: u64,
    pub min_time: i64,
    pub max_time: i64,
}

impl Catalog {
    pub fn open(path: &Path) -> Result<Catalog> {
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS streams(id INTEGER PRIMARY KEY, labels TEXT UNIQUE NOT NULL);
             CREATE TABLE IF NOT EXISTS parts(
                 id INTEGER PRIMARY KEY, file TEXT NOT NULL, level INTEGER NOT NULL,
                 rows INTEGER NOT NULL, bytes INTEGER NOT NULL,
                 min_time INTEGER NOT NULL, max_time INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS part_streams(
                 part_id INTEGER NOT NULL, stream_id INTEGER NOT NULL,
                 PRIMARY KEY(part_id, stream_id)) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS part_streams_by_stream ON part_streams(stream_id);",
        )?;
        Ok(Catalog { db })
    }

    pub fn meta(&self, k: &str) -> Result<Option<i64>> {
        Ok(self.db.query_row("SELECT v FROM meta WHERE k = ?1", [k], |r| r.get(0)).optional()?)
    }

    pub fn streams(&self) -> Result<Vec<(u32, String)>> {
        let mut st = self.db.prepare("SELECT id, labels FROM streams")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)? as u32, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn parts(&self) -> Result<Vec<PartRec>> {
        let mut st = self.db.prepare("SELECT id, file, level, rows, bytes, min_time, max_time FROM parts ORDER BY id")?;
        let rows = st.query_map([], |r| {
            Ok(PartRec {
                id: r.get::<_, i64>(0)? as u64,
                file: r.get(1)?,
                level: r.get::<_, i64>(2)? as u32,
                rows: r.get::<_, i64>(3)? as u64,
                bytes: r.get::<_, i64>(4)? as u64,
                min_time: r.get(5)?,
                max_time: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    fn insert_part(tx: &rusqlite::Transaction, p: &PartRec, streams: &[u32]) -> Result<()> {
        tx.execute(
            "INSERT INTO parts(id, file, level, rows, bytes, min_time, max_time) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![p.id as i64, p.file, p.level as i64, p.rows as i64, p.bytes as i64, p.min_time, p.max_time],
        )?;
        let mut ins = tx.prepare_cached("INSERT INTO part_streams(part_id, stream_id) VALUES (?1, ?2)")?;
        for s in streams {
            ins.execute(params![p.id as i64, *s as i64])?;
        }
        Ok(())
    }

    fn delete_parts(tx: &rusqlite::Transaction, ids: &[u64]) -> Result<()> {
        for id in ids {
            tx.execute("DELETE FROM parts WHERE id = ?1", [*id as i64])?;
            tx.execute("DELETE FROM part_streams WHERE part_id = ?1", [*id as i64])?;
        }
        Ok(())
    }

    /// A memtable became a part: record its new streams, the part, and that
    /// WAL segments up to `wal_checkpoint` are now covered.
    pub fn commit_flush(&mut self, new_streams: &[(u32, String)], part: &PartRec, streams: &[u32], wal_checkpoint: u64) -> Result<()> {
        let tx = self.db.transaction()?;
        {
            let mut ins = tx.prepare_cached("INSERT OR IGNORE INTO streams(id, labels) VALUES (?1, ?2)")?;
            for (id, key) in new_streams {
                ins.execute(params![*id as i64, key])?;
            }
        }
        Self::insert_part(&tx, part, streams)?;
        tx.execute(
            "INSERT INTO meta(k, v) VALUES ('wal_checkpoint', ?1) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
            [wal_checkpoint as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Parts were merged into one.
    pub fn commit_merge(&mut self, new: &PartRec, streams: &[u32], removed: &[u64]) -> Result<()> {
        let tx = self.db.transaction()?;
        Self::delete_parts(&tx, removed)?;
        Self::insert_part(&tx, new, streams)?;
        tx.commit()?;
        Ok(())
    }

    pub fn remove_parts(&mut self, ids: &[u64]) -> Result<()> {
        let tx = self.db.transaction()?;
        Self::delete_parts(&tx, ids)?;
        tx.commit()?;
        Ok(())
    }

    /// Parts holding any of these streams (the stream index).
    pub fn parts_with_streams(&self, streams: &[u32]) -> Result<Vec<u64>> {
        let mut st = self.db.prepare_cached("SELECT DISTINCT part_id FROM part_streams WHERE stream_id = ?1")?;
        let mut out = Vec::new();
        for s in streams {
            for id in st.query_map([*s as i64], |r| r.get::<_, i64>(0))? {
                out.push(id? as u64);
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    }
}
