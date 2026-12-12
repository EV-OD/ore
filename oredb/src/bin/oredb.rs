//! oredb command line.
//!
//!   oredb wal-dump --conn "host=... port=... user=... password=... dbname=..." [--start X/Y] [--limit N]
//!       stream physical WAL from a server (a standby works) and print each record
//!
//!   oredb mirror --conn "..." --table public.orders [--table ...]
//!       keep tables mirrored from the standby and print every change
//!
//!   oredb capture --conn "..." --table public.orders [--table ...] (--dir D | --json) [--snapshot]
//!       like mirror, but turn every committed change into an event
//!       (labels source=pg db table op; fields key lsn xid new.<col> old.<col> changed).
//!       --dir D stores them and prints one JSON line per batch:
//!         {"stored": n, "total": n, "lsn": "X/Y", "commit_time": ns}
//!       --json prints the events as JSON lines (the input of `store ingest`) instead
//!
//!   oredb assay explain '<query>' | -
//!       parse an Assay query (or script; - reads stdin) and show its plan
//!
//!   oredb store gen   --dir D --rows N [--threads 4] [--streams 200] [--hours 24]
//!   oredb store stats --dir D
//!   oredb store scan  --dir D [--since 1h] [--label k=v] [--word w] [--field k=v] [--limit 20]
//!   oredb store compact --dir D
//!   oredb store retain --dir D --older-than 30d   drop parts whose newest event is older
//!   oredb store ingest --dir D < events.jsonl
//!       JSON lines: {"time": ns|ms|s|"RFC 3339", "labels": {..}, "msg": "..", "fields": {..}};
//!       other top-level keys become fields. Prints {"ingested": N}.
//!   scan and stats take --json (one JSON object per line, stats last)
//!       the event store: generate synthetic logs, show stats, search

use oredb::lsn::Lsn;
use oredb::repl::{ConnInfo, ReplConnection, ReplMessage};
use oredb::wal::{self, consts, WalDecoder};
use std::time::{Duration, Instant};

fn main() {
    if let Err(e) = run() {
        eprintln!("oredb: {e}");
        std::process::exit(1);
    }
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let conn = arg(&args, "--conn").unwrap_or_else(|| "host=127.0.0.1 port=54322 user=oredb password=oredb dbname=oredb".into());
    match args.first().map(String::as_str) {
        Some("wal-dump") => wal_dump(&conn, arg(&args, "--start"), arg(&args, "--limit")),
        Some("assay") => assay(&args[1..]),
        Some("store") => store_cmd(&args[1..]),
        Some("mirror") => {
            let tables: Vec<String> =
                args.windows(2).filter(|w| w[0] == "--table").map(|w| w[1].clone()).collect();
            if tables.is_empty() {
                return Err("mirror needs at least one --table schema.name".into());
            }
            mirror(&conn, &tables)
        }
        Some("capture") => {
            let tables = all_args(&args, "--table");
            if tables.is_empty() {
                return Err("capture needs at least one --table schema.name".into());
            }
            let dir = arg(&args, "--dir");
            let json = args.iter().any(|a| a == "--json");
            if dir.is_some() == json {
                return Err("capture needs either --dir <store folder> or --json".into());
            }
            capture(&conn, &tables, dir.as_deref(), args.iter().any(|a| a == "--snapshot"))
        }
        _ => Err("usage: oredb wal-dump [--conn ...] [--start X/Y] [--limit N]\n       oredb mirror [--conn ...] --table public.orders [--table ...]\n       oredb assay explain '<query>' | -\n       oredb store gen|stats|scan|compact --dir D ...".into()),
    }
}

