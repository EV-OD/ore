//! The store's write-ahead log (not PostgreSQL's WAL).
//!
//! Segment files `wal/<seq as 16 hex digits>.log`, each a series of records
//! `[len u32 LE][crc32c u32 LE][payload]`. `append` returns only after the
//! record is on disk (fsync). Concurrent appenders share fsyncs (group
//! commit): one thread writes and syncs everything buffered so far, the
//! others wait for it.

use super::enc::{Error, Result};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

pub struct Log {
    dir: PathBuf,
    st: Mutex<LogState>,
    cv: Condvar,
}

struct LogState {
    file: Arc<File>,
    seg: u64,
    buf: Vec<u8>,
    appended: u64,
    synced: u64,
    syncing: bool,
    failed: Option<String>,
    /// number of fsyncs, for tests and stats
    syncs: u64,
}

fn seg_path(dir: &Path, seg: u64) -> PathBuf {
    dir.join(format!("{seg:016x}.log"))
}

fn sync_dir(dir: &Path) -> Result<()> {
    File::open(dir)?.sync_all()?;
    Ok(())
}

/// Segment numbers present in `dir`, sorted.
pub fn segments(dir: &Path) -> Result<Vec<u64>> {
    let mut v = Vec::new();
    for e in fs::read_dir(dir)? {
        let name = e?.file_name();
        let name = name.to_string_lossy();
        if let Some(hex) = name.strip_suffix(".log") {
            if let Ok(n) = u64::from_str_radix(hex, 16) {
                v.push(n);
            }
        }
    }
    v.sort();
    Ok(v)
}

/// Read every record of segments after `after`, in order. A torn record at
/// the end of the last segment (a crash mid-write) is cut off; damage
/// anywhere else is an error. Segments up to `after` are deleted (a crash
/// after a checkpoint can leave them). Returns the highest segment seen.
pub fn replay(dir: &Path, after: u64, mut f: impl FnMut(&[u8]) -> Result<()>) -> Result<u64> {
    let segs = segments(dir)?;
    let mut max = after;
    let last = segs.last().copied();
    for seg in segs {
        let path = seg_path(dir, seg);
        if seg <= after {
            fs::remove_file(&path)?;
            continue;
        }
        max = seg;
        let data = fs::read(&path)?;
        let mut p = 0;
        let torn = loop {
            if p == data.len() {
                break None;
            }
            if data.len() - p < 8 {
                break Some(p);
            }
            let len = u32::from_le_bytes(data[p..p + 4].try_into().unwrap()) as usize;
            let crc = u32::from_le_bytes(data[p + 4..p + 8].try_into().unwrap());
            if data.len() - p - 8 < len {
                break Some(p);
            }
            let payload = &data[p + 8..p + 8 + len];
            if crc32c::crc32c(payload) != crc {
                break Some(p);
            }
            f(payload)?;
            p += 8 + len;
        };
        if let Some(at) = torn {
            if Some(seg) != last {
                return Err(Error::corrupt(format!("WAL segment {seg:016x} is damaged at byte {at}, and it is not the last segment")));
            }
            let file = OpenOptions::new().write(true).open(&path)?;
            file.set_len(at as u64)?;
            file.sync_all()?;
        }
    }
    Ok(max)
}

impl Log {
    /// Start writing a new segment `seg`.
    pub fn open(dir: &Path, seg: u64) -> Result<Log> {
        let file = OpenOptions::new().create_new(true).append(true).open(seg_path(dir, seg))?;
        sync_dir(dir)?;
        Ok(Log {
            dir: dir.to_path_buf(),
            st: Mutex::new(LogState {
                file: Arc::new(file),
                seg,
                buf: Vec::new(),
                appended: 0,
                synced: 0,
                syncing: false,
                failed: None,
                syncs: 0,
            }),
            cv: Condvar::new(),
        })
    }

