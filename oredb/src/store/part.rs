//! Immutable part files.
//!
//! ```text
//! "ORPART01"
//! block 0: one zstd chunk per column (_time, _stream, _msg, then fields)
//! block 1: …
//! footer: per block {rows, time range, stream range, bloom, columns}, the
//!         part's stream ids
//! footer length u64 LE, footer crc32c u32 LE, "ORPEND01"
//! ```
//! Rows are sorted by (stream, time). Column encodings before zstd:
//! * `_time`: zigzag varint deltas
//! * `_stream`: run-length (id, count) pairs
//! * `_msg`: length-prefixed strings
//! * fields: a presence bitmap, then the non-null values. Each field column
//!   has one type per block: Int (varint deltas), Float, Bool, or Str
//!   (dictionary when values repeat, plain otherwise). Ints mixed with
//!   floats become floats; any other mix becomes strings.

use super::bloom::Bloom;
use super::enc::{put_bytes, put_ivar, put_uvar, Error, Rd, Result};
use super::model::{field_hash, for_each_token, token_hash, Row, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const MAGIC: &[u8; 8] = b"ORPART01";
const END: &[u8; 8] = b"ORPEND01";

const K_TIME: u8 = 0;
const K_STREAM: u8 = 1;
const K_MSG: u8 = 2;
const K_STR: u8 = 3;
const K_INT: u8 = 4;
const K_FLOAT: u8 = 5;
const K_BOOL: u8 = 6;

#[derive(Debug, Clone)]
pub struct ColMeta {
    pub name: String,
    pub kind: u8,
    pub off: u64,
    pub len: u64,
    pub raw_len: u64,
    /// numeric columns: smallest and largest value (NaN when unknown)
    pub min: f64,
    pub max: f64,
}

#[derive(Debug, Clone)]
pub struct BlockMeta {
    pub rows: u32,
    pub min_time: i64,
    pub max_time: i64,
    pub min_stream: u32,
    pub max_stream: u32,
    pub bloom: Bloom,
    pub cols: Vec<ColMeta>,
}

#[derive(Debug, Clone)]
pub struct Footer {
    pub blocks: Vec<BlockMeta>,
    pub streams: Vec<u32>,
    pub rows: u64,
    pub min_time: i64,
    pub max_time: i64,
}

// ---------------------------------------------------------------- writing

pub struct PartWriter {
    tmp: PathBuf,
    path: PathBuf,
    out: BufWriter<File>,
    off: u64,
    blocks: Vec<BlockMeta>,
    streams: BTreeSet<u32>,
    level: i32,
    rows: u64,
    min_time: i64,
    max_time: i64,
    last: Option<(u32, i64)>,
}

fn bitmap(present: impl Iterator<Item = bool>, rows: usize) -> Vec<u8> {
    let mut b = vec![0u8; rows.div_ceil(8)];
    for (i, p) in present.enumerate() {
        if p {
            b[i / 8] |= 1 << (i % 8);
        }
    }
    b
}

impl PartWriter {
    /// Write to `<path>.tmp`; `finish` renames it to `path`.
    pub fn create(path: &Path, level: i32) -> Result<PartWriter> {
        let tmp = path.with_extension("tmp");
        let f = OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
        let mut out = BufWriter::with_capacity(1 << 20, f);
        out.write_all(MAGIC)?;
        Ok(PartWriter {
            tmp,
            path: path.to_path_buf(),
            out,
            off: MAGIC.len() as u64,
            blocks: vec![],
            streams: BTreeSet::new(),
            level,
            rows: 0,
            min_time: i64::MAX,
            max_time: i64::MIN,
            last: None,
        })
    }

    fn chunk(&mut self, name: &str, kind: u8, raw: &[u8], minmax: (f64, f64), zlevel: i32) -> Result<ColMeta> {
        let z = zstd::bulk::compress(raw, zlevel)?;
        self.out.write_all(&z)?;
        let m = ColMeta { name: name.to_string(), kind, off: self.off, len: z.len() as u64, raw_len: raw.len() as u64, min: minmax.0, max: minmax.1 };
        self.off += z.len() as u64;
        Ok(m)
    }

    /// Write one block. Rows must continue the (stream, time) order.
    pub fn write_block(&mut self, rows: &[&Row], zlevel: i32) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let n = rows.len();
        for r in rows {
            let k = (r.stream, r.time);
            if let Some(l) = self.last {
                if k < l {
                    return Err(Error(format!("rows out of order: {k:?} after {l:?}")));
                }
            }
            self.last = Some(k);
        }
        let mut hashes: HashSet<u64> = HashSet::new();

        // _time
        let mut raw = Vec::with_capacity(n * 3);
        let (mut prev, mut tmin, mut tmax) = (0i64, i64::MAX, i64::MIN);
        for r in rows {
            put_ivar(&mut raw, r.time.wrapping_sub(prev));
            prev = r.time;
            tmin = tmin.min(r.time);
            tmax = tmax.max(r.time);
        }
        let mut cols = vec![self.chunk("_time", K_TIME, &raw, (tmin as f64, tmax as f64), zlevel)?];

        // _stream (run-length)
        raw.clear();
        let mut i = 0;
        while i < n {
            let s = rows[i].stream;
            let mut j = i;
            while j < n && rows[j].stream == s {
                j += 1;
            }
            put_uvar(&mut raw, s as u64);
            put_uvar(&mut raw, (j - i) as u64);
            self.streams.insert(s);
            i = j;
        }
        cols.push(self.chunk("_stream", K_STREAM, &raw, (f64::NAN, f64::NAN), zlevel)?);

        // _msg
        raw.clear();
        for r in rows {
            put_bytes(&mut raw, r.msg.as_bytes());
            for_each_token(&r.msg, |t| {
                hashes.insert(token_hash(t));
            });
        }
        cols.push(self.chunk("_msg", K_MSG, &raw, (f64::NAN, f64::NAN), zlevel)?);

        // fields, in first-seen order
        let mut names: Vec<&str> = Vec::new();
        let mut index: HashMap<&str, usize> = HashMap::new();
        for r in rows {
            for (name, _) in &r.fields {
                if !index.contains_key(name.as_str()) {
                    index.insert(name, names.len());
                    names.push(name);
                }
            }
        }
        for name in names {
            let vals: Vec<Option<&Value>> = rows.iter().map(|r| r.field(name)).collect();
            let present = || vals.iter().map(|v| v.is_some());
            let (mut ints, mut floats, mut bools, mut others) = (0, 0, 0, 0);
            for v in vals.iter().flatten() {
                match v {
                    Value::Int(_) => ints += 1,
                    Value::Float(_) => floats += 1,
                    Value::Bool(_) => bools += 1,
                    Value::Str(_) => others += 1,
                }
            }
            raw.clear();
            raw.extend(bitmap(present(), n));
            let nonnull = ints + floats + bools + others;
            let (kind, minmax) = if others == 0 && bools == 0 && floats == 0 {
                let (mut prev, mut lo, mut hi) = (0i64, i64::MAX, i64::MIN);
                for v in vals.iter().flatten() {
                    let Value::Int(x) = v else { unreachable!() };
                    put_ivar(&mut raw, x.wrapping_sub(prev));
                    prev = *x;
                    lo = lo.min(*x);
                    hi = hi.max(*x);
                    hashes.insert(field_hash(name, &x.to_string()));
                }
                (K_INT, (lo as f64, hi as f64))
            } else if others == 0 && bools == 0 {
                let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
                for v in vals.iter().flatten() {
                    let x = match v {
                        Value::Int(i) => *i as f64,
                        Value::Float(x) => *x,
                        _ => unreachable!(),
                    };
                    raw.extend_from_slice(&x.to_le_bytes());
                    if !x.is_nan() {
                        lo = lo.min(x);
                        hi = hi.max(x);
                    }
                }
                (K_FLOAT, (lo, hi))
            } else if others == 0 && ints == 0 && floats == 0 {
                for v in vals.iter().flatten() {
                    let Value::Bool(b) = v else { unreachable!() };
                    raw.push(*b as u8);
                    hashes.insert(field_hash(name, if *b { "true" } else { "false" }));
                }
                (K_BOOL, (f64::NAN, f64::NAN))
            } else {
                let strs: Vec<String> = vals.iter().flatten().map(|v| v.to_string()).collect();
                let mut dict: HashMap<&str, u32> = HashMap::new();
                for s in &strs {
                    let l = dict.len() as u32;
                    dict.entry(s).or_insert(l);
                    hashes.insert(field_hash(name, s));
                }
                if dict.len() * 4 <= nonnull && dict.len() < 1 << 20 {
                    raw.push(1);
                    let mut order: Vec<(&str, u32)> = dict.iter().map(|(k, v)| (*k, *v)).collect();
                    order.sort_by_key(|x| x.1);
                    put_uvar(&mut raw, order.len() as u64);
                    for (s, _) in &order {
                        put_bytes(&mut raw, s.as_bytes());
                    }
                    for s in &strs {
                        put_uvar(&mut raw, dict[s.as_str()] as u64);
                    }
                } else {
                    raw.push(0);
                    for s in &strs {
                        put_bytes(&mut raw, s.as_bytes());
                    }
                }
                (K_STR, (f64::NAN, f64::NAN))
            };
            cols.push(self.chunk(name, kind, &raw, minmax, zlevel)?);
        }

        let mut bloom = Bloom::with_capacity(hashes.len());
        for h in hashes {
            bloom.insert(h);
        }
        self.blocks.push(BlockMeta {
            rows: n as u32,
            min_time: tmin,
            max_time: tmax,
            min_stream: rows[0].stream,
            max_stream: rows[n - 1].stream,
            bloom,
            cols,
        });
        self.rows += n as u64;
        self.min_time = self.min_time.min(tmin);
        self.max_time = self.max_time.max(tmax);
        Ok(())
    }

    pub fn rows(&self) -> u64 {
        self.rows
    }

    /// Give up: remove the unfinished file.
    pub fn abort(self) {
        let tmp = self.tmp.clone();
        drop(self);
        let _ = fs::remove_file(tmp);
    }

    /// Write the footer, sync, and rename into place.
    pub fn finish(mut self) -> Result<Footer> {
        let footer = Footer {
            blocks: std::mem::take(&mut self.blocks),
            streams: self.streams.iter().copied().collect(),
            rows: self.rows,
            min_time: self.min_time,
            max_time: self.max_time,
        };
        let mut f = Vec::new();
        put_uvar(&mut f, self.level as u64);
        put_uvar(&mut f, footer.rows);
        put_ivar(&mut f, footer.min_time);
        put_ivar(&mut f, footer.max_time);
        put_uvar(&mut f, footer.streams.len() as u64);
        for s in &footer.streams {
            put_uvar(&mut f, *s as u64);
        }
        put_uvar(&mut f, footer.blocks.len() as u64);
        for b in &footer.blocks {
            put_uvar(&mut f, b.rows as u64);
            put_ivar(&mut f, b.min_time);
            put_ivar(&mut f, b.max_time);
            put_uvar(&mut f, b.min_stream as u64);
            put_uvar(&mut f, b.max_stream as u64);
            b.bloom.encode(&mut f);
            put_uvar(&mut f, b.cols.len() as u64);
            for c in &b.cols {
                put_bytes(&mut f, c.name.as_bytes());
                f.push(c.kind);
                put_uvar(&mut f, c.off);
                put_uvar(&mut f, c.len);
                put_uvar(&mut f, c.raw_len);
                f.extend_from_slice(&c.min.to_le_bytes());
                f.extend_from_slice(&c.max.to_le_bytes());
            }
        }
        self.out.write_all(&f)?;
        self.out.write_all(&(f.len() as u64).to_le_bytes())?;
        self.out.write_all(&crc32c::crc32c(&f).to_le_bytes())?;
        self.out.write_all(END)?;
        let file = self.out.into_inner().map_err(|e| Error(e.to_string()))?;
        file.sync_all()?;
        fs::rename(&self.tmp, &self.path)?;
        if let Some(dir) = self.path.parent() {
            File::open(dir)?.sync_all()?;
        }
        Ok(footer)
    }
}