fn assay(args: &[String]) -> Result<(), String> {
    let (Some("explain"), Some(q)) = (args.first().map(String::as_str), args.get(1)) else {
        return Err("usage: oredb assay explain '<query>'   (or - to read the query from stdin)".into());
    };
    let src = if q == "-" {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map_err(|e| e.to_string())?;
        s
    } else {
        q.clone()
    };
    let stmts = match oredb::assay::parse_script(&src) {
        Ok(s) => s,
        Err(e) => {
            // the error already says where and what; no "oredb:" prefix
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    for (i, s) in stmts.iter().enumerate() {
        if i > 0 {
            println!();
        }
        println!("{}", oredb::assay::explain(s));
    }
    Ok(())
}

fn wal_dump(conn: &str, start: Option<String>, limit: Option<String>) -> Result<(), String> {
    let info = ConnInfo::parse(conn)?;
    let mut c = ReplConnection::connect(&info)?;
    let sys = c.identify_system()?;
    let seg = c.wal_segment_size()?;
    let fmt = c.wal_format()?;
    let start: Lsn = match start {
        Some(s) => s.parse()?,
        None => sys.xlogpos,
    };
    let limit: usize = limit.map(|l| l.parse().unwrap_or(usize::MAX)).unwrap_or(usize::MAX);
    eprintln!(
        "PostgreSQL {} WAL, system {} timeline {} flushed up to {}; streaming from {}",
        fmt.major(),
        sys.system_id,
        sys.timeline,
        sys.xlogpos,
        start.page_start()
    );
    c.start_physical(start.page_start(), sys.timeline, None)?;
    let mut dec = WalDecoder::at_page_boundary(start.page_start(), seg, Some(fmt));
    let mut printed = 0;
    let mut last_status = Instant::now();
    let mut idle_since = Instant::now();
    while printed < limit {
        match c.recv(Duration::from_millis(500))? {
            Some(ReplMessage::XLogData { data, .. }) => {
                dec.feed_bytes(&data);
                idle_since = Instant::now();
                while let Some(raw) = dec.poll_decode().map_err(|e| e.to_string())? {
                    if raw.lsn < start {
                        continue;
                    }
                    let rec = wal::decode_record(raw.lsn, raw.end_lsn, raw.data, fmt)?;
                    print_record(&rec, fmt);
                    printed += 1;
                    if printed >= limit {
                        break;
                    }
                }
            }
            Some(ReplMessage::Keepalive { reply_requested, .. }) => {
                if reply_requested {
                    c.send_status(dec.lsn(), dec.lsn())?;
                }
            }
            None => {
                if limit == usize::MAX && idle_since.elapsed() > Duration::from_secs(2) {
                    break; // caught up and quiet
                }
            }
        }
        if last_status.elapsed() > Duration::from_secs(5) {
            c.send_status(dec.lsn(), dec.lsn())?;
            last_status = Instant::now();
        }
    }
    Ok(())
}

fn mirror(conn: &str, tables: &[String]) -> Result<(), String> {
    let names: Vec<&str> = tables.iter().map(String::as_str).collect();
    let mut m = oredb::Mirror::open(conn, &names)?;
    for t in &names {
        eprintln!("{t}: {} rows, columns {:?}", m.rows(t).map_or(0, |r| r.len()), m.columns(t).unwrap_or_default());
    }
    eprintln!("following WAL from {}", m.start_lsn());
    loop {
        if let Some(c) = m.next(Duration::from_secs(1))? {
            let show = |r: &Option<oredb::Row>| {
                r.as_ref().map(|r| r.iter().map(|v| v.as_deref().unwrap_or("NULL")).collect::<Vec<_>>().join(", ")).unwrap_or_default()
            };
            let key = c.key.replace('\u{1f}', ",");
            match c.op {
                oredb::Op::Insert => println!("{} tx {} INSERT {} [{}] ({})", c.lsn, c.xid, c.table, key, show(&c.new)),
                oredb::Op::Update => println!("{} tx {} UPDATE {} [{}] ({}) -> ({})", c.lsn, c.xid, c.table, key, show(&c.old), show(&c.new)),
                oredb::Op::Delete => println!("{} tx {} DELETE {} [{}] ({})", c.lsn, c.xid, c.table, key, show(&c.old)),
            }
        }
    }
}

fn capture(conn: &str, tables: &[String], dir: Option<&str>, snapshot: bool) -> Result<(), String> {
    use oredb::store::{Options, Store};
    use std::io::Write as _;
    let db = oredb::repl::ConnInfo::parse(conn)?.dbname;
    let names: Vec<&str> = tables.iter().map(String::as_str).collect();
    // open the store first: a store that is busy should fail before the table copy
    let store = match dir {
        Some(d) => Some(Store::open(d, Options::default()).map_err(|e| e.0)?),
        None => None,
    };
    let mut m = oredb::Mirror::open(conn, &names)?;
    for t in &names {
        eprintln!("{t}: {} rows, columns {:?}", m.rows(t).map_or(0, |r| r.len()), m.columns(t).unwrap_or_default());
    }
    eprintln!("capturing changes from {}{}", m.start_lsn(), dir.map(|d| format!(" into {d}")).unwrap_or_default());
    let opts = oredb::capture::Options { snapshot, ..Default::default() };
    let out = std::io::stdout();
    let r = match &store {
        Some(s) => oredb::capture::run(&mut m, &db, &names, |ev| s.insert(ev).map_err(|e| e.0), &opts, || true, |p| {
            println!(
                "{}",
                serde_json::json!({ "stored": p.batch, "total": p.total, "lsn": p.lsn.to_string(), "commit_time": p.commit_time })
            );
        }),
        None => oredb::capture::run(
            &mut m,
            &db,
            &names,
            |ev| {
                let mut o = out.lock();
                for e in ev {
                    writeln!(o, "{}", oredb::capture::event_json(e)).map_err(|e| e.to_string())?;
                }
                o.flush().map_err(|e| e.to_string())
            },
            &opts,
            || true,
            |_| {},
        ),
    };
    if let Some(s) = store {
        s.close().map_err(|e| e.0)?;
    }
    r.map(|_| ())
}

fn print_record(rec: &wal::DecodedRecord, fmt: &dyn wal::WalFormat) {
    let mut line = format!(
        "lsn {} rmgr {} len {} tx {} info {:#04x}",
        rec.lsn,
        consts::rmgr_name(rec.rmid),
        rec.tot_len,
        rec.xid,
        rec.info
    );
    for b in &rec.blocks {
        line += &format!(" | blk{} rel {} fork {} blk {}{}", b.id, b.rel, b.fork, b.blkno, if b.has_image { " FPW" } else { "" });
    }
    if rec.rmid == consts::RM_XACT_ID {
        if let Ok(Some(x)) = wal::parse_xact(rec, fmt) {
            line += &format!(" | {:?} xid {} subxacts {:?}", x.kind, x.xid, x.subxacts);
        }
    }
    println!("{line}");
}

// ------------------------------------------------------------------ store

fn all_args(args: &[String], name: &str) -> Vec<String> {
    args.windows(2).filter(|w| w[0] == name).map(|w| w[1].clone()).collect()
}

fn num(args: &[String], name: &str, default: u64) -> Result<u64, String> {
    match arg(args, name) {
        Some(v) => v.replace('_', "").parse().map_err(|_| format!("{name} needs a number, got `{v}`")),
        None => Ok(default),
    }
}

fn pairs(args: &[String], name: &str) -> Result<Vec<(String, String)>, String> {
    all_args(args, name)
        .into_iter()
        .map(|kv| kv.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())).ok_or(format!("{name} takes key=value, got `{kv}`")))
        .collect()
}

