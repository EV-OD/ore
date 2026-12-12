//! Live test against the local cluster (testenv/pg.sh up): a random
//! workload runs on the primary while a Mirror follows the standby's
//! physical WAL; afterwards every mirrored table must equal the primary.
//! Skipped (with a message) when the cluster isn't running.

use oredb::{Mirror, Row};
use postgres::{Client, NoTls, SimpleQueryMessage};
use std::collections::HashMap;
use std::time::{Duration, Instant};

// OREDB_PG=17 runs against the PostgreSQL 17 test cluster (PGVER=17 testenv/pg.sh up)
fn conn(standby: bool) -> String {
    let ver: u32 = std::env::var("OREDB_PG").ok().and_then(|v| v.parse().ok()).unwrap_or(16);
    let port = 54321 + 10 * (ver - 16) + standby as u32;
    format!("host=127.0.0.1 port={port} user=oredb password=oredb dbname=oredb")
}

/// tiny deterministic random numbers (no extra crates)
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn primary_rows(c: &mut Client, table: &str, key_is_ctid: bool) -> HashMap<String, Row> {
    let mut out = HashMap::new();
    let q = format!("SELECT ctid, * FROM {table}");
    for m in c.simple_query(&q).unwrap() {
        if let SimpleQueryMessage::Row(r) = m {
            let row: Row = (1..r.len()).map(|i| r.get(i).map(str::to_string)).collect();
            let key = if key_is_ctid { r.get(0).unwrap().to_string() } else { row[0].clone().unwrap() };
            out.insert(key, row);
        }
    }
    out
}

/// drain changes until the mirror has been quiet for a while
fn settle(m: &mut Mirror) -> usize {
    let mut n = 0;
    let mut quiet_since = Instant::now();
    while quiet_since.elapsed() < Duration::from_secs(2) {
        if m.next(Duration::from_millis(200)).unwrap().is_some() {
            n += 1;
            quiet_since = Instant::now();
        }
    }
    n
}

