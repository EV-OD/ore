//! `assay explain`: the canonical query with a note on each line saying
//! what the engine will do (which filters can skip blocks, which fields a
//! step adds, which results are approximate).

use super::ast::*;

pub fn explain(stmt: &Stmt) -> String {
    match stmt {
        Stmt::Query(q) => explain_query(q),
        Stmt::CreateView { name: n, query } => format!(
            "create view {} as{}\n{}",
            name(n),
            note("kept up to date as data arrives (incremental)"),
            explain_query(query)
        ),
        Stmt::CreateAlert { name: n, every, query, notify } => format!(
            "create alert {} every {}{}\n{}\nnotify ore({}){}",
            name(n),
            every.text,
            note(&format!("runs every {}", every.text)),
            explain_query(query),
            quote(notify),
            note("calls this Ore function with the result rows, when there are any")
        ),
        Stmt::Insert { .. } => format!("{stmt}{}", note("appended to the stream's WAL; visible after the next flush")),
        Stmt::Retain { keep, .. } => format!("{stmt}{}", note(&format!("drops whole parts older than {}", keep.text))),
        Stmt::Rollup { .. } => format!("{stmt}{}", note("a view over time buckets; old raw data can then be retained shorter")),
        Stmt::Index { field, .. } => format!("{stmt}{}", note(&format!("adds an inverted index on {field} to new parts; exact {field}:value lookups skip to matching rows"))),
        Stmt::Mirror { .. } => format!("{stmt}{}", note("follows the standby's physical WAL; each table becomes pg.<schema>.<table> and changes(pg.<schema>.<table>)")),
    }
}

fn note(s: &str) -> String {
    format!("    -- {s}")
}

fn explain_query(q: &Query) -> String {
    let mut lines: Vec<(String, Option<String>)> = Vec::new();

    let mut head = Query { sources: q.sources.clone(), time: q.time.clone(), as_of: q.as_of.clone(), steps: vec![] }.to_string();
    head = head.trim_end().to_string();
    let events = q.sources.iter().any(|s| s.is_event_stream());
    let mut src_note: Vec<String> = q
        .sources
        .iter()
        .map(|s| match s {
            SourceItem::Named { name, labels } if name.starts_with("pg.") => {
                let _ = labels;
                format!("{name}: mirrored Postgres table, current rows")
            }
            SourceItem::Named { name, labels } if !labels.is_empty() => {
                format!("{name}: only streams whose labels match (stream index)")
            }
            SourceItem::Named { name, .. } => format!("{name}: all streams"),
            SourceItem::Changes(t) => format!("changes of {t}: one row per insert/update/delete"),
            SourceItem::View(v) => format!("view {v}: precomputed rows"),
        })
        .collect();
    match (&q.time, events) {
        (None, true) => src_note.push("time: last 1h (the default; `since all` for everything)".into()),
        (Some(TimeRange::Since(d)), _) => src_note.push(format!("time: last {}", d.text)),
        (Some(TimeRange::All), _) => src_note.push("time: everything (no time pruning)".into()),
        (Some(TimeRange::Between(..)), _) => src_note.push("time: the given range".into()),
        _ => {}
    }
    lines.push((head, Some(src_note.join("; "))));

    for s in &q.steps {
        lines.push((format!("| {}", s.kind), step_note(&s.kind)));
    }

    let width = lines.iter().filter(|(_, n)| n.is_some()).map(|(l, _)| l.lines().last().unwrap_or("").chars().count()).max().unwrap_or(0);
    let width = width.min(72);
    let mut out = String::new();
    for (i, (l, n)) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(l);
        if let Some(n) = n {
            let last = l.lines().last().unwrap_or("").chars().count();
            out.push_str(&" ".repeat(width.saturating_sub(last) + 2));
            out.push_str("-- ");
            out.push_str(n);
        }
    }
    out
}

fn agg_notes(aggs: &[Agg]) -> Vec<String> {
    let approx: Vec<String> = aggs
        .iter()
        .filter(|a| !a.exact)
        .filter_map(|a| {
            let f = a.func.as_str();
            if f == "dcount" {
                Some(format!("{} ≈ (HyperLogLog)", a.out_name()))
            } else if f == "median" || f == "percentile" || (f.starts_with('p') && f[1..].parse::<u32>().is_ok()) {
                Some(format!("{} ≈ (t-digest)", a.out_name()))
            } else {
                None
            }
        })
        .collect();
    approx
}