fn human(b: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut x = b as f64;
    let mut u = 0;
    while x >= 1024.0 && u + 1 < units.len() {
        x /= 1024.0;
        u += 1;
    }
    format!("{x:.1} {}", units[u])
}

fn print_stats(s: &oredb::store::Store) {
    let st = s.stats();
    println!("parts:       {} (by level: {:?})", st.parts, st.parts_by_level);
    println!("rows:        {} in parts, {} in memtable", st.rows_in_parts, st.memtable_rows);
    println!("streams:     {}", st.streams);
    println!("blocks:      {}", st.blocks);
    println!("on disk:     {} in parts ({} of it bloom filters)", human(st.part_bytes), human(st.bloom_bytes));
}

fn store_cmd(args: &[String]) -> Result<(), String> {
    use oredb::store::{gen::Gen, now_ns, Filter, Options, Store};
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    let sub = args.first().map(String::as_str).unwrap_or("");
    let dir = arg(args, "--dir").ok_or("store commands need --dir <folder>")?;
    match sub {
        "gen" => {
            let rows = num(args, "--rows", 1_000_000)?;
            let threads = num(args, "--threads", 4)?.max(1);
            let streams = num(args, "--streams", 200)?;
            let batch = num(args, "--batch", 10_000)?.max(1);
            let hours = num(args, "--hours", 24)?;
            let s = Arc::new(Store::open(&dir, Options::default()).map_err(|e| e.0)?);
            let end = now_ns();
            let done = Arc::new(AtomicU64::new(0));
            let raw = Arc::new(AtomicU64::new(0));
            let per = rows.div_ceil(threads);
            let t0 = Instant::now();
            let workers: Vec<_> = (0..threads)
                .map(|t| {
                    let (s, done, raw) = (s.clone(), done.clone(), raw.clone());
                    std::thread::spawn(move || -> Result<(), String> {
                        let mut g = Gen::new(0x5eed + t, streams, rows, end, hours as i64 * 3_600_000_000_000);
                        g.seq = t * per;
                        let stop = ((t + 1) * per).min(rows);
                        while g.seq < stop {
                            let n = batch.min(stop - g.seq);
                            let mut line_bytes = 0;
                            let evs: Vec<_> = (0..n)
                                .map(|_| {
                                    let e = g.event();
                                    line_bytes += g.last_line_len;
                                    e
                                })
                                .collect();
                            raw.fetch_add(line_bytes, Ordering::Relaxed);
                            s.insert(&evs).map_err(|e| e.0)?;
                            done.fetch_add(n, Ordering::Relaxed);
                        }
                        Ok(())
                    })
                })
                .collect();
            let mut last = 0;
            while done.load(Ordering::Relaxed) < rows && !workers.iter().all(|w| w.is_finished()) {
                std::thread::sleep(Duration::from_millis(200));
                if t0.elapsed().as_secs() >= last + 5 {
                    last = t0.elapsed().as_secs();
                    let d = done.load(Ordering::Relaxed);
                    let st = s.stats();
                    eprintln!("{:>6}s  {d:>12} rows  {:>9.0} rows/s  parts {} {:?}", last, d as f64 / t0.elapsed().as_secs_f64(), st.parts, st.parts_by_level);
                }
            }
            for w in workers {
                w.join().map_err(|_| "generator thread panicked")??;
            }
            let ingest = t0.elapsed();
            let s = Arc::try_unwrap(s).map_err(|_| "store still shared")?;
            s.close().map_err(|e| e.0)?;
            let total = t0.elapsed();
            let s = Store::open(&dir, Options { background: false, ..Default::default() }).map_err(|e| e.0)?;
            let st = s.stats();
            let raw = raw.load(Ordering::Relaxed);
            println!("ingested:    {rows} rows in {:.1}s ({:.0} rows/s acknowledged, {:.1}s with the final flush)", ingest.as_secs_f64(), rows as f64 / ingest.as_secs_f64(), total.as_secs_f64());
            println!("raw logs:    {} (the same events as logfmt text lines)", human(raw));
            print_stats(&s);
            println!("compression: {:.1}x (raw log text / part files)", raw as f64 / st.part_bytes.max(1) as f64);
            Ok(())
        }
        "stats" => {
            let s = Store::open(&dir, Options { background: false, ..Default::default() }).map_err(|e| e.0)?;
            if args.iter().any(|a| a == "--json") {
                let st = s.stats();
                let (from, to) = s.time_range();
                println!(
                    "{}",
                    serde_json::json!({"parts": st.parts, "parts_by_level": st.parts_by_level, "rows_in_parts": st.rows_in_parts,
                        "memtable_rows": st.memtable_rows, "streams": st.streams, "blocks": st.blocks, "part_bytes": st.part_bytes,
                        "bloom_bytes": st.bloom_bytes, "min_time": from, "max_time": to})
                );
            } else {
                print_stats(&s);
            }
            Ok(())
        }
        "ingest" => {
            use std::io::BufRead as _;
            let s = Store::open(&dir, Options { background: false, ..Default::default() }).map_err(|e| e.0)?;
            let mut batch = Vec::new();
            let mut total = 0u64;
            let now = now_ns();
            for (i, line) in std::io::stdin().lock().lines().enumerate() {
                let line = line.map_err(|e| e.to_string())?;
                if line.trim().is_empty() {
                    continue;
                }
                batch.push(json_event(&line, now).map_err(|e| format!("line {}: {e}", i + 1))?);
                if batch.len() >= 10_000 {
                    s.insert(&batch).map_err(|e| e.0)?;
                    total += batch.len() as u64;
                    batch.clear();
                }
            }
            s.insert(&batch).map_err(|e| e.0)?;
            total += batch.len() as u64;
            s.close().map_err(|e| e.0)?;
            println!("{}", serde_json::json!({ "ingested": total }));
            Ok(())
        }
        "retain" => {
            let older = arg(args, "--older-than").ok_or("retain needs --older-than, e.g. 30d")?;
            let d = oredb::assay::Duration::parse(&older).ok_or(format!("--older-than needs a duration like 30d, got `{older}`"))?;
            let s = Store::open(&dir, Options { background: false, ..Default::default() }).map_err(|e| e.0)?;
            let n = s.retain_before(now_ns() - d.nanos as i64).map_err(|e| e.0)?;
            println!("{}", serde_json::json!({ "parts_dropped": n }));
            Ok(())
        }
        "compact" => {
            let s = Store::open(&dir, Options { background: false, ..Default::default() }).map_err(|e| e.0)?;
            let t0 = Instant::now();
            let n = s.compact().map_err(|e| e.0)?;
            println!("{n} merges in {:.1}s", t0.elapsed().as_secs_f64());
            print_stats(&s);
            Ok(())
        }
        "scan" => {
            let s = Store::open(&dir, Options { background: false, ..Default::default() }).map_err(|e| e.0)?;
            let mut f = Filter { labels: pairs(args, "--label")?, fields: pairs(args, "--field")?, words: all_args(args, "--word"), ..Default::default() };
            if let Some(since) = arg(args, "--since") {
                let d = oredb::assay::Duration::parse(&since).ok_or(format!("--since needs a duration like 1h, got `{since}`"))?;
                f.from = Some(now_ns() - d.nanos as i64);
            }
            if let Some(v) = arg(args, "--from") {
                f.from = Some(v.parse().map_err(|_| "--from takes nanoseconds since the epoch")?);
            }
            if let Some(v) = arg(args, "--to") {
                f.to = Some(v.parse().map_err(|_| "--to takes nanoseconds since the epoch")?);
            }
            let limit = num(args, "--limit", 20)?;
            let json = args.iter().any(|a| a == "--json");
            let mut shown = 0;
            let out = std::io::stdout();
            let mut out = out.lock();
            let t0 = Instant::now();
            let st = s
                .scan(&f, |labels, r| {
                    if shown < limit && json {
                        let _ = writeln!(out, "{}", row_json(labels, r));
                    } else if shown < limit {
                        let l: Vec<String> = labels.iter().map(|(k, v)| format!("{k}={v}")).collect();
                        let fl: Vec<String> = r.fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
                        let _ = writeln!(out, "{} {{{}}} {}  {}", r.time, l.join(","), r.msg, fl.join(" "));
                    }
                    shown += 1;
                    true
                })
                .map_err(|e| e.0)?;
            let el = t0.elapsed();
            if json {
                let _ = writeln!(
                    out,
                    "{}",
                    serde_json::json!({"stats": {"matched": st.rows_matched, "seconds": el.as_secs_f64(), "parts": st.parts,
                        "parts_skipped": st.parts_skipped, "blocks": st.blocks, "blocks_skipped_time": st.blocks_skipped_time,
                        "blocks_skipped_stream": st.blocks_skipped_stream, "blocks_skipped_bloom": st.blocks_skipped_bloom,
                        "rows_read": st.rows_read, "bytes_read": st.bytes_read}})
                );
                return Ok(());
            }
            // a closed pipe (`| head`) is not an error
            let _ = writeln!(
                out,
                "\n{} matching rows in {:.3}s\nparts: {} ({} skipped); blocks: {}, skipped by time {}, by stream {}, by bloom filter {}; read {} rows, {} compressed",
                st.rows_matched,
                el.as_secs_f64(),
                st.parts,
                st.parts_skipped,
                st.blocks,
                st.blocks_skipped_time,
                st.blocks_skipped_stream,
                st.blocks_skipped_bloom,
                st.rows_read,
                human(st.bytes_read)
            );
            Ok(())
        }
        // used by tests/store_crash.rs: insert forever, print each acknowledged batch
        "stress" => {
            let start = num(args, "--start", 0)?;
            let batch = num(args, "--batch", 200)?;
            let opts = Options {
                block_rows: 2_000,
                flush_bytes: 256 << 10,
                flush_interval: Duration::from_millis(30),
                merge_fanin: 4,
                ..Default::default()
            };
            let s = Store::open(&dir, opts).map_err(|e| e.0)?;
            let mut g = Gen::new(start ^ 0xabcdef, 50, 1 << 40, now_ns(), 1 << 50);
            g.seq = start;
            let mut out = std::io::stdout();
            loop {
                let evs: Vec<_> = (0..batch).map(|_| g.event()).collect();
                s.insert(&evs).map_err(|e| e.0)?;
                writeln!(out, "acked {}", g.seq).map_err(|e| e.to_string())?;
                out.flush().map_err(|e| e.to_string())?;
            }
        }
        _ => Err("usage: oredb store gen|stats|scan|compact --dir D ...".into()),
    }
}

