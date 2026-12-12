//! Option A change capture: physical WAL says *where* rows changed, the
//! standby says *what* they are now.
//!
//! A reader thread follows the physical WAL stream (src/repl.rs, src/wal)
//! and, per transaction, remembers which (relation file, page) pairs its
//! heap records touched. When a transaction commits — together with its
//! subtransactions — the mirror:
//!
//!   1. waits until the standby has replayed that commit
//!      (pg_last_wal_replay_lsn() >= commit end LSN),
//!   2. re-reads exactly the touched pages of each tracked table with a
//!      TID range scan: SELECT ctid, ... WHERE ctid >= '(b,0)' AND ctid < '(b+1,0)'
//!   3. diffs them against its copy of those pages and emits INSERT /
//!      UPDATE / DELETE changes. A row that moved to another page (an UPDATE
//!      that did not fit) is paired up by primary key.
//!
//! Postgres decodes rows, TOAST values and types; this code never parses a
//! heap tuple. Aborted transactions are dropped without reading anything.
//!
//! Edge cases:
//!   * startup: the tables are copied in one REPEATABLE READ snapshot taken
//!     after the WAL start position. Transactions already running then may
//!     have written before the start; when one of them commits, its tables
//!     are reloaded in full.
//!   * TRUNCATE, VACUUM FULL, CLUSTER and rewriting ALTER TABLE give a table
//!     a new relation file (an XLOG_SMGR_CREATE record): after such a commit
//!     the file numbers are looked up again and a changed table is reloaded
//!     in full (and diffed, so consumers still get the changes).
//!   * the state a page is read in may already include later commits; the
//!     mirror is always consistent with the standby, and later commits that
//!     touched the same rows then produce no further change.

use crate::lsn::Lsn;
use crate::repl::{ConnInfo, ReplConnection, ReplMessage};
use crate::wal::{self, consts, RelFileLocator, WalDecoder, XactKind};
use postgres::{Client, NoTls, SimpleQueryMessage};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

/// One row: every column as text (NULL = None), in table column order.
pub type Row = Vec<Option<String>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Insert,
    Update,
    Delete,
}

#[derive(Clone, Debug)]
pub struct Change {
    /// end of the commit record that produced this change
    pub lsn: Lsn,
    pub xid: u32,
    /// commit time, nanoseconds since the Unix epoch
    pub commit_time: i64,
    pub table: String,
    pub op: Op,
    /// primary key columns joined with '\u{1f}' (or the ctid if there is no primary key)
    pub key: String,
    pub old: Option<Row>,
    pub new: Option<Row>,
}

struct Table {
    /// as the user named it
    name: String,
    /// quoted, schema-qualified (regclass::text)
    sql_name: String,
    locator: RelFileLocator,
    columns: Vec<String>,
    /// indexes into `columns`; empty = no primary key, rows keyed by ctid
    key_cols: Vec<usize>,
    rows: HashMap<String, Row>,
    /// page -> keys of the rows on it
    pages: HashMap<u32, Vec<String>>,
    /// key -> page
    page_of: HashMap<String, u32>,
}

/// What the WAL reader thread reports.
enum WalEvent {
    Commit {
        end_lsn: Lsn,
        xid: u32,
        /// nanoseconds since the Unix epoch
        time: i64,
        pages: Vec<(RelFileLocator, u32)>,
        /// a relation file was created or dropped in our database
        files_changed: bool,
        /// the transaction was already running when we started: we may have
        /// missed some of its writes
        started_before_us: bool,
    },
    Error(String),
}

pub struct Mirror {
    sql: Client,
    tables: Vec<Table>,
    events: Receiver<WalEvent>,
    pending: std::collections::VecDeque<Change>,
    on_standby: bool,
    replayed: Lsn,
    start_lsn: Lsn,
}

fn sql_err(e: postgres::Error) -> String {
    match e.as_db_error() {
        Some(db) => db.message().to_string(),
        None => e.to_string(),
    }
}

