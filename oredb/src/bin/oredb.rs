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
        Some("mirror") => {
            let tables: Vec<String> =
                args.windows(2).filter(|w| w[0] == "--table").map(|w| w[1].clone()).collect();
            if tables.is_empty() {
                return Err("mirror needs at least one --table schema.name".into());
            }
            mirror(&conn, &tables)
        }
        _ => Err("usage: oredb wal-dump [--conn ...] [--start X/Y] [--limit N]\n       oredb mirror [--conn ...] --table public.orders [--table ...]\n       oredb assay explain '<query>' | -".into()),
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