fn value_json(v: &oredb::store::Value) -> serde_json::Value {
    use oredb::store::Value as V;
    match v {
        V::Str(s) => s.clone().into(),
        V::Int(i) => (*i).into(),
        V::Float(f) => serde_json::Number::from_f64(*f).map(Into::into).unwrap_or(serde_json::Value::Null),
        V::Bool(b) => (*b).into(),
    }
}

fn row_json(labels: &oredb::store::Labels, r: &oredb::store::Row) -> serde_json::Value {
    let l: serde_json::Map<_, _> = labels.iter().map(|(k, v)| (k.clone(), v.clone().into())).collect();
    let f: serde_json::Map<_, _> = r.fields.iter().map(|(k, v)| (k.clone(), value_json(v))).collect();
    serde_json::json!({"time": r.time, "labels": l, "msg": r.msg, "fields": f})
}

/// one ingest line; see `store ingest` in the header comment
fn json_event(line: &str, now: i64) -> Result<oredb::store::Event, String> {
    use oredb::store::Value as V;
    use serde_json::Value as J;
    let J::Object(mut o) = serde_json::from_str::<J>(line).map_err(|e| e.to_string())? else {
        return Err("each line must be a JSON object".into());
    };
    let time = match o.remove("time").or_else(|| o.remove("timestamp")).or_else(|| o.remove("ts")) {
        None | Some(J::Null) => now,
        // nanoseconds as an exact integer (a float would round them)
        Some(J::Number(n)) if n.as_i64().is_some_and(|i| i >= 100_000_000_000_000_000) => n.as_i64().unwrap(),
        Some(J::Number(n)) => {
            let x = n.as_f64().ok_or("bad time")?;
            // guess the unit from the size: s, ms, µs or ns since the epoch
            (if x < 1e11 { x * 1e9 } else if x < 1e14 { x * 1e6 } else if x < 1e17 { x * 1e3 } else { x }) as i64
        }
        Some(J::String(s)) => parse_rfc3339(&s).ok_or(format!("time `{s}` is not RFC 3339 (2026-12-11T10:00:00Z)"))?,
        Some(_) => return Err("time must be a number or a string".into()),
    };
    let mut stream = Vec::new();
    if let Some(l) = o.remove("labels").or_else(|| o.remove("stream")) {
        let J::Object(l) = l else { return Err("labels must be an object".into()) };
        for (k, v) in l {
            stream.push((k, match v { J::String(s) => s, v => v.to_string() }));
        }
    }
    let msg = match o.remove("msg").or_else(|| o.remove("message")) {
        Some(J::String(s)) => s,
        Some(v) => v.to_string(),
        None => String::new(),
    };
    let mut fields = Vec::new();
    let mut put = |k: String, v: J| {
        let v = match v {
            J::String(s) => V::Str(s),
            J::Bool(b) => V::Bool(b),
            J::Number(n) => n.as_i64().map(V::Int).unwrap_or_else(|| V::Float(n.as_f64().unwrap_or(0.0))),
            J::Null => return,
            v => V::Str(v.to_string()),
        };
        fields.push((k, v));
    };
    if let Some(f) = o.remove("fields") {
        let J::Object(f) = f else { return Err("fields must be an object".into()) };
        for (k, v) in f {
            put(k, v);
        }
    }
    for (k, v) in o {
        put(k, v);
    }
    Ok(oredb::store::Event { time, stream, msg, fields })
}

