//! Change capture: committed row changes from a [`Mirror`] become events in
//! the event [`Store`], so they can be searched like logs.
//!
//! One event per changed row:
//!
//! - time: the transaction's commit time
//! - labels: `source=pg`, `db`, `table` (as given, e.g. `public.orders`) and
//!   `op` (`insert`, `update`, `delete`, or `snapshot` for the starting copy)
//! - msg: the same line `oredb mirror` prints, e.g.
//!   `UPDATE public.orders [1] (1, item 1, 1, NULL) -> (1, item 1, 101, NULL)`
//! - fields: `key`, `lsn`, `xid`, `new.<column>` and `old.<column>` (text,
//!   NULLs left out) and, for updates, `changed` (the changed columns,
//!   comma-separated)
//!
//! Each run also writes one `op=start` event (no table label) saying where it
//! began. Changes made while no capture is running are not recorded: the
//! mirror starts from a fresh copy of the tables at the current WAL position.

use crate::lsn::Lsn;
use crate::mirror::{Change, Mirror, Op, Row};
use crate::store::{now_ns, Event, Value};
use std::time::{Duration, Instant};

/// Longest message kept; the full row is in the fields anyway.
const MAX_MSG: usize = 4000;

fn labels(db: &str, table: Option<&str>, op: &str) -> Vec<(String, String)> {
    let mut l = vec![("source".to_string(), "pg".to_string()), ("db".to_string(), db.to_string())];
    if let Some(t) = table {
        l.push(("table".into(), t.into()));
    }
    l.push(("op".into(), op.into()));
    l
}

fn show(r: &Option<Row>) -> String {
    r.as_ref().map(|r| r.iter().map(|v| v.as_deref().unwrap_or("NULL")).collect::<Vec<_>>().join(", ")).unwrap_or_default()
}

fn clip(mut s: String) -> String {
    if s.len() > MAX_MSG {
        let mut end = MAX_MSG;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push('…');
    }
    s
}

fn row_fields(prefix: &str, columns: &[String], row: &Row, out: &mut Vec<(String, Value)>) {
    for (c, v) in columns.iter().zip(row) {
        if let Some(v) = v {
            out.push((format!("{prefix}.{c}"), Value::Str(v.clone())));
        }
    }
}

/// The text form of a key: primary key columns joined with commas.
pub fn key_text(key: &str) -> String {
    key.replace('\u{1f}', ",")
}

/// The event for one committed change. `columns` are the table's columns, in row order.
pub fn change_event(db: &str, columns: &[String], c: &Change) -> Event {
    let key = key_text(&c.key);
    let (op, msg) = match c.op {
        Op::Insert => ("insert", format!("INSERT {} [{}] ({})", c.table, key, show(&c.new))),
        Op::Update => ("update", format!("UPDATE {} [{}] ({}) -> ({})", c.table, key, show(&c.old), show(&c.new))),
        Op::Delete => ("delete", format!("DELETE {} [{}] ({})", c.table, key, show(&c.old))),
    };
    let mut fields = vec![
        ("key".to_string(), Value::Str(key)),
        ("lsn".to_string(), Value::Str(c.lsn.to_string())),
        ("xid".to_string(), Value::Int(c.xid as i64)),
    ];
    if let (Some(old), Some(new)) = (&c.old, &c.new) {
        let changed: Vec<&str> =
            columns.iter().zip(old.iter().zip(new)).filter(|(_, (a, b))| a != b).map(|(c, _)| c.as_str()).collect();
        fields.push(("changed".into(), Value::Str(changed.join(","))));
    }
    if let Some(r) = &c.new {
        row_fields("new", columns, r, &mut fields);
    }
    if let Some(r) = &c.old {
        row_fields("old", columns, r, &mut fields);
    }
    Event {
        time: if c.commit_time > 0 { c.commit_time } else { now_ns() },
        stream: labels(db, Some(&c.table), op),
        msg: clip(msg),
        fields,
    }
}

