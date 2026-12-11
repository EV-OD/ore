//! oredb storage v1: one node. Design: doc://ore/assay-design §4.1–4.3.
//!
//! ```text
//! insert ─▶ WAL (fsync, group commit) ─▶ memtable
//!              │ flush: every flush_interval, or flush_bytes of rows
//!              ▼
//!          part (immutable, columnar, zstd; rows sorted by stream, time;
//!                blocks with time range, min/max and a token bloom filter)
//!              │ merge: fanin parts of one level -> one part a level up
//!              ▼
//!          catalog (SQLite): parts, stream index, WAL checkpoint
//! ```
//!
//! Durability: `insert` returns once the events are fsynced to the WAL. A
//! flush records the part and the WAL checkpoint in one catalog
//! transaction, so after a crash every acknowledged event is in exactly one
//! of: a part, or a WAL segment after the checkpoint.

pub mod bloom;
pub mod catalog;
pub mod enc;
pub mod gen;
pub mod log;
pub mod model;
pub mod part;
#[cfg(test)]
mod tests;

pub use enc::{Error, Result};
pub use model::{Event, Labels, Row, Value};

use catalog::{Catalog, PartRec};
use log::Log;
use model::{canonical, decode_batch, encode_batch, field_hash, has_token, parse_key, token_hash};
use part::{Part, PartWriter};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct Options {
    /// rows per block (the unit of skipping and of reading)
    pub block_rows: usize,
    /// flush the memtable when its rows take about this much memory
    pub flush_bytes: usize,
    /// … or when its oldest row is this old
    pub flush_interval: Duration,
    /// merge this many parts of one level into one part of the next
    pub merge_fanin: usize,
    /// parts at this level are not merged further
    pub max_level: u32,
    /// drop data older than this (whole parts; merges drop older rows)
    pub retention: Option<Duration>,
    /// run flushes and merges in background threads
    pub background: bool,
    pub zstd_level: i32,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            block_rows: 65_536,
            flush_bytes: 64 << 20,
            flush_interval: Duration::from_secs(1),
            merge_fanin: 8,
            max_level: 4,
            retention: None,
            background: true,
            zstd_level: 3,
        }
    }
}

/// What a scan keeps. All conditions must hold.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// time >= from (ns)
    pub from: Option<i64>,
    /// time < to (ns)
    pub to: Option<i64>,
    /// stream labels that must be equal: [("service", "api")]
    pub labels: Vec<(String, String)>,
    /// tokens that must all appear in _msg (case-insensitive)
    pub words: Vec<String>,
    /// fields that must equal these values (compared as text)
    pub fields: Vec<(String, String)>,
}

/// How much a scan read and skipped.
#[derive(Debug, Clone, Default)]
pub struct ScanStats {
    pub parts: usize,
    pub parts_skipped: usize,
    pub blocks: usize,
    pub blocks_skipped_time: usize,
    pub blocks_skipped_stream: usize,
    pub blocks_skipped_bloom: usize,
    pub bytes_read: u64,
    pub rows_read: u64,
    pub memtable_rows: u64,
    pub rows_matched: u64,
}

#[derive(Debug, Clone, Default)]
pub struct StoreStats {
    pub parts: usize,
    pub parts_by_level: Vec<usize>,
    pub rows_in_parts: u64,
    pub part_bytes: u64,
    pub bloom_bytes: u64,
    pub blocks: usize,
    pub memtable_rows: usize,
    pub streams: usize,
    pub wal_syncs: u64,
}

#[derive(Default)]
struct Streams {
    by_key: HashMap<String, u32>,
    by_id: HashMap<u32, Arc<(Labels, String)>>,
    persisted: HashSet<u32>,
    next: u32,
}

impl Streams {
    fn id(&mut self, key: &str, labels: Option<Labels>) -> Result<u32> {
        if let Some(&id) = self.by_key.get(key) {
            return Ok(id);
        }
        let labels = match labels {
            Some(l) => l,
            None => parse_key(key)?,
        };
        let id = self.next;
        self.next += 1;
        self.by_key.insert(key.to_string(), id);
        self.by_id.insert(id, Arc::new((labels, key.to_string())));
        Ok(id)
    }
}

#[derive(Default)]
struct Memtable {
    rows: Vec<Row>,
    bytes: usize,
    since: Option<Instant>,
}