/// 2026-12-11T10:00:00Z, with optional fraction and ±hh:mm offset
fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !(b[10] == b'T' || b[10] == b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let n = |a: usize, z: usize| s.get(a..z)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?);
    let mut i = 19;
    let mut frac = 0i64;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let st = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        let digits = &s[st..i];
        let mut f: String = digits.chars().take(9).collect();
        while f.len() < 9 {
            f.push('0');
        }
        frac = f.parse().ok()?;
    }
    let off = match &s[i..] {
        "Z" | "z" => 0,
        o if o.len() == 6 && (o.starts_with('+') || o.starts_with('-')) => {
            let v = o[1..3].parse::<i64>().ok()? * 3600 + o[4..6].parse::<i64>().ok()? * 60;
            if o.starts_with('-') { -v } else { v }
        }
        _ => return None,
    };
    // days from civil (Howard Hinnant)
    let (y2, m2) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * m2 + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 86_400 + h * 3600 + mi * 60 + se - off) * 1_000_000_000) + frac)
}

#[cfg(test)]
mod cli_tests {
    #[test]
    fn rfc3339() {
        assert_eq!(super::parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(super::parse_rfc3339("2026-12-11T10:00:00.5+05:45"), Some(1_796_962_500_500_000_000));
        assert_eq!(super::parse_rfc3339("2026-12-11"), None);
    }

    #[test]
    fn json_events() {
        let e = super::json_event(r#"{"time": 1700000000000, "labels": {"app": "api"}, "msg": "hi", "status": 500, "ok": false}"#, 0).unwrap();
        assert_eq!(e.time, 1_700_000_000_000_000_000);
        assert_eq!(e.stream, vec![("app".to_string(), "api".to_string())]);
        assert_eq!(e.fields.len(), 2);
        assert!(super::json_event("[1]", 0).is_err());
        // nanoseconds stay exact (an f64 would round the last digits)
        let e = super::json_event(r#"{"time": 1797050777954389123}"#, 0).unwrap();
        assert_eq!(e.time, 1_797_050_777_954_389_123);
    }
}