fn quote_ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// "(12,5)" -> page 12
fn ctid_page(ctid: &str) -> Result<u32, String> {
    ctid.trim_start_matches('(')
        .split(',')
        .next()
        .and_then(|p| p.parse().ok())
        .ok_or_else(|| format!("bad ctid `{ctid}`"))
}

impl Table {
    fn describe(sql: &mut Client, name: &str) -> Result<Table, String> {
        let row = sql
            .query_one(
                "SELECT c.oid::regclass::text,
                        COALESCE(NULLIF(c.reltablespace, 0), d.dattablespace)::oid,
                        d.oid, pg_relation_filenode(c.oid)
                   FROM pg_class c, pg_database d
                  WHERE c.oid = $1::text::regclass AND d.datname = current_database()",
                &[&name],
            )
            .map_err(|e| format!("table {name}: {}", sql_err(e)))?;
        let sql_name: String = row.get(0);
        let locator = RelFileLocator { spc: row.get(1), db: row.get(2), rel: row.get(3) };
        let columns: Vec<String> = sql
            .query(
                "SELECT attname::text FROM pg_attribute
                  WHERE attrelid = $1::text::regclass AND attnum > 0 AND NOT attisdropped ORDER BY attnum",
                &[&name],
            )
            .map_err(sql_err)?
            .iter()
            .map(|r| r.get(0))
            .collect();
        let key_names: Vec<String> = sql
            .query(
                "SELECT a.attname::text FROM pg_index i
                   JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = ANY(i.indkey)
                  WHERE i.indrelid = $1::text::regclass AND i.indisprimary
                  ORDER BY array_position(i.indkey::int2[], a.attnum)",
                &[&name],
            )
            .map_err(sql_err)?
            .iter()
            .map(|r| r.get(0))
            .collect();
        let key_cols = key_names.iter().filter_map(|k| columns.iter().position(|c| c == k)).collect();
        Ok(Table {
            name: name.to_string(),
            sql_name,
            locator,
            columns,
            key_cols,
            rows: HashMap::new(),
            pages: HashMap::new(),
            page_of: HashMap::new(),
        })
    }

    fn select_list(&self) -> String {
        let cols: Vec<String> = self.columns.iter().map(|c| quote_ident(c)).collect();
        format!("SELECT ctid, {} FROM {}", cols.join(", "), self.sql_name)
    }

    fn key_of(&self, ctid: &str, row: &Row) -> String {
        if self.key_cols.is_empty() {
            return ctid.to_string();
        }
        let parts: Vec<&str> = self.key_cols.iter().map(|&i| row[i].as_deref().unwrap_or("\u{0}NULL")).collect();
        parts.join("\u{1f}")
    }

    /// Run a SELECT ctid, ... and collect key -> (page, row).
    fn fetch(&self, sql: &mut Client, query: &str) -> Result<HashMap<String, (u32, Row)>, String> {
        let mut out = HashMap::new();
        for msg in sql.simple_query(query).map_err(sql_err)? {
            if let SimpleQueryMessage::Row(r) = msg {
                let ctid = r.get(0).unwrap_or_default().to_string();
                let row: Row = (1..r.len()).map(|i| r.get(i).map(str::to_string)).collect();
                let key = self.key_of(&ctid, &row);
                out.insert(key, (ctid_page(&ctid)?, row));
            }
        }
        Ok(out)
    }