struct State {
    mem: Memtable,
    /// a memtable being written as a part (still visible to scans)
    frozen: Option<Arc<Memtable>>,
    parts: Vec<Arc<Part>>,
    next_part: u64,
    /// set when a flush failed half way: reopen the store to recover from the WAL
    poisoned: Option<String>,
}

struct Inner {
    dir: PathBuf,
    opts: Options,
    log: Log,
    /// inserts hold it shared across "WAL append + memtable insert"; a
    /// flush holds it exclusively while it swaps the memtable and rotates
    /// the WAL, so a segment's events are never split across memtables
    gate: RwLock<()>,
    state: Mutex<State>,
    streams: RwLock<Streams>,
    catalog: Mutex<Catalog>,
    flush_lock: Mutex<()>,
    merge_lock: Mutex<()>,
    shutdown: AtomicBool,
    bg_error: Mutex<Option<String>>,
    _lock: fs::File,
}

pub struct Store {
    inner: Arc<Inner>,
    threads: Vec<JoinHandle<()>>,
}

pub fn now_ns() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as i64).unwrap_or(0)
}

impl Store {
    pub fn open(dir: impl AsRef<Path>, opts: Options) -> Result<Store> {
        let dir = dir.as_ref().to_path_buf();
        let (wal_dir, parts_dir) = (dir.join("wal"), dir.join("parts"));
        fs::create_dir_all(&wal_dir)?;
        fs::create_dir_all(&parts_dir)?;
        // one process at a time: the lock is released when the file closes
        let lock = fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("LOCK"))?;
        if lock.try_lock().is_err() {
            return Err(Error(format!("{} is open in another process", dir.display())));
        }
        let catalog = Catalog::open(&dir.join("catalog.db"))?;

        let mut streams = Streams::default();
        for (id, key) in catalog.streams()? {
            let labels = parse_key(&key)?;
            streams.by_key.insert(key.clone(), id);
            streams.by_id.insert(id, Arc::new((labels, key)));
            streams.persisted.insert(id);
            streams.next = streams.next.max(id + 1);
        }

        // parts: open what the catalog lists; anything else in parts/ is an
        // unfinished write or a part whose removal was cut short
        let recs = catalog.parts()?;
        let known: HashSet<&str> = recs.iter().map(|r| r.file.as_str()).collect();
        let mut max_id = 0;
        for e in fs::read_dir(&parts_dir)? {
            let name = e?.file_name().to_string_lossy().to_string();
            if let Some(n) = name.split('.').next().and_then(|h| u64::from_str_radix(h, 16).ok()) {
                max_id = max_id.max(n);
            }
            if !known.contains(name.as_str()) {
                fs::remove_file(parts_dir.join(&name))?;
            }
        }
        let mut parts = Vec::new();
        for r in &recs {
            parts.push(Arc::new(Part::open(r.id, &parts_dir.join(&r.file))?));
            max_id = max_id.max(r.id);
        }

        // replay the WAL after the checkpoint into the memtable
        let ckpt = catalog.meta("wal_checkpoint")?.unwrap_or(0) as u64;
        let mut mem = Memtable::default();
        let last = log::replay(&wal_dir, ckpt, |payload| {
            decode_batch(payload, |key, time, msg, fields| {
                let stream = streams.id(key, None)?;
                let row = Row { stream, time, msg, fields };
                mem.bytes += row.mem_size();
                mem.rows.push(row);
                Ok(())
            })
        })?;
        if !mem.rows.is_empty() {
            mem.since = Some(Instant::now());
        }
        let log = Log::open(&wal_dir, last + 1)?;