fn check_equal(m: &Mirror, p: &mut Client, table: &str, key_is_ctid: bool) {
    let want = primary_rows(p, table, key_is_ctid);
    let got = m.rows(table).unwrap();
    let mut wrong: Vec<String> = Vec::new();
    for (k, v) in &want {
        match got.get(k) {
            None => wrong.push(format!("missing {k}")),
            Some(g) if g != v => wrong.push(format!("differs {k}: mirror {g:?} primary {v:?}")),
            _ => {}
        }
    }
    for k in got.keys() {
        if !want.contains_key(k) {
            wrong.push(format!("extra {k}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{table}: mirror differs from the primary in {} rows (of {}):\n{}",
        wrong.len(),
        want.len(),
        wrong.iter().take(10).cloned().collect::<Vec<_>>().join("\n")
    );
    println!("{table}: {} rows, identical to the primary", want.len());
}

#[test]
fn mirror_matches_primary_under_random_workload() {
    let Ok(mut p) = Client::connect(&conn(false), NoTls) else {
        eprintln!("SKIPPED: test cluster not running (testenv/pg.sh up)");
        return;
    };
    p.batch_execute(
        "DROP TABLE IF EXISTS live_a, live_b;
         CREATE TABLE live_a (id int PRIMARY KEY, qty int, note text);
         CREATE TABLE live_b (v int, label text);                 -- no primary key: keyed by ctid
         INSERT INTO live_a SELECT g, g, 'seed' FROM generate_series(1, 200) g;
         INSERT INTO live_b SELECT g, 'b' || g FROM generate_series(1, 50) g;",
    )
    .unwrap();

    // a transaction that is already running when the mirror starts
    let mut early = Client::connect(&conn(false), NoTls).unwrap();
    early.batch_execute("BEGIN; INSERT INTO live_a VALUES (100000, 1, 'written before the mirror started');").unwrap();
    std::thread::sleep(Duration::from_millis(500));

    let mut m = Mirror::open(&conn(true), &["public.live_a", "public.live_b"]).unwrap();
    early.batch_execute("COMMIT").unwrap();

    let seed: u64 = std::env::var("OREDB_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(42);
    println!("seed {seed}");
    let mut rng = Rng(seed);
    let mut next_id = 1000;
    for round in 0..300 {
        let mut sql = String::from("BEGIN;");
        for _ in 0..1 + rng.below(6) {
            match rng.below(10) {
                0..=2 => {
                    next_id += 1;
                    let big = if rng.below(8) == 0 { "repeat('t', 4000)" } else { "'small'" };
                    sql += &format!("INSERT INTO live_a VALUES ({next_id}, {}, {big});", rng.below(100));
                }
                3..=5 => sql += &format!("UPDATE live_a SET qty = qty + 1 WHERE id % 37 = {};", rng.below(37)),
                6 => sql += &format!("DELETE FROM live_a WHERE id = {};", rng.below(next_id as u64)),
                7 => sql += &format!(
                    "SAVEPOINT s; UPDATE live_a SET note = 'saved {round}' WHERE id < {}; RELEASE s;",
                    rng.below(300)
                ),
                8 => sql += &format!("SAVEPOINT s; DELETE FROM live_a WHERE id < {}; ROLLBACK TO s;", rng.below(500)),
                _ => sql += &format!("INSERT INTO live_b VALUES ({}, 'x'); DELETE FROM live_b WHERE v = {};", rng.below(99), rng.below(99)),
            }
        }
        sql += if rng.below(10) == 0 { "ROLLBACK;" } else { "COMMIT;" };
        p.batch_execute(&sql).unwrap();

        // table rewrites mid-stream: new relation files
        if round == 100 {
            p.batch_execute("VACUUM FULL live_a;").unwrap();
        }
        if round == 200 {
            p.batch_execute("TRUNCATE live_b; INSERT INTO live_b SELECT g, 'after truncate' FROM generate_series(1, 20) g;")
                .unwrap();
        }
    }

    let changes = settle(&mut m);
    println!("{changes} changes received");
    assert!(changes > 0);
    check_equal(&m, &mut p, "public.live_a", false);
    check_equal(&m, &mut p, "public.live_b", true);
    assert!(m.rows("public.live_a").unwrap().contains_key("100000"), "the early transaction's row is missing");
}

/// `capture`: committed changes land in the event store with commit times,
/// rolled-back work leaves nothing, and a snapshot records the starting rows.
#[test]
fn capture_stores_committed_changes() {
    use oredb::store::{Filter, Options, Store, Value};
    let Ok(mut p) = Client::connect(&conn(false), NoTls) else {
        eprintln!("SKIPPED: test cluster not running (testenv/pg.sh up)");
        return;
    };
    p.batch_execute(
        "DROP TABLE IF EXISTS live_cap;
         CREATE TABLE live_cap (id int PRIMARY KEY, status text, note text);
         INSERT INTO live_cap VALUES (1, 'paid', NULL), (2, 'paid', 'gift'), (3, 'shipped', NULL);",
    )
    .unwrap();
    let dir = std::env::temp_dir().join(format!("oredb-capture-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::open(&dir, Options::default()).unwrap();
    let mut m = Mirror::open(&conn(true), &["public.live_cap"]).unwrap();

    let before: i64 = p.query_one("SELECT (extract(epoch FROM now()) * 1e9)::int8", &[]).unwrap().get(0);
    p.batch_execute(
        "BEGIN; INSERT INTO live_cap VALUES (4, 'paid', 'new'); UPDATE live_cap SET status = 'refunded', note = 'late' WHERE id = 1; COMMIT;
         BEGIN; DELETE FROM live_cap WHERE id = 3; ROLLBACK;
         DELETE FROM live_cap WHERE id = 2;
         BEGIN; SAVEPOINT s; UPDATE live_cap SET note = 'undone' WHERE id = 4; ROLLBACK TO s; COMMIT;",
    )
    .unwrap();
    let after: i64 = p.query_one("SELECT (extract(epoch FROM now()) * 1e9)::int8", &[]).unwrap().get(0);

    // stop once the delete of row 2 (the last real change) has been stored
    let opts = oredb::capture::Options { snapshot: true, batch_wait: Duration::from_millis(100), ..Default::default() };
    let deadline = Instant::now() + Duration::from_secs(30);
    let stored = std::cell::Cell::new(0u64);
    oredb::capture::run(&mut m, "oredb", &["public.live_cap"], |ev| store.insert(ev).map_err(|e| e.0), &opts, || stored.get() < 3 && Instant::now() < deadline, |pr| {
        stored.set(pr.total)
    })
    .unwrap();
    assert_eq!(stored.get(), 3, "insert, update and delete stored");
    // nothing more should arrive: the rolled-back delete and the undone savepoint
    assert!(m.next(Duration::from_secs(2)).unwrap().is_none(), "rolled-back work produced a change");

    // (op, msg, time, fields)
    type Got = (String, String, i64, Vec<(String, Value)>);
    let mut got: Vec<Got> = Vec::new();
    store
        .scan(&Filter { labels: vec![("table".into(), "public.live_cap".into())], ..Default::default() }, |labels, row| {
            let op = labels.iter().find(|(k, _)| k == "op").unwrap().1.clone();
            got.push((op, row.msg.clone(), row.time, row.fields.clone()));
            true
        })
        .unwrap();
    got.sort_by(|a, b| a.1.cmp(&b.1));
    let msgs: Vec<_> = got.iter().map(|(op, msg, ..)| format!("{op}: {msg}")).collect();
    assert_eq!(
        msgs,
        [
            "delete: DELETE public.live_cap [2] (2, paid, gift)",
            "insert: INSERT public.live_cap [4] (4, paid, new)",
            "snapshot: SNAPSHOT public.live_cap [1] (1, paid, NULL)",
            "snapshot: SNAPSHOT public.live_cap [2] (2, paid, gift)",
            "snapshot: SNAPSHOT public.live_cap [3] (3, shipped, NULL)",
            "update: UPDATE public.live_cap [1] (1, paid, NULL) -> (1, refunded, late)",
        ]
    );
    for (op, msg, time, fields) in &got {
        if op != "snapshot" {
            assert!(*time >= before - 1_000_000 && *time <= after + 1_000_000, "{msg}: commit time {time} outside [{before}, {after}]");
        }
        if op == "update" {
            assert!(fields.contains(&("changed".into(), Value::Str("status,note".into()))), "{fields:?}");
        }
    }
    // insert and update came from one transaction: same xid and commit time
    let xid = |op: &str| got.iter().find(|g| g.0 == op).map(|g| (g.2, g.3.iter().find(|f| f.0 == "xid").cloned()));
    assert_eq!(xid("insert"), xid("update"));
    store.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