/// The event for one row of the starting copy (`--snapshot`).
pub fn snapshot_event(db: &str, table: &str, columns: &[String], key: &str, row: &Row, lsn: Lsn, time: i64) -> Event {
    let key = key_text(key);
    let mut fields = vec![("key".to_string(), Value::Str(key.clone())), ("lsn".to_string(), Value::Str(lsn.to_string()))];
    row_fields("new", columns, row, &mut fields);
    Event {
        time,
        stream: labels(db, Some(table), "snapshot"),
        msg: clip(format!("SNAPSHOT {table} [{key}] ({})", show(&Some(row.clone())))),
        fields,
    }
}

/// The marker written when a capture run starts.
pub fn start_event(db: &str, tables: &[&str], lsn: Lsn, time: i64) -> Event {
    Event {
        time,
        stream: labels(db, None, "start"),
        msg: format!("capture started at {lsn} for {}", tables.join(", ")),
        fields: vec![("lsn".into(), Value::Str(lsn.to_string())), ("tables".into(), Value::Str(tables.join(",")))],
    }
}

/// What [`run`] reports after each batch it stores.
#[derive(Debug, Clone, Copy)]
pub struct Progress {
    /// events stored in this batch
    pub batch: usize,
    /// events stored since the start
    pub total: u64,
    /// commit LSN of the last change stored (the start LSN before any)
    pub lsn: Lsn,
    /// commit time of the last change stored, ns (0 before any)
    pub commit_time: i64,
}

pub struct Options {
    /// also store every existing row as `op=snapshot` when starting
    pub snapshot: bool,
    /// store a batch once it has this many changes...
    pub batch_size: usize,
    /// ...or once its oldest change has waited this long
    pub batch_wait: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options { snapshot: false, batch_size: 1000, batch_wait: Duration::from_millis(500) }
    }
}

/// One event as a JSON line in the form `oredb store ingest` reads.
pub fn event_json(e: &Event) -> String {
    let labels: serde_json::Map<String, serde_json::Value> = e.stream.iter().map(|(k, v)| (k.clone(), v.clone().into())).collect();
    let fields: serde_json::Map<String, serde_json::Value> = e
        .fields
        .iter()
        .map(|(k, v)| {
            let v = match v {
                Value::Str(s) => s.clone().into(),
                Value::Int(i) => (*i).into(),
                Value::Float(f) => (*f).into(),
                Value::Bool(b) => (*b).into(),
            };
            (k.clone(), v)
        })
        .collect();
    serde_json::json!({ "time": e.time, "labels": labels, "msg": e.msg, "fields": fields }).to_string()
}