        let inner = Arc::new(Inner {
            dir,
            opts: opts.clone(),
            log,
            gate: RwLock::new(()),
            state: Mutex::new(State { mem, frozen: None, parts, next_part: max_id + 1, poisoned: None }),
            streams: RwLock::new(streams),
            catalog: Mutex::new(catalog),
            flush_lock: Mutex::new(()),
            merge_lock: Mutex::new(()),
            shutdown: AtomicBool::new(false),
            bg_error: Mutex::new(None),
            _lock: lock,
        });
        let mut threads = Vec::new();
        if opts.background {
            for job in 0..2 {
                let inner = inner.clone();
                threads.push(std::thread::spawn(move || {
                    while !inner.shutdown.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(if job == 0 { 20 } else { 100 }));
                        let r = if job == 0 { inner.flush_if_due() } else { inner.merge_and_retain() };
                        if let Err(e) = r {
                            eprintln!("oredb store: background {}: {e}", if job == 0 { "flush" } else { "merge" });
                            *inner.bg_error.lock().unwrap() = Some(e.0);
                            std::thread::sleep(Duration::from_secs(1));
                        }
                    }
                }));
            }
        }
        Ok(Store { inner, threads })
    }

    /// Append events. Returns once they are durable (fsynced to the WAL).
    pub fn insert(&self, events: &[Event]) -> Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let keyed: Vec<(Labels, String)> = events.iter().map(|e| canonical(&e.stream)).collect();
        let payload = encode_batch(&keyed.iter().zip(events).map(|((_, k), e)| (k.clone(), e)).collect::<Vec<_>>());
        let over = {
            let _g = self.inner.gate.read().unwrap();
            if let Some(p) = &self.inner.state.lock().unwrap().poisoned {
                return Err(Error(format!("store needs reopening: {p}")));
            }
            self.inner.log.append(&payload)?;
            let ids: Vec<u32> = {
                let mut s = self.inner.streams.write().unwrap();
                keyed.into_iter().map(|(l, k)| s.id(&k, Some(l))).collect::<Result<_>>()?
            };
            let mut st = self.inner.state.lock().unwrap();
            if st.mem.since.is_none() {
                st.mem.since = Some(Instant::now());
            }
            for (e, id) in events.iter().zip(ids) {
                let row = Row { stream: id, time: e.time, msg: e.msg.clone(), fields: e.fields.clone() };
                st.mem.bytes += row.mem_size();
                st.mem.rows.push(row);
            }
            st.mem.bytes > 2 * self.inner.opts.flush_bytes
        };
        // back-pressure: if flushes fall behind, the inserter helps
        if over {
            self.inner.flush()?;
        }
        Ok(())
    }

    /// Write the memtable as a part now. Returns false if it was empty.
    pub fn flush(&self) -> Result<bool> {
        self.inner.flush()
    }

    /// Run one merge if some level has enough parts. Returns whether it merged.
    pub fn merge_once(&self) -> Result<bool> {
        self.inner.merge_once()
    }

    /// Merge until no level has enough parts.
    pub fn compact(&self) -> Result<usize> {
        let mut n = 0;
        while self.inner.merge_once()? {
            n += 1;
        }
        Ok(n)
    }

    /// Drop parts whose newest row is older than `cutoff` (ns). Returns how many.
    pub fn retain_before(&self, cutoff: i64) -> Result<usize> {
        self.inner.retain_before(cutoff)
    }

    pub fn labels(&self, stream: u32) -> Option<Labels> {
        self.inner.streams.read().unwrap().by_id.get(&stream).map(|l| l.0.clone())
    }

    pub fn dir(&self) -> &Path {
        &self.inner.dir
    }

    pub fn background_error(&self) -> Option<String> {
        self.inner.bg_error.lock().unwrap().clone()
    }

    pub fn stats(&self) -> StoreStats {
        let st = self.inner.state.lock().unwrap();
        let mut s = StoreStats { parts: st.parts.len(), memtable_rows: st.mem.rows.len(), ..Default::default() };
        if let Some(f) = &st.frozen {
            s.memtable_rows += f.rows.len();
        }
        for p in &st.parts {
            let l = p.level as usize;
            if s.parts_by_level.len() <= l {
                s.parts_by_level.resize(l + 1, 0);
            }
            s.parts_by_level[l] += 1;
            s.rows_in_parts += p.footer.rows;
            s.part_bytes += p.file_size;
            s.blocks += p.footer.blocks.len();
            s.bloom_bytes += p.footer.blocks.iter().map(|b| b.bloom.size_bytes() as u64).sum::<u64>();
        }
        drop(st);
        s.streams = self.inner.streams.read().unwrap().by_id.len();
        s.wal_syncs = self.inner.log.syncs();
        s
    }

    /// Oldest and newest event time in the store (parts and memtable), if any.
    pub fn time_range(&self) -> (Option<i64>, Option<i64>) {
        let st = self.inner.state.lock().unwrap();
        let mut lo: Option<i64> = None;
        let mut hi: Option<i64> = None;
        let mut see = |a: i64, b: i64| {
            lo = Some(lo.map_or(a, |x| x.min(a)));
            hi = Some(hi.map_or(b, |x| x.max(b)));
        };
        for p in &st.parts {
            if p.footer.rows > 0 {
                see(p.footer.min_time, p.footer.max_time);
            }
        }
        for r in st.mem.rows.iter().chain(st.frozen.iter().flat_map(|f| f.rows.iter())) {
            see(r.time, r.time);
        }
        (lo, hi)
    }

    /// Call `each` for every row that passes the filter (stopping when it
    /// returns false). Rows come part by part, then from the memtable: not
    /// in global time order.
    pub fn scan(&self, f: &Filter, mut each: impl FnMut(&Labels, &Row) -> bool) -> Result<ScanStats> {
        let inner = &self.inner;
        let mut stats = ScanStats::default();
        let words: Vec<String> = f.words.iter().map(|w| w.to_lowercase()).collect();
        let mut hashes: Vec<u64> = words.iter().map(|w| token_hash(w)).collect();
        hashes.extend(f.fields.iter().map(|(k, v)| field_hash(k, v)));
        let from = f.from.unwrap_or(i64::MIN);
        let to = f.to.unwrap_or(i64::MAX);

        let labels: HashMap<u32, Arc<(Labels, String)>> = inner.streams.read().unwrap().by_id.clone();
        let wanted: Option<Vec<u32>> = if f.labels.is_empty() {
            None
        } else {
            let mut v: Vec<u32> = labels
                .iter()
                .filter(|(_, l)| f.labels.iter().all(|(k, val)| l.0.iter().any(|(a, b)| a == k && b == val)))
                .map(|(id, _)| *id)
                .collect();
            v.sort();
            Some(v)
        };
        let stream_ok = |s: u32| wanted.as_ref().is_none_or(|w| w.binary_search(&s).is_ok());
        let range_has_stream =
            |lo: u32, hi: u32| wanted.as_ref().is_none_or(|w| w.iter().any(|s| *s >= lo && *s <= hi));
        let row_ok = |r: &Row| {
            r.time >= from
                && r.time < to
                && stream_ok(r.stream)
                && words.iter().all(|w| has_token(&r.msg, w))
                && f.fields.iter().all(|(k, v)| r.field(k).is_some_and(|x| match x {
                    Value::Str(s) => s == v,
                    other => other.to_string() == *v,
                }))
        };

        let (parts, frozen, mem_rows) = {
            let st = inner.state.lock().unwrap();
            let mem: Vec<Row> = st.mem.rows.iter().filter(|r| row_ok(r)).cloned().collect();
            stats.memtable_rows = st.mem.rows.len() as u64;
            (st.parts.clone(), st.frozen.clone(), mem)
        };
        let no_labels: Arc<(Labels, String)> = Arc::new((vec![], String::new()));
        let lab = |s: u32| labels.get(&s).cloned().unwrap_or_else(|| no_labels.clone());

        for p in &parts {
            stats.parts += 1;
            let ft = &p.footer;
            if ft.max_time < from || ft.min_time >= to || wanted.as_ref().is_some_and(|w| !w.iter().any(|s| ft.streams.binary_search(s).is_ok())) {
                stats.parts_skipped += 1;
                stats.blocks += ft.blocks.len();
                continue;
            }
            for (bi, b) in ft.blocks.iter().enumerate() {
                stats.blocks += 1;
                if b.max_time < from || b.min_time >= to {
                    stats.blocks_skipped_time += 1;
                    continue;
                }
                if !range_has_stream(b.min_stream, b.max_stream) {
                    stats.blocks_skipped_stream += 1;
                    continue;
                }
                if !hashes.iter().all(|h| b.bloom.contains(*h)) {
                    stats.blocks_skipped_bloom += 1;
                    continue;
                }
                let (rows, bytes) = p.read_block(bi)?;
                stats.bytes_read += bytes;
                stats.rows_read += rows.len() as u64;
                for r in &rows {
                    if row_ok(r) {
                        stats.rows_matched += 1;
                        if !each(&lab(r.stream).0, r) {
                            return Ok(stats);
                        }
                    }
                }
            }
        }
        if let Some(fz) = frozen {
            stats.memtable_rows += fz.rows.len() as u64;
            for r in fz.rows.iter().filter(|r| row_ok(r)) {
                stats.rows_matched += 1;
                if !each(&lab(r.stream).0, r) {
                    return Ok(stats);
                }
            }
        }
        for r in &mem_rows {
            stats.rows_matched += 1;
            if !each(&lab(r.stream).0, r) {
                return Ok(stats);
            }
        }
        Ok(stats)
    }

    /// Stop background work and flush the memtable.
    pub fn close(mut self) -> Result<()> {
        self.stop_threads();
        self.inner.flush()?;
        Ok(())
    }

    fn stop_threads(&mut self) {
        self.inner.shutdown.store(true, Ordering::SeqCst);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for Store {
    /// Without `close`, unflushed rows stay in the WAL and are replayed on open.
    fn drop(&mut self) {
        self.stop_threads();
    }
}

impl Inner {
    fn parts_dir(&self) -> PathBuf {
        self.dir.join("parts")
    }

    fn alloc_part(&self) -> (u64, String) {
        let mut st = self.state.lock().unwrap();
        let id = st.next_part;
        st.next_part += 1;
        (id, format!("{id:016x}.part"))
    }

    fn flush_if_due(&self) -> Result<()> {
        let due = {
            let st = self.state.lock().unwrap();
            !st.mem.rows.is_empty()
                && (st.mem.bytes >= self.opts.flush_bytes || st.mem.since.is_some_and(|s| s.elapsed() >= self.opts.flush_interval))
        };
        if due {
            self.flush()?;
        }
        Ok(())
    }

    fn merge_and_retain(&self) -> Result<()> {
        if let Some(r) = self.opts.retention {
            self.retain_before(now_ns() - r.as_nanos() as i64)?;
        }
        // keep merging while some level has enough parts, so higher levels
        // get their turn even when flushes are frequent
        while !self.shutdown.load(Ordering::SeqCst) {
            if !self.merge_once()? {
                break;
            }
        }
        Ok(())
    }

    fn flush(&self) -> Result<bool> {
        let _f = self.flush_lock.lock().unwrap();
        let (mem, ckpt) = {
            let _g = self.gate.write().unwrap();
            let mut st = self.state.lock().unwrap();
            if st.mem.rows.is_empty() {
                return Ok(false);
            }
            let seg = self.log.rotate()?;
            let m = Arc::new(std::mem::take(&mut st.mem));
            st.frozen = Some(m.clone());
            (m, seg)
        };
        let r = self.write_flush(&mem, ckpt);
        if let Err(e) = &r {
            // the rows are safe in the WAL; refuse writes until reopened
            self.state.lock().unwrap().poisoned = Some(e.0.clone());
        }
        r
    }

    fn write_flush(&self, mem: &Memtable, ckpt: u64) -> Result<bool> {
        let (id, file) = self.alloc_part();
        let path = self.parts_dir().join(&file);
        let mut idx: Vec<usize> = (0..mem.rows.len()).collect();
        idx.sort_by_key(|&i| (mem.rows[i].stream, mem.rows[i].time));
        let mut w = PartWriter::create(&path, 0)?;
        for chunk in idx.chunks(self.opts.block_rows) {
            let refs: Vec<&Row> = chunk.iter().map(|&i| &mem.rows[i]).collect();
            w.write_block(&refs, self.opts.zstd_level)?;
        }
        let footer = w.finish()?;
        let part = Part::open(id, &path)?;
        let new_streams: Vec<(u32, String)> = {
            let s = self.streams.read().unwrap();
            footer.streams.iter().filter(|id| !s.persisted.contains(id)).map(|id| (*id, s.by_id[id].1.clone())).collect()
        };
        let rec = PartRec { id, file, level: 0, rows: footer.rows, bytes: part.file_size, min_time: footer.min_time, max_time: footer.max_time };
        self.catalog.lock().unwrap().commit_flush(&new_streams, &rec, &footer.streams, ckpt)?;
        {
            let mut s = self.streams.write().unwrap();
            for (id, _) in &new_streams {
                s.persisted.insert(*id);
            }
        }
        {
            let mut st = self.state.lock().unwrap();
            st.parts.push(Arc::new(part));
            st.frozen = None;
        }
        self.log.remove_upto(ckpt)?;
        Ok(true)
    }

    fn merge_once(&self) -> Result<bool> {
        let _m = self.merge_lock.lock().unwrap();
        let pick: Vec<Arc<Part>> = {
            let st = self.state.lock().unwrap();
            let mut pick = Vec::new();
            for level in 0..self.opts.max_level {
                let mut at: Vec<Arc<Part>> = st.parts.iter().filter(|p| p.level == level).cloned().collect();
                if at.len() >= self.opts.merge_fanin.max(2) {
                    at.sort_by_key(|p| p.id);
                    at.truncate(self.opts.merge_fanin.max(2));
                    pick = at;
                    break;
                }
            }
            pick
        };
        if pick.is_empty() {
            return Ok(false);
        }
        let level = pick.iter().map(|p| p.level).max().unwrap() + 1;
        let cutoff = self.opts.retention.map(|r| now_ns() - r.as_nanos() as i64).unwrap_or(i64::MIN);
        let (id, file) = self.alloc_part();
        let path = self.parts_dir().join(&file);
        let mut w = PartWriter::create(&path, level as i32)?;

        // k-way merge by (stream, time); ties keep the older part's row first
        struct Cursor {
            part: Arc<Part>,
            block: usize,
            rows: std::vec::IntoIter<Row>,
        }
        impl Cursor {
            fn next(&mut self) -> Result<Option<Row>> {
                loop {
                    if let Some(r) = self.rows.next() {
                        return Ok(Some(r));
                    }
                    if self.block >= self.part.footer.blocks.len() {
                        return Ok(None);
                    }
                    self.rows = self.part.read_block(self.block)?.0.into_iter();
                    self.block += 1;
                }
            }
        }
        let mut cursors: Vec<Cursor> = pick.iter().map(|p| Cursor { part: p.clone(), block: 0, rows: Vec::new().into_iter() }).collect();
        let mut heads: Vec<Option<Row>> = Vec::with_capacity(cursors.len());
        let mut heap = BinaryHeap::new();
        for (i, c) in cursors.iter_mut().enumerate() {
            let r = c.next()?;
            if let Some(r) = &r {
                heap.push(Reverse((r.stream, r.time, i)));
            }
            heads.push(r);
        }
        let mut out: Vec<Row> = Vec::with_capacity(self.opts.block_rows);
        while let Some(Reverse((_, _, i))) = heap.pop() {
            let row = heads[i].take().unwrap();
            if let Some(n) = cursors[i].next()? {
                heap.push(Reverse((n.stream, n.time, i)));
                heads[i] = Some(n);
            }
            if row.time < cutoff {
                continue;
            }
            out.push(row);
            if out.len() == self.opts.block_rows {
                w.write_block(&out.iter().collect::<Vec<_>>(), self.opts.zstd_level)?;
                out.clear();
            }
        }
        w.write_block(&out.iter().collect::<Vec<_>>(), self.opts.zstd_level)?;
        let removed: Vec<u64> = pick.iter().map(|p| p.id).collect();
        let new_part = if w.rows() == 0 {
            w.abort();
            self.catalog.lock().unwrap().remove_parts(&removed)?;
            None
        } else {
            let footer = w.finish()?;
            let part = Part::open(id, &path)?;
            let rec = PartRec { id, file, level, rows: footer.rows, bytes: part.file_size, min_time: footer.min_time, max_time: footer.max_time };
            self.catalog.lock().unwrap().commit_merge(&rec, &footer.streams, &removed)?;
            Some(Arc::new(part))
        };
        let mut st = self.state.lock().unwrap();
        st.parts.retain(|p| !removed.contains(&p.id));
        if let Some(p) = new_part {
            st.parts.push(p);
            st.parts.sort_by_key(|p| p.id);
        }
        for p in &pick {
            p.mark_obsolete();
        }
        Ok(true)
    }

    fn retain_before(&self, cutoff: i64) -> Result<usize> {
        let _m = self.merge_lock.lock().unwrap();
        let doomed: Vec<Arc<Part>> = self.state.lock().unwrap().parts.iter().filter(|p| p.footer.max_time < cutoff).cloned().collect();
        if doomed.is_empty() {
            return Ok(0);
        }
        let ids: Vec<u64> = doomed.iter().map(|p| p.id).collect();
        self.catalog.lock().unwrap().remove_parts(&ids)?;
        self.state.lock().unwrap().parts.retain(|p| !ids.contains(&p.id));
        for p in &doomed {
            p.mark_obsolete();
        }
        Ok(doomed.len())
    }
}
