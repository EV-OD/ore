//! kill -9 during ingest loses nothing acknowledged.
//!
//! Each round starts `oredb store stress` (inserting batches nonstop, with
//! tiny flush and merge thresholds so crashes hit flushes and merges too),
//! kills it with SIGKILL at a random moment, reopens the store, and checks:
//! every acknowledged event is there exactly once, nothing is duplicated,
//! and only the batch in flight at the kill may be missing (it was never
//! acknowledged).

use oredb::store::{Filter, Options, Store, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const BATCH: u64 = 200;

#[test]
fn kill_9_loses_nothing_acknowledged() {
    let dir = std::env::temp_dir().join(format!("oredb-crash-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let rounds: u64 = std::env::var("OREDB_CRASH_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
    let mut seed: u64 = std::env::var("OREDB_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(0x1234_5678);
    let mut next = 0u64; // first seq the next round writes
    let mut acked_total = 0u64;
    for round in 0..rounds {
        let mut child = Command::new(env!("CARGO_BIN_EXE_oredb"))
            .args(["store", "stress", "--dir", dir.to_str().unwrap(), "--start", &next.to_string(), "--batch", &BATCH.to_string()])
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let acked = Arc::new(Mutex::new(next));
        let reader = {
            let acked = acked.clone();
            let out = child.stdout.take().unwrap();
            std::thread::spawn(move || {
                for line in BufReader::new(out).lines() {
                    let Ok(line) = line else { break };
                    if let Some(n) = line.strip_prefix("acked ") {
                        *acked.lock().unwrap() = n.parse().unwrap();
                    }
                }
            })
        };
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        std::thread::sleep(Duration::from_millis(300 + seed % 1200));
        child.kill().unwrap(); // SIGKILL
        child.wait().unwrap();
        reader.join().unwrap();
        let acked = *acked.lock().unwrap();

        let s = Store::open(&dir, Options { background: false, ..Default::default() }).unwrap();
        let mut count: HashMap<i64, u32> = HashMap::new();
        s.scan(&Filter::default(), |_, r| {
            if let Some(Value::Int(q)) = r.field("seq") {
                *count.entry(*q).or_default() += 1;
            }
            true
        })
        .unwrap();
        let dups: Vec<_> = count.iter().filter(|(_, c)| **c > 1).take(5).collect();
        assert!(dups.is_empty(), "round {round}: duplicated events {dups:?}");
        let missing: Vec<u64> = (0..acked).filter(|q| !count.contains_key(&(*q as i64))).take(5).collect();
        assert!(missing.is_empty(), "round {round}: acknowledged events lost, e.g. {missing:?} (acked up to {acked})");
        let max = count.keys().max().map(|m| *m as u64 + 1).unwrap_or(0);
        assert!(max <= acked + BATCH, "round {round}: events beyond the in-flight batch ({max} > {acked} + {BATCH})");
        // a durable but unacknowledged batch is either all there or not at all
        let extra = (acked..max).filter(|q| count.contains_key(&(*q as i64))).count() as u64;
        assert!(extra == 0 || extra == max - acked, "round {round}: partial batch");
        let st = s.stats();
        eprintln!(
            "round {round}: acked {} more ({} total), {} rows stored, parts {:?}, {} rows replayed from the WAL",
            acked - next,
            acked,
            count.len(),
            st.parts_by_level,
            st.memtable_rows
        );
        acked_total = acked;
        next = max.max(acked);
        drop(s);
    }
    assert!(acked_total > rounds * BATCH, "the stress process made progress ({acked_total} events)");
    std::fs::remove_dir_all(&dir).unwrap();
}