/// Follow `mirror` and hand its changes to `sink` in batches until
/// `keep_going` returns false or an error happens. `sink` must make the
/// events durable before it returns (the store's insert does). `db` is the
/// database name for the `db` label.
pub fn run(
    mirror: &mut Mirror,
    db: &str,
    tables: &[&str],
    mut sink: impl FnMut(&[Event]) -> Result<(), String>,
    opts: &Options,
    mut keep_going: impl FnMut() -> bool,
    mut on_progress: impl FnMut(Progress),
) -> Result<u64, String> {
    let start = mirror.start_lsn();
    let now = now_ns();
    let mut first = vec![start_event(db, tables, start, now)];
    if opts.snapshot {
        for t in tables {
            let cols = mirror.columns(t).ok_or(format!("{t} is not mirrored"))?.to_vec();
            for (key, row) in mirror.rows(t).into_iter().flatten() {
                first.push(snapshot_event(db, t, &cols, key, row, start, now));
                if first.len() >= 10_000 {
                    sink(&first)?;
                    first.clear();
                }
            }
        }
    }
    sink(&first)?;
    let mut total = 0u64;
    let mut last = Progress { batch: 0, total: 0, lsn: start, commit_time: 0 };

    let mut batch: Vec<Event> = Vec::new();
    let mut oldest: Option<Instant> = None;
    while keep_going() {
        let wait = match oldest {
            Some(t) => opts.batch_wait.saturating_sub(t.elapsed()),
            None => Duration::from_millis(500),
        };
        if let Some(c) = mirror.next(wait)? {
            let cols = mirror.columns(&c.table).unwrap_or_default().to_vec();
            batch.push(change_event(db, &cols, &c));
            last.lsn = c.lsn;
            last.commit_time = c.commit_time;
            oldest.get_or_insert_with(Instant::now);
        }
        let due = oldest.is_some_and(|t| t.elapsed() >= opts.batch_wait);
        if !batch.is_empty() && (batch.len() >= opts.batch_size || due) {
            sink(&batch)?;
            total += batch.len() as u64;
            last.batch = batch.len();
            last.total = total;
            on_progress(last);
            batch.clear();
            oldest = None;
        }
    }
    sink(&batch)?;
    Ok(total + batch.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols() -> Vec<String> {
        vec!["id".into(), "status".into(), "note".into()]
    }

    fn change(op: Op, old: Option<Row>, new: Option<Row>) -> Change {
        Change { lsn: Lsn(0x30A0B92), xid: 750, commit_time: 1_765_500_000_123_456_000, table: "public.orders".into(), op, key: "1".into(), old, new }
    }

    fn field<'a>(e: &'a Event, name: &str) -> Option<&'a Value> {
        e.fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    #[test]
    fn update_event() {
        let old = vec![Some("1".into()), Some("paid".into()), None];
        let new = vec![Some("1".into()), Some("refunded".into()), Some("late".into())];
        let e = change_event("shop", &cols(), &change(Op::Update, Some(old), Some(new)));
        assert_eq!(e.time, 1_765_500_000_123_456_000);
        assert_eq!(e.msg, "UPDATE public.orders [1] (1, paid, NULL) -> (1, refunded, late)");
        let l: Vec<_> = e.stream.iter().map(|(k, v)| format!("{k}={v}")).collect();
        assert_eq!(l, ["source=pg", "db=shop", "table=public.orders", "op=update"]);
        assert_eq!(field(&e, "changed"), Some(&Value::Str("status,note".into())));
        assert_eq!(field(&e, "new.status"), Some(&Value::Str("refunded".into())));
        assert_eq!(field(&e, "old.status"), Some(&Value::Str("paid".into())));
        assert_eq!(field(&e, "old.note"), None, "NULLs are left out");
        assert_eq!(field(&e, "xid"), Some(&Value::Int(750)));
        assert_eq!(field(&e, "lsn"), Some(&Value::Str("0/30A0B92".into())));
        let j: serde_json::Value = serde_json::from_str(&event_json(&e)).unwrap();
        assert_eq!(j["time"].as_i64(), Some(1_765_500_000_123_456_000), "nanoseconds kept exactly");
        assert_eq!(j["labels"]["op"], "update");
        assert_eq!(j["fields"]["xid"], 750);
        assert_eq!(j["fields"]["new.status"], "refunded");
    }

    #[test]
    fn insert_delete_and_composite_key() {
        let row = vec![Some("7".into()), Some("paid".into()), Some("x".into())];
        let mut c = change(Op::Delete, Some(row.clone()), None);
        c.key = "7\u{1f}2".into();
        let e = change_event("shop", &cols(), &c);
        assert_eq!(e.msg, "DELETE public.orders [7,2] (7, paid, x)");
        assert_eq!(field(&e, "key"), Some(&Value::Str("7,2".into())));
        assert_eq!(field(&e, "changed"), None);
        assert_eq!(field(&e, "new.id"), None);
        let e = change_event("shop", &cols(), &change(Op::Insert, None, Some(row)));
        assert!(e.stream.contains(&("op".into(), "insert".into())));
        assert_eq!(field(&e, "new.note"), Some(&Value::Str("x".into())));
    }

    #[test]
    fn long_rows_are_clipped_on_a_char_boundary() {
        let big = "é".repeat(5000);
        let e = change_event("shop", &cols(), &change(Op::Insert, None, Some(vec![Some("1".into()), Some(big.clone()), None])));
        assert!(e.msg.len() <= MAX_MSG + '…'.len_utf8());
        assert_eq!(field(&e, "new.status"), Some(&Value::Str(big)), "fields keep the whole value");
    }
}