fn step_note(k: &StepKind) -> Option<String> {
    Some(match k {
        StepKind::Search(s) => {
            let (mut bloom, mut minmax, mut rows) = (vec![], vec![], vec![]);
            search_notes(s, &mut bloom, &mut minmax, &mut rows);
            let mut parts = vec![];
            if !bloom.is_empty() {
                parts.push(format!("skips blocks by bloom filter: {}", bloom.join(", ")));
            }
            if !minmax.is_empty() {
                parts.push(format!("by min/max: {}", minmax.join(", ")));
            }
            if !rows.is_empty() {
                parts.push(format!("checked per row: {}", rows.join(", ")));
            }
            parts.join("; ")
        }
        StepKind::Where(_) => "row filter (comparisons on stored fields also use block min/max)".into(),
        StepKind::Parse { format, from } => {
            let src = from.as_ref().map(|e| e.to_string()).unwrap_or_else(|| "_msg".into());
            match format {
                ParseFormat::Json => format!("adds a field per JSON key of {src}, at read time"),
                ParseFormat::Logfmt => format!("adds a field per key=value in {src}, at read time"),
                ParseFormat::Pattern { fields, .. } | ParseFormat::Regex { fields, .. } => {
                    format!("adds {} from {src}, at read time", fields.join(", "))
                }
            }
        }
        StepKind::Extend(v) => format!("adds {}", v.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ")),
        StepKind::Project(_) => "keeps only these columns (only they are read from disk)".into(),
        StepKind::Drop(_) => "removes these columns".into(),
        StepKind::Rename(_) => return None,
        StepKind::Dedup(_) => "first row per distinct value".into(),
        StepKind::Sort(_) => return None,
        StepKind::Take(n) => format!("stops after {n} rows"),
        StepKind::Sample(p) => format!("reads about {p}% of the rows, chosen at random"),
        StepKind::Stats(st) => {
            let mut outs: Vec<String> = st.by.iter().map(|(e, a)| a.clone().unwrap_or_else(|| key_name(e))).collect();
            outs.extend(st.aggs.iter().map(|a| a.out_name()));
            let mut n = format!("outputs {}", outs.join(", "));
            let ap = agg_notes(&st.aggs);
            if !ap.is_empty() {
                n.push_str(&format!("; approximate: {} (add `exact` for exact)", ap.join(", ")));
            }
            n
        }
        StepKind::Timechart { bin, aggs, by } => {
            let mut outs = vec![format!("_time (per {})", bin.text)];
            outs.extend(by.iter().map(key_name));
            outs.extend(aggs.iter().map(|a| a.out_name()));
            format!("outputs {}; empty buckets filled with 0", outs.join(", "))
        }
        StepKind::Top { n, field, by } => format!("the {n} {} with the highest {}", key_name(field), by.out_name()),
        StepKind::Patterns(e) => format!("groups {e} into templates (Drain); outputs pattern, count, sample"),
        StepKind::Lookup { table, right, .. } => match right {
            Some(r) => format!("hash join with {table} (current rows) on its {r}"),
            None => format!("hash join with {table} (current rows) on its primary key"),
        },
        StepKind::Join { kind, .. } => format!("{:?} join; the smaller side is hashed", kind).to_lowercase(),
        StepKind::Tail => "keeps running: streams new matching rows as they arrive".into(),
    })
}

fn key_name(e: &Expr) -> String {
    match e {
        Expr::Field(p) => path_name(p, "."),
        Expr::Call { name, args } if name == "bin" => args.first().map(key_name).unwrap_or_else(|| name.clone()),
        other => other.to_string(),
    }
}

fn prunable(s: &Search) -> bool {
    match s {
        Search::Word { prefix, .. } => !prefix,
        Search::Phrase(_) => true,
        Search::Field { op, prefix, .. } => *op == CmpOp::Eq && !prefix,
        Search::Or(v) | Search::And(v) => v.iter().all(prunable),
        _ => false,
    }
}

fn search_notes(s: &Search, bloom: &mut Vec<String>, minmax: &mut Vec<String>, rows: &mut Vec<String>) {
    match s {
        Search::And(v) => v.iter().for_each(|x| search_notes(x, bloom, minmax, rows)),
        Search::Or(_) if prunable(s) => bloom.push(s.to_string()),
        Search::Word { prefix: false, .. } | Search::Phrase(_) => bloom.push(s.to_string()),
        Search::Field { op: CmpOp::Eq, prefix: false, .. } => bloom.push(s.to_string()),
        Search::Field { op: CmpOp::Lt | CmpOp::Le | CmpOp::Gt | CmpOp::Ge, .. } => minmax.push(s.to_string()),
        _ => rows.push(s.to_string()),
    }
}