    /// Append one record; returns once it is durable.
    pub fn append(&self, payload: &[u8]) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        if let Some(e) = &st.failed {
            return Err(Error(format!("WAL write failed earlier: {e}")));
        }
        st.buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        st.buf.extend_from_slice(&crc32c::crc32c(payload).to_le_bytes());
        st.buf.extend_from_slice(payload);
        st.appended += 1;
        let ticket = st.appended;
        loop {
            if st.synced >= ticket {
                return Ok(());
            }
            if let Some(e) = &st.failed {
                return Err(Error(format!("WAL write failed: {e}")));
            }
            if st.syncing {
                st = self.cv.wait(st).unwrap();
                continue;
            }
            // become the leader: write and sync everything buffered so far
            st.syncing = true;
            let buf = std::mem::take(&mut st.buf);
            let target = st.appended;
            let file = st.file.clone();
            drop(st);
            let r = (&*file).write_all(&buf).and_then(|_| file.sync_data());
            st = self.st.lock().unwrap();
            st.syncing = false;
            st.syncs += 1;
            match r {
                Ok(()) => st.synced = target,
                Err(e) => st.failed = Some(e.to_string()),
            }
            self.cv.notify_all();
        }
    }

    /// Close the current segment and start the next one. Returns the closed
    /// segment's number: everything appended before this call is in
    /// segments up to it.
    pub fn rotate(&self) -> Result<u64> {
        let mut st = self.st.lock().unwrap();
        while st.syncing {
            st = self.cv.wait(st).unwrap();
        }
        if !st.buf.is_empty() {
            let buf = std::mem::take(&mut st.buf);
            (&*st.file).write_all(&buf)?;
            st.file.sync_data()?;
            st.synced = st.appended;
            self.cv.notify_all();
        }
        let old = st.seg;
        let file = OpenOptions::new().create_new(true).append(true).open(seg_path(&self.dir, old + 1))?;
        sync_dir(&self.dir)?;
        st.file = Arc::new(file);
        st.seg = old + 1;
        Ok(old)
    }

    /// Delete segments up to `seg` (their records are in parts now).
    pub fn remove_upto(&self, seg: u64) -> Result<()> {
        for s in segments(&self.dir)? {
            if s <= seg {
                fs::remove_file(seg_path(&self.dir, s))?;
            }
        }
        Ok(())
    }

    pub fn syncs(&self) -> u64 {
        self.st.lock().unwrap().syncs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oredb-log-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn append_replay_and_torn_tail() {
        let d = tmp("torn");
        let log = Log::open(&d, 1).unwrap();
        for i in 0..10u32 {
            log.append(&i.to_le_bytes()).unwrap();
        }
        assert_eq!(log.rotate().unwrap(), 1);
        log.append(b"in segment 2").unwrap();
        drop(log);
        // a half-written record at the end of the last segment
        let mut f = OpenOptions::new().append(true).open(seg_path(&d, 2)).unwrap();
        f.write_all(&[100, 0, 0, 0, 1, 2, 3]).unwrap();
        drop(f);
        let mut got = Vec::new();
        let max = replay(&d, 0, |p| {
            got.push(p.to_vec());
            Ok(())
        })
        .unwrap();
        assert_eq!(max, 2);
        assert_eq!(got.len(), 11);
        assert_eq!(got[10], b"in segment 2");
        assert_eq!(fs::metadata(seg_path(&d, 2)).unwrap().len(), 8 + 12, "torn tail cut off");
        // replay after a checkpoint at 1 deletes segment 1
        let mut n = 0;
        replay(&d, 1, |_| {
            n += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(n, 1);
        assert!(!seg_path(&d, 1).exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn concurrent_appends_share_fsyncs() {
        let d = tmp("group");
        let log = Arc::new(Log::open(&d, 1).unwrap());
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let log = log.clone();
                std::thread::spawn(move || {
                    for i in 0..200u32 {
                        log.append(&[t as u8, (i % 256) as u8]).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let syncs = log.syncs();
        let mut n = 0;
        drop(log);
        replay(&d, 0, |_| {
            n += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(n, 1600);
        assert!(syncs < 1600, "group commit: {syncs} fsyncs for 1600 appends");
        fs::remove_dir_all(&d).unwrap();
    }
}