    /// Diff `fresh` (the current contents of `scope` pages, or of the whole
    /// table when `scope` is None) into the mirror; returns the changes.
    fn apply(&mut self, fresh: HashMap<String, (u32, Row)>, scope: Option<&BTreeSet<u32>>, lsn: Lsn, xid: u32) -> Vec<Change> {
        let mut changes = Vec::new();
        let change = |op, key: &String, old: Option<Row>, new: Option<Row>| Change {
            lsn,
            xid,
            commit_time: 0, // set by Mirror::next from the commit record
            table: self.name.clone(),
            op,
            key: key.clone(),
            old,
            new,
        };
        // rows that were in scope before
        let before: HashSet<String> = match scope {
            Some(pages) => pages.iter().filter_map(|p| self.pages.get(p)).flatten().cloned().collect(),
            None => self.rows.keys().cloned().collect(),
        };
        for key in &before {
            if !fresh.contains_key(key) {
                if let Some(old) = self.rows.remove(key) {
                    changes.push(change(Op::Delete, key, Some(old), None));
                }
                self.page_of.remove(key);
            }
        }
        for (key, (_, row)) in &fresh {
            match self.rows.get(key) {
                None => changes.push(change(Op::Insert, key, None, Some(row.clone()))),
                Some(old) if old != row => changes.push(change(Op::Update, key, Some(old.clone()), Some(row.clone()))),
                Some(_) => {}
            }
        }
        // re-index the pages in scope; a row that moved here from a page
        // outside the scope leaves that page's list
        match scope {
            Some(pages) => {
                for p in pages {
                    self.pages.remove(p);
                }
            }
            None => self.pages.clear(),
        }
        for (key, (page, row)) in fresh {
            if let Some(prev) = self.page_of.get(&key).copied() {
                if scope.is_some_and(|s| !s.contains(&prev)) {
                    if let Some(list) = self.pages.get_mut(&prev) {
                        list.retain(|k| k != &key);
                    }
                }
            }
            self.pages.entry(page).or_default().push(key.clone());
            self.page_of.insert(key.clone(), page);
            self.rows.insert(key, row);
        }
        changes.sort_by(|a, b| a.key.cmp(&b.key));
        changes
    }

    fn reload_pages(&mut self, sql: &mut Client, pages: &BTreeSet<u32>, lsn: Lsn, xid: u32) -> Result<Vec<Change>, String> {
        // contiguous pages -> one TID range scan each
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        for &p in pages {
            match ranges.last_mut() {
                Some((_, hi)) if *hi + 1 == p => *hi = p,
                _ => ranges.push((p, p)),
            }
        }
        let mut fresh = HashMap::new();
        for (lo, hi) in ranges {
            let q = format!(
                "{} WHERE ctid >= '({lo},0)'::tid AND ctid < '({},0)'::tid",
                self.select_list(),
                hi as u64 + 1
            );
            fresh.extend(self.fetch(sql, &q)?);
        }
        Ok(self.apply(fresh, Some(pages), lsn, xid))
    }

    fn reload_all(&mut self, sql: &mut Client, lsn: Lsn, xid: u32) -> Result<Vec<Change>, String> {
        let fresh = self.fetch(sql, &self.select_list())?;
        Ok(self.apply(fresh, None, lsn, xid))
    }
}

impl Mirror {
    /// Connect to a standby (or a primary), copy `tables`, and start
    /// following the physical WAL from just before the copy.
    pub fn open(conninfo: &str, tables: &[&str]) -> Result<Mirror, String> {
        let info = ConnInfo::parse(conninfo)?;
        let mut sql = Client::connect(&info.sql_conninfo(), NoTls).map_err(|e| format!("SQL connection: {}", sql_err(e)))?;
        let on_standby: bool = sql.query_one("SELECT pg_is_in_recovery()", &[]).map_err(sql_err)?.get(0);

        // 1. the WAL position to start from: taken *before* the snapshot below
        let start_lsn = current_lsn(&mut sql, on_standby)?;

        // 2. one consistent snapshot: the tables, and who was still running
        sql.batch_execute("BEGIN ISOLATION LEVEL REPEATABLE READ").map_err(sql_err)?;
        let running: Vec<String> = sql
            .query("SELECT x::text FROM pg_snapshot_xip(pg_current_snapshot()) x", &[])
            .map_err(sql_err)?
            .iter()
            .map(|r| r.get(0))
            .collect();
        let running: HashSet<u32> = running.iter().filter_map(|x| x.parse::<u64>().ok()).map(|x| x as u32).collect();
        let mut loaded = Vec::new();
        for name in tables {
            let mut t = Table::describe(&mut sql, name)?;
            let rows = t.fetch(&mut sql, &t.select_list())?;
            t.apply(rows, None, start_lsn, 0);
            loaded.push(t);
        }
        sql.batch_execute("COMMIT").map_err(sql_err)?;
        let db = loaded.first().map(|t| t.locator.db).unwrap_or(0);

        // 3. the WAL reader
        let (tx, rx) = mpsc::channel();
        let reader_info = info.clone();
        thread::Builder::new()
            .name("oredb-wal".into())
            .spawn(move || {
                if let Err(e) = follow_wal(&reader_info, start_lsn, db, running, &tx) {
                    let _ = tx.send(WalEvent::Error(e));
                }
            })
            .map_err(|e| e.to_string())?;

        Ok(Mirror { sql, tables: loaded, events: rx, pending: Default::default(), on_standby, replayed: start_lsn, start_lsn })
    }

