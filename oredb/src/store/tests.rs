use super::*;

struct TmpDir(PathBuf);
impl TmpDir {
    fn new(name: &str) -> TmpDir {
        let d = std::env::temp_dir().join(format!("oredb-store-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        TmpDir(d)
    }
}
impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn manual() -> Options {
    Options { block_rows: 100, background: false, merge_fanin: 4, ..Default::default() }
}

/// small deterministic generator (xorshift)
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const SERVICES: &[&str] = &["api", "pay", "auth", "web"];
const WORDS: &[&str] = &["timeout", "refused", "ok", "retry", "slow", "panic", "user", "order"];

fn event(rng: &mut Rng, seq: u64, base: i64) -> Event {
    let svc = SERVICES[rng.below(4) as usize];
    let env = if rng.below(3) == 0 { "dev" } else { "prod" };
    let w1 = WORDS[rng.below(8) as usize];
    let w2 = WORDS[rng.below(8) as usize];
    let mut fields = vec![
        ("seq".to_string(), Value::Int(seq as i64)),
        ("status".to_string(), Value::Int([200, 200, 200, 404, 500][rng.below(5) as usize])),
    ];
    if rng.below(2) == 0 {
        fields.push(("user".into(), Value::Str(format!("u{}", rng.below(20)))));
    }
    Event {
        time: base + (seq as i64) * 1_000_000 + rng.below(500_000) as i64,
        stream: vec![("service".into(), svc.into()), ("env".into(), env.into())],
        msg: format!("{w1} {w2} request {seq}"),
        fields,
    }
}

fn collect(s: &Store, f: &Filter) -> (Vec<i64>, ScanStats) {
    let mut seqs = Vec::new();
    let st = s
        .scan(f, |_, r| {
            if let Some(Value::Int(q)) = r.field("seq") {
                seqs.push(*q);
            }
            true
        })
        .unwrap();
    seqs.sort();
    (seqs, st)
}

fn brute(all: &[Event], f: &Filter) -> Vec<i64> {
    let mut v: Vec<i64> = all
        .iter()
        .filter(|e| {
            f.from.is_none_or(|t| e.time >= t)
                && f.to.is_none_or(|t| e.time < t)
                && f.labels.iter().all(|(k, v)| e.stream.iter().any(|(a, b)| a == k && b == v))
                && f.words.iter().all(|w| model::has_token(&e.msg, &w.to_lowercase()))
                && f.fields.iter().all(|(k, v)| e.fields.iter().any(|(n, x)| n == k && x.to_string() == *v))
        })
        .map(|e| match e.fields[0].1 {
            Value::Int(q) => q,
            _ => unreachable!(),
        })
        .collect();
    v.sort();
    v
}

fn random_filter(rng: &mut Rng, base: i64, n: u64) -> Filter {
    let mut f = Filter::default();
    if rng.below(2) == 0 {
        let a = base + rng.below(n) as i64 * 1_000_000;
        f.from = Some(a);
        f.to = Some(a + rng.below(n / 2 + 1) as i64 * 1_000_000);
    }
    if rng.below(2) == 0 {
        f.labels.push(("service".into(), SERVICES[rng.below(4) as usize].into()));
    }
    if rng.below(3) == 0 {
        f.labels.push(("env".into(), "dev".into()));
    }
    if rng.below(2) == 0 {
        f.words.push(WORDS[rng.below(8) as usize].to_uppercase());
    }
    if rng.below(3) == 0 {
        f.fields.push(("status".into(), "500".into()));
    }
    if rng.below(4) == 0 {
        f.fields.push(("user".into(), format!("u{}", rng.below(20))));
    }
    f
}

#[test]
fn scans_match_brute_force_across_flush_merge_and_reopen() {
    let d = TmpDir::new("scan");
    let base = 1_700_000_000_000_000_000i64;
    let mut rng = Rng(0x9E3779B97F4A7C15);
    let mut all = Vec::new();
    let s = Store::open(&d.0, manual()).unwrap();
    for batch in 0..12u64 {
        let evs: Vec<Event> = (0..250).map(|i| event(&mut rng, batch * 250 + i, base)).collect();
        s.insert(&evs).unwrap();
        all.extend(evs);
        if batch % 3 != 2 {
            s.flush().unwrap();
        }
    }
    assert!(Store::open(&d.0, manual()).is_err(), "a second open is refused");
    let check = |s: &Store, rng: &mut Rng, what: &str| {
        for _ in 0..150 {
            let f = random_filter(rng, base, all.len() as u64);
            let (got, _) = collect(s, &f);
            assert_eq!(got, brute(&all, &f), "{what}: filter {f:?}");
        }
        assert_eq!(collect(s, &Filter::default()).0.len(), all.len(), "{what}: all rows");
    };
    check(&s, &mut rng, "parts + memtable");
    assert_eq!(s.stats().parts, 8);
    let merged = s.compact().unwrap();
    assert!(merged >= 2);
    let st = s.stats();
    assert!(st.parts < 8, "{st:?}");
    check(&s, &mut rng, "after merges");
    drop(s); // no close: the memtable's rows must come back from the WAL
    let s = Store::open(&d.0, manual()).unwrap();
    assert!(s.stats().memtable_rows > 0, "replayed from WAL");
    check(&s, &mut rng, "after reopen");
    s.close().unwrap();
    let s = Store::open(&d.0, manual()).unwrap();
    assert_eq!(s.stats().memtable_rows, 0);
    check(&s, &mut rng, "after close + reopen");
}

#[test]
fn blocks_are_skipped() {
    let d = TmpDir::new("skip");
    let base = 1_700_000_000_000_000_000i64;
    let s = Store::open(&d.0, manual()).unwrap();
    let mut evs = Vec::new();
    for i in 0..5000u64 {
        evs.push(Event {
            time: base + i as i64 * 1_000_000,
            stream: vec![("service".into(), if i < 2500 { "api" } else { "pay" }.into())],
            msg: if i == 4321 { "needle haystack".into() } else { format!("haystack line {}", i % 50) },
            fields: vec![("seq".into(), Value::Int(i as i64))],
        });
    }
    s.insert(&evs).unwrap();
    s.flush().unwrap();
    let (got, st) = collect(&s, &Filter { words: vec!["needle".into()], ..Default::default() });
    assert_eq!(got, vec![4321]);
    assert_eq!(st.blocks, 50);
    assert!(st.blocks_skipped_bloom >= 45, "{st:?}");
    let (got, st) = collect(&s, &Filter { from: Some(base + 1000 * 1_000_000), to: Some(base + 1100 * 1_000_000), ..Default::default() });
    assert_eq!(got.len(), 100);
    assert!(st.blocks_skipped_time >= 47, "{st:?}");
    let (got, st) = collect(&s, &Filter { labels: vec![("service".into(), "pay".into())], ..Default::default() });
    assert_eq!(got.len(), 2500);
    assert_eq!(st.blocks_skipped_stream, 25, "{st:?}");
}

#[test]
fn retention_drops_old_parts() {
    let d = TmpDir::new("ret");
    let s = Store::open(&d.0, manual()).unwrap();
    let mk = |t: i64, i: i64| Event { time: t, stream: vec![], msg: "x".into(), fields: vec![("seq".into(), Value::Int(i))] };
    s.insert(&[mk(1_000, 1), mk(2_000, 2)]).unwrap();
    s.flush().unwrap();
    s.insert(&[mk(10_000, 3)]).unwrap();
    s.flush().unwrap();
    assert_eq!(s.retain_before(5_000).unwrap(), 1);
    assert_eq!(collect(&s, &Filter::default()).0, vec![3]);
    let files = fs::read_dir(d.0.join("parts")).unwrap().count();
    assert_eq!(files, 1, "the dropped part's file is deleted");
    drop(s);
    let s = Store::open(&d.0, manual()).unwrap();
    assert_eq!(collect(&s, &Filter::default()).0, vec![3]);
}

#[test]
fn concurrent_inserts_with_background_work() {
    let d = TmpDir::new("bg");
    let opts = Options {
        block_rows: 500,
        flush_bytes: 200_000,
        flush_interval: Duration::from_millis(50),
        merge_fanin: 4,
        ..Default::default()
    };
    let s = Arc::new(Store::open(&d.0, opts.clone()).unwrap());
    let threads: Vec<_> = (0..4u64)
        .map(|t| {
            let s = s.clone();
            std::thread::spawn(move || {
                let mut rng = Rng(t + 1);
                for b in 0..50u64 {
                    let evs: Vec<Event> = (0..100).map(|i| event(&mut rng, t * 100_000 + b * 100 + i, 0)).collect();
                    s.insert(&evs).unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    std::thread::sleep(Duration::from_millis(400));
    let st = s.stats();
    assert!(st.parts >= 1 && st.parts_by_level.len() >= 2, "flushed and merged in the background: {st:?}");
    assert!(st.wal_syncs < 200, "group commit shared fsyncs: {st:?}");
    let (got, _) = collect(&s, &Filter::default());
    assert_eq!(got.len(), 20_000);
    let mut dedup = got.clone();
    dedup.dedup();
    assert_eq!(dedup.len(), got.len(), "no duplicates");
    assert!(s.background_error().is_none());
    Arc::try_unwrap(s).ok().unwrap().close().unwrap();
    let s = Store::open(&d.0, opts).unwrap();
    assert_eq!(collect(&s, &Filter::default()).0.len(), 20_000);
}
