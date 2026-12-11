//! oredb command line.
//!
//!   oredb wal-dump --conn "host=... port=... user=... password=... dbname=..." [--start X/Y] [--limit N]
//!       stream physical WAL from a server (a standby works) and print each record
//!
//!   oredb mirror --conn "..." --table public.orders [--table ...]
//!       keep tables mirrored from the standby and print every change
//!
//!   oredb assay explain '<query>' | -
//!       parse an Assay query (or script; - reads stdin) and show its plan
//!
//!   oredb store gen   --dir D --rows N [--threads 4] [--streams 200] [--hours 24]
//!   oredb store stats --dir D
//!   oredb store scan  --dir D [--since 1h] [--label k=v] [--word w] [--field k=v] [--limit 20]
//!   oredb store compact --dir D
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
            print_stats(&s);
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
            let limit = num(args, "--limit", 20)?;
            let mut shown = 0;
            let out = std::io::stdout();
            let mut out = out.lock();
            let t0 = Instant::now();
            let st = s
                .scan(&f, |labels, r| {
                    if shown < limit {
                        let l: Vec<String> = labels.iter().map(|(k, v)| format!("{k}={v}")).collect();
                        let fl: Vec<String> = r.fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
                        let _ = writeln!(out, "{} {{{}}} {}  {}", r.time, l.join(","), r.msg, fl.join(" "));
                    }
                    shown += 1;
                    true
                })
                .map_err(|e| e.0)?;
            let el = t0.elapsed();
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