// ---------------------------------------------------------------- reading

/// An open part. Its file is deleted when the part is marked obsolete (it
/// was merged or expired) and the last reader drops it.
pub struct Part {
    pub id: u64,
    pub path: PathBuf,
    pub level: u32,
    pub footer: Footer,
    pub file_size: u64,
    file: File,
    obsolete: AtomicBool,
}

impl Drop for Part {
    fn drop(&mut self) {
        if self.obsolete.load(Ordering::SeqCst) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl Part {
    pub fn open(id: u64, path: &Path) -> Result<Part> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let bad = |what: &str| Error::corrupt(format!("part {}: {what}", path.display()));
        if size < 8 + 20 {
            return Err(bad("too short"));
        }
        let mut tail = [0u8; 20];
        file.read_exact_at(&mut tail, size - 20)?;
        if &tail[12..] != END {
            return Err(bad("no end marker (unfinished write?)"));
        }
        let flen = u64::from_le_bytes(tail[..8].try_into().unwrap());
        let crc = u32::from_le_bytes(tail[8..12].try_into().unwrap());
        if flen > size - 28 {
            return Err(bad("footer length"));
        }
        let mut f = vec![0u8; flen as usize];
        file.read_exact_at(&mut f, size - 20 - flen)?;
        if crc32c::crc32c(&f) != crc {
            return Err(bad("footer checksum"));
        }
        let mut r = Rd::new(&f);
        let level = r.uvar()? as u32;
        let rows = r.uvar()?;
        let min_time = r.ivar()?;
        let max_time = r.ivar()?;
        let ns = r.uvar()?;
        let mut streams = Vec::with_capacity(ns as usize);
        for _ in 0..ns {
            streams.push(r.uvar()? as u32);
        }
        let nb = r.uvar()?;
        let mut blocks = Vec::with_capacity(nb as usize);
        for _ in 0..nb {
            let rows = r.uvar()? as u32;
            let min_time = r.ivar()?;
            let max_time = r.ivar()?;
            let min_stream = r.uvar()? as u32;
            let max_stream = r.uvar()? as u32;
            let bloom = Bloom::decode(&mut r)?;
            let nc = r.uvar()?;
            let mut cols = Vec::with_capacity(nc as usize);
            for _ in 0..nc {
                cols.push(ColMeta {
                    name: r.str()?.to_string(),
                    kind: r.u8()?,
                    off: r.uvar()?,
                    len: r.uvar()?,
                    raw_len: r.uvar()?,
                    min: r.f64le()?,
                    max: r.f64le()?,
                });
            }
            blocks.push(BlockMeta { rows, min_time, max_time, min_stream, max_stream, bloom, cols });
        }
        Ok(Part {
            id,
            path: path.to_path_buf(),
            level,
            footer: Footer { blocks, streams, rows, min_time, max_time },
            file_size: size,
            file,
            obsolete: AtomicBool::new(false),
        })
    }

    pub fn mark_obsolete(&self) {
        self.obsolete.store(true, Ordering::SeqCst);
    }

    fn column(&self, c: &ColMeta) -> Result<Vec<u8>> {
        let mut z = vec![0u8; c.len as usize];
        self.file.read_exact_at(&mut z, c.off)?;
        let raw = zstd::bulk::decompress(&z, c.raw_len as usize)?;
        if raw.len() as u64 != c.raw_len {
            return Err(Error::corrupt(format!("column {} size", c.name)));
        }
        Ok(raw)
    }

    /// Read and decode block `b`. Returns the rows and the bytes read.
    pub fn read_block(&self, b: usize) -> Result<(Vec<Row>, u64)> {
        let meta = &self.footer.blocks[b];
        let n = meta.rows as usize;
        let mut rows: Vec<Row> = (0..n).map(|_| Row { stream: 0, time: 0, msg: String::new(), fields: Vec::new() }).collect();
        let mut bytes = 0;
        for c in &meta.cols {
            bytes += c.len;
            let raw = self.column(c)?;
            let mut r = Rd::new(&raw);
            match c.kind {
                K_TIME => {
                    let mut prev = 0i64;
                    for row in rows.iter_mut() {
                        prev = prev.wrapping_add(r.ivar()?);
                        row.time = prev;
                    }
                }
                K_STREAM => {
                    let mut i = 0;
                    while i < n {
                        let s = r.uvar()? as u32;
                        let run = r.uvar()? as usize;
                        if run == 0 || i + run > n {
                            return Err(Error::corrupt("stream runs"));
                        }
                        for row in &mut rows[i..i + run] {
                            row.stream = s;
                        }
                        i += run;
                    }
                }
                K_MSG => {
                    for row in rows.iter_mut() {
                        row.msg = r.str()?.to_string();
                    }
                }
                K_STR | K_INT | K_FLOAT | K_BOOL => {
                    let bm = r.take(n.div_ceil(8))?.to_vec();
                    let present = |i: usize| bm[i / 8] & (1 << (i % 8)) != 0;
                    match c.kind {
                        K_INT => {
                            let mut prev = 0i64;
                            for (i, row) in rows.iter_mut().enumerate() {
                                if present(i) {
                                    prev = prev.wrapping_add(r.ivar()?);
                                    row.fields.push((c.name.clone(), Value::Int(prev)));
                                }
                            }
                        }
                        K_FLOAT => {
                            for (i, row) in rows.iter_mut().enumerate() {
                                if present(i) {
                                    row.fields.push((c.name.clone(), Value::Float(r.f64le()?)));
                                }
                            }
                        }
                        K_BOOL => {
                            for (i, row) in rows.iter_mut().enumerate() {
                                if present(i) {
                                    row.fields.push((c.name.clone(), Value::Bool(r.u8()? != 0)));
                                }
                            }
                        }
                        _ => {
                            let mode = r.u8()?;
                            let dict: Vec<&str> = if mode == 1 {
                                let k = r.uvar()?;
                                (0..k).map(|_| r.str()).collect::<Result<_>>()?
                            } else {
                                vec![]
                            };
                            for (i, row) in rows.iter_mut().enumerate() {
                                if present(i) {
                                    let s = if mode == 1 {
                                        *dict.get(r.uvar()? as usize).ok_or_else(|| Error::corrupt("dictionary index"))?
                                    } else {
                                        r.str()?
                                    };
                                    row.fields.push((c.name.clone(), Value::Str(s.to_string())));
                                }
                            }
                        }
                    }
                }
                k => return Err(Error::corrupt(format!("column kind {k}"))),
            }
        }
        Ok((rows, bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_and_read_back() {
        let d = std::env::temp_dir().join(format!("oredb-part-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let path = d.join("1.part");
        let mut rows = Vec::new();
        for i in 0..1000i64 {
            let mut fields = vec![("status".to_string(), Value::Int(200 + (i % 3) * 100))];
            if i % 2 == 0 {
                fields.push(("user".into(), Value::Str(format!("u{}", i % 10))));
            }
            if i % 5 == 0 {
                fields.push(("took".into(), if i % 10 == 0 { Value::Float(1.5) } else { Value::Int(7) }));
            }
            if i % 7 == 0 {
                fields.push(("ok".into(), Value::Bool(i % 14 == 0)));
            }
            if i == 3 {
                fields.push(("mixed".into(), Value::Int(1)));
            }
            if i == 4 {
                fields.push(("mixed".into(), Value::Str("x".into())));
            }
            rows.push(Row { stream: (i / 400) as u32, time: 1_000_000 + i * 17, msg: format!("GET /api/{} took {}ms", i % 13, i), fields });
        }
        let mut w = PartWriter::create(&path, 0).unwrap();
        let refs: Vec<&Row> = rows.iter().collect();
        for chunk in refs.chunks(300) {
            w.write_block(chunk, 3).unwrap();
        }
        let footer = w.finish().unwrap();
        assert_eq!(footer.rows, 1000);
        assert_eq!(footer.streams, vec![0, 1, 2]);
        let p = Part::open(9, &path).unwrap();
        assert_eq!(p.footer.blocks.len(), 4);
        let mut back = Vec::new();
        for b in 0..4 {
            back.extend(p.read_block(b).unwrap().0);
        }
        for (a, b) in rows.iter().zip(&back) {
            assert_eq!(a.stream, b.stream);
            assert_eq!(a.time, b.time);
            assert_eq!(a.msg, b.msg);
            for (name, v) in &a.fields {
                let got = b.field(name).unwrap_or_else(|| panic!("row {} lost {name}", a.time));
                let want = match (name.as_str(), v) {
                    ("took", Value::Int(i)) => Value::Float(*i as f64), // ints and floats mixed -> floats
                    ("mixed", v) => Value::Str(v.to_string()),          // other mixes -> strings
                    _ => v.clone(),
                };
                assert_eq!(*got, want, "field {name}");
            }
            assert_eq!(a.fields.len(), b.fields.len());
        }
        let blk = &p.footer.blocks[0];
        assert!(blk.bloom.contains(token_hash("api")));
        assert!(blk.bloom.contains(field_hash("user", "u2")));
        let st = blk.cols.iter().find(|c| c.name == "status").unwrap();
        assert_eq!((st.min, st.max), (200.0, 400.0));
        fs::remove_dir_all(&d).unwrap();
    }
}