    /// The WAL position the mirror started following from.
    pub fn start_lsn(&self) -> Lsn {
        self.start_lsn
    }

    pub fn columns(&self, table: &str) -> Option<&[String]> {
        self.tables.iter().find(|t| t.name == table).map(|t| t.columns.as_slice())
    }

    /// The mirrored rows of a table (key -> row), as of the last change returned.
    pub fn rows(&self, table: &str) -> Option<&HashMap<String, Row>> {
        self.tables.iter().find(|t| t.name == table).map(|t| &t.rows)
    }

    /// The next change, waiting up to `timeout` for one.
    pub fn next(&mut self, timeout: Duration) -> Result<Option<Change>, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(c) = self.pending.pop_front() {
                return Ok(Some(c));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok(WalEvent::Commit { end_lsn, xid, time, pages, files_changed, started_before_us }) => {
                    let mut changes = self.on_commit(end_lsn, xid, pages, files_changed, started_before_us)?;
                    for c in &mut changes {
                        c.commit_time = time;
                    }
                    self.pending.extend(changes);
                }
                Ok(WalEvent::Error(e)) => return Err(e),
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => return Err("the WAL reader stopped".into()),
            }
        }
    }

    fn wait_replayed(&mut self, lsn: Lsn) -> Result<(), String> {
        let started = Instant::now();
        while self.replayed < lsn {
            self.replayed = current_lsn(&mut self.sql, self.on_standby)?;
            if self.replayed >= lsn {
                break;
            }
            if started.elapsed() > Duration::from_secs(60) {
                return Err(format!("the standby has not replayed {lsn} after 60 s (it is at {})", self.replayed));
            }
            thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    fn on_commit(
        &mut self,
        end_lsn: Lsn,
        xid: u32,
        pages: Vec<(RelFileLocator, u32)>,
        files_changed: bool,
        started_before_us: bool,
    ) -> Result<Vec<Change>, String> {
        let mut per_table: HashMap<usize, BTreeSet<u32>> = HashMap::new();
        for (rel, page) in pages {
            if let Some(i) = self.tables.iter().position(|t| t.locator == rel) {
                per_table.entry(i).or_default().insert(page);
            }
        }
        if per_table.is_empty() && !files_changed && !started_before_us {
            return Ok(Vec::new());
        }
        self.wait_replayed(end_lsn)?;
        let mut out = Vec::new();
        let mut full: HashSet<usize> = HashSet::new();
        if started_before_us {
            full.extend(0..self.tables.len());
        }
        if files_changed {
            for i in 0..self.tables.len() {
                let now = Table::describe(&mut self.sql, &self.tables[i].name.clone())?;
                if now.locator != self.tables[i].locator {
                    self.tables[i].locator = now.locator;
                    full.insert(i);
                }
            }
        }
        for i in 0..self.tables.len() {
            if full.contains(&i) {
                out.extend(self.tables[i].reload_all(&mut self.sql, end_lsn, xid)?);
            } else if let Some(pages) = per_table.get(&i) {
                out.extend(self.tables[i].reload_pages(&mut self.sql, pages, end_lsn, xid)?);
            }
        }
        Ok(out)
    }
}

/// The standby's replay position (or the primary's flush position).
fn current_lsn(sql: &mut Client, on_standby: bool) -> Result<Lsn, String> {
    let q = if on_standby { "SELECT pg_last_wal_replay_lsn()::text" } else { "SELECT pg_current_wal_flush_lsn()::text" };
    let s: String = sql.query_one(q, &[]).map_err(sql_err)?.get(0);
    s.parse()
}

/// The WAL reader thread: physical replication -> records -> commits.
fn follow_wal(info: &ConnInfo, start: Lsn, db: u32, running_at_start: HashSet<u32>, tx: &Sender<WalEvent>) -> Result<(), String> {
    let mut c = ReplConnection::connect(info)?;
    let sys = c.identify_system()?;
    let seg = c.wal_segment_size()?;
    let fmt = c.wal_format()?;
    c.start_physical(start.page_start(), sys.timeline, None)?;
    let mut dec = WalDecoder::at_page_boundary(start.page_start(), seg, Some(fmt));

    // per transaction (or subtransaction): pages touched, relation files created
    let mut touched: HashMap<u32, HashSet<(RelFileLocator, u32)>> = HashMap::new();
    let mut created: HashSet<u32> = HashSet::new();
    let mut last_status = Instant::now();

    loop {
        match c.recv(Duration::from_millis(500))? {
            Some(ReplMessage::XLogData { data, .. }) => {
                dec.feed_bytes(&data);
                while let Some(raw) = dec.poll_decode().map_err(|e| e.to_string())? {
                    if raw.lsn < start {
                        continue;
                    }
                    let rec = wal::decode_record(raw.lsn, raw.end_lsn, raw.data, fmt)?;
                    match rec.rmid {
                        consts::RM_HEAP_ID | consts::RM_HEAP2_ID if rec.xid != 0 => {
                            let set = touched.entry(rec.xid).or_default();
                            for b in &rec.blocks {
                                if b.fork == consts::MAIN_FORKNUM && b.rel.db == db {
                                    set.insert((b.rel, b.blkno));
                                }
                            }
                        }
                        consts::RM_SMGR_ID if rec.rmgr_info() == consts::XLOG_SMGR_CREATE && rec.xid != 0 => {
                            // xl_smgr_create: RelFileLocator rlocator; ForkNumber forkNum
                            if rec.main_data.len() >= 12 && u32::from_le_bytes(rec.main_data[4..8].try_into().unwrap()) == db {
                                created.insert(rec.xid);
                            }
                        }
                        consts::RM_XACT_ID => {
                            if let Some(x) = wal::parse_xact(&rec, fmt)? {
                                let mut ids = vec![x.xid];
                                ids.extend(&x.subxacts);
                                match x.kind {
                                    XactKind::Commit | XactKind::CommitPrepared => {
                                        let mut pages = Vec::new();
                                        let mut files_changed = x.dropped_rels.iter().any(|r| r.db == db);
                                        for id in &ids {
                                            if let Some(s) = touched.remove(id) {
                                                pages.extend(s);
                                            }
                                            files_changed |= created.remove(id);
                                        }
                                        let event = WalEvent::Commit {
                                            end_lsn: rec.end_lsn,
                                            xid: x.xid,
                                            time: x.unix_ns(),
                                            pages,
                                            files_changed,
                                            started_before_us: running_at_start.contains(&x.xid),
                                        };
                                        if tx.send(event).is_err() {
                                            return Ok(()); // the Mirror was dropped
                                        }
                                    }
                                    XactKind::Abort | XactKind::AbortPrepared => {
                                        for id in &ids {
                                            touched.remove(id);
                                            created.remove(id);
                                        }
                                    }
                                    XactKind::Prepare => {} // decided later by COMMIT/ROLLBACK PREPARED
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some(ReplMessage::Keepalive { reply_requested: true, .. }) => {
                c.send_status(dec.lsn(), dec.lsn())?;
                last_status = Instant::now();
            }
            Some(ReplMessage::Keepalive { .. }) => {}
            None => {}
        }
        if last_status.elapsed() > Duration::from_secs(5) {
            c.send_status(dec.lsn(), dec.lsn())?;
            last_status = Instant::now();
        }
    }
}
