use super::*;

/// Every example in doc://ore/assay-design section 3.
const EXAMPLES: &[&str] = &[
    // 3.2 sources
    "from logs",
    r#"from logs{service="api", env!="dev"}"#,
    r#"from logs{service=~"pay.*"} since 15m"#,
    "from pg.public.orders",
    "from changes(pg.public.orders) since 1h",
    "from view errors_5m",
    "from logs, audit",
    "from logs since all",
    r#"from logs between "2026-12-10 09:00" and ago(2h)"#,
    r#"from logs as of "2026-12-10 09:00" | take 5"#,
    // 3.3 search
    "from logs | search timeout",
    r#"from logs | search "connection refused""#,
    "from logs | search error -healthcheck",
    "from logs | search (timeout or refused) status:5*",
    r#"from logs | search took_ms:>1000 user:"bo""#,
    "from logs | search trace_id:4bf92f3577b34da6",
    "from logs | search msg ~ /time(d)? out/i",
    "from logs | search path:/api/v1/* -status:200 not (a or b)",
    // 3.4 parse
    "from logs | parse json",
    "from logs | parse json from payload",
    "from logs | parse logfmt",
    r#"from logs | parse pattern "<ip> - - [<_>] \"<method> <path> <_>\" <status> <bytes>""#,
    r"from logs | parse regex /user=(?P<user>\w+) took=(?P<took>\d+)ms/",
    // 3.5 row steps
    r#"from logs | where status >= 500 and service in ("api", "pay") and not isnull(user)"#,
    "from logs | extend slow = took_ms > 1000, day = bin(_time, 1d)",
    "from logs | project _time, service, status, path",
    "from logs | drop payload",
    "from logs | rename took_ms as latency",
    "from logs | dedup trace_id",
    "from logs | sort _time desc",
    "from logs | take 100",
    "from logs | head 100",
    "from logs | sample 1%",
    "from logs | sample 0.5%",
    // 3.6 aggregation
    "from logs | stats count() as n, avg(latency), p95(latency), dcount(user), top(path, 5) by service, bin(_time, 5m)",
    "from logs | timechart 1m count() by status",
    "from logs | top 10 path by count()",
    "from logs | patterns _msg",
    "from logs | patterns",
    "from logs | stats exact dcount(user), exact p99(ms)",
    // 3.7 joins
    "from logs | lookup pg.public.users on user_id",
    "from logs | lookup pg.public.users on user_id project name, plan",
    "from logs | join (from changes(pg.public.orders) since 1h) on order_id",
    "from logs | join kind=left (from pg.public.users | where active) on user_id = id",
    // 3.8 live
    r#"from logs{service="api"} | search error | tail"#,
    "create view errors_5m as\nfrom logs | search error | stats count() by service, bin(_time, 5m)",
    "create alert pay_errors\n  every 1m\n  from view errors_5m since 5m | where service = \"pay\" and count > 100\n  notify ore(\"on_pay_errors\")",
    // 3.9 writes
    r#"insert into logs{service="pos", store="12"} values (now(), "sale", total=12.50, items=3)"#,
    r#"retain logs{env="dev"} 7d"#,
    "rollup logs into logs_1h every 1h stats count(), p95(latency) by service, bin(_time, 1h)",
    "index logs field trace_id",
    r#"mirror pg "host=127.0.0.1 port=54322" tables public.orders, public.users"#,
    // 3.12
    "-- slowest endpoints in the last hour\nfrom logs{service=\"api\"} | parse logfmt | where status < 500\n| stats p95(took_ms) as p95, count() by path | sort p95 desc | take 10",
    "from logs since 6h | search error or panic | timechart 5m count() by service",
    r#"from logs{service="pay"} since 1d | search error | patterns _msg | take 20"#,
    "from changes(pg.public.sales) since 1d | where _op = \"insert\"\n| lookup pg.public.stores on new.store_id project name, region\n| stats sum(new.total) as revenue by region, name | sort revenue desc",
    "from logs{kind=\"agent\"} | parse json | where event = \"tool_call\"\n| stats count() as calls, countif(ok = false) as failed, p99(ms) by tool\n| extend fail_rate = failed / calls | sort fail_rate desc",
    "from logs | search trace_id:4bf92f3577b34da6 | sort _time | tail",
    // other languages' step names and SQL's pipe
    "from logs |> filter status = 500 |> eval x = 1 |> summarize count() by x |> limit 5",
    // expressions
    "from logs | where a + b * c - d / e % 2 > -3 and (x or y) and not z between 1 and 10",
    "from logs | where payload.items[0].sku = \"A1\" and `user-agent` =~ /curl/ and v is not null",
    "from logs | where status not in (200, 204) and took not between 5 and 10",
];

#[test]
fn every_example_parses() {
    for src in EXAMPLES {
        if let Err(e) = parse_script(src) {
            panic!("example failed to parse:\n{src}\n{e}");
        }
    }
}

#[test]
fn printing_round_trips() {
    for src in EXAMPLES {
        let a = parse_script(src).unwrap();
        for stmt in &a {
            let printed = stmt.to_string();
            let b = parse_statement(&printed).unwrap_or_else(|e| panic!("printed form doesn't parse:\n{printed}\n{e}"));
            assert_eq!(*stmt, b, "round trip changed the tree:\n{src}\n--- printed ---\n{printed}");
            assert_eq!(printed, b.to_string(), "printing is not stable for:\n{src}");
            // explain's output is canonical text plus comments: it parses too
            let ex = explain(stmt);
            let c = parse_statement(&ex).unwrap_or_else(|e| panic!("explain output doesn't parse:\n{ex}\n{e}"));
            assert_eq!(*stmt, c, "explain output parses to a different tree:\n{ex}");
        }
    }
}

#[test]
fn search_structure() {
    let q = parse_query("from logs | search (timeout or refused) status:5* -health took_ms:>=1000 user:\"bo\"").unwrap();
    let StepKind::Search(Search::And(v)) = &q.steps[0].kind else { panic!("{:?}", q.steps[0]) };
    assert_eq!(v.len(), 5);
    assert!(matches!(&v[0], Search::Or(o) if o.len() == 2));
    assert_eq!(v[1], Search::Field { field: "status".into(), op: CmpOp::Eq, value: "5".into(), quoted: false, prefix: true });
    assert!(matches!(&v[2], Search::Not(w) if **w == Search::Word { text: "health".into(), prefix: false }));
    assert_eq!(v[3], Search::Field { field: "took_ms".into(), op: CmpOp::Ge, value: "1000".into(), quoted: false, prefix: false });
    assert_eq!(v[4], Search::Field { field: "user".into(), op: CmpOp::Eq, value: "bo".into(), quoted: true, prefix: false });

    let q = parse_query("from logs | search path:/api/* foo-bar").unwrap();
    let StepKind::Search(Search::And(v)) = &q.steps[0].kind else { panic!() };
    assert_eq!(v[0], Search::Field { field: "path".into(), op: CmpOp::Eq, value: "/api/".into(), quoted: false, prefix: true });
    assert_eq!(v[1], Search::Word { text: "foo-bar".into(), prefix: false });
}

#[test]
fn precedence() {
    let q = parse_query("from t | where a or b and c = 1 + 2 * 3").unwrap();
    let StepKind::Where(e) = &q.steps[0].kind else { panic!() };
    assert_eq!(e.to_string(), "a or b and c = 1 + 2 * 3");
    let Expr::Binary { op: BinOp::Or, right, .. } = e else { panic!("{e:?}") };
    let Expr::Binary { op: BinOp::And, right, .. } = &**right else { panic!() };
    let Expr::Binary { op: BinOp::Eq, right, .. } = &**right else { panic!() };
    let Expr::Binary { op: BinOp::Add, right, .. } = &**right else { panic!() };
    assert!(matches!(&**right, Expr::Binary { op: BinOp::Mul, .. }));

    let q = parse_query("from t | where (a or b) and -(x - y) > 0").unwrap();
    let StepKind::Where(e) = &q.steps[0].kind else { panic!() };
    assert_eq!(e.to_string(), "(a or b) and -(x - y) > 0");
}

#[test]
fn durations_and_names() {
    assert_eq!(Duration::parse("1h30m").unwrap().nanos, 5400 * 1_000_000_000);
    assert_eq!(Duration::parse("250ms").unwrap().nanos, 250_000_000);
    assert!(Duration::parse("5x").is_none());
    let q = parse_query("from logs | stats count(), avg(took_ms), p95(a.b), sum(x) as total").unwrap();
    let StepKind::Stats(s) = &q.steps[0].kind else { panic!() };
    let names: Vec<String> = s.aggs.iter().map(|a| a.out_name()).collect();
    assert_eq!(names, ["count", "avg_took_ms", "p95_a_b", "total"]);
}

#[test]
fn scripts() {
    let v = parse_script("from a | take 1\nfrom b | take 2; index logs field x\n\nretain logs 30d").unwrap();
    assert_eq!(v.len(), 4);
}

/// (query, line, column, part of the message, part of the hint)
const ERRORS: &[(&str, usize, usize, &str, &str)] = &[
    ("", 1, 1, "empty query", "starts with `from`"),
    ("form logs", 1, 1, "expected a statement", "did you mean `from`"),
    ("from logs | fliter x > 1", 1, 13, "unknown step `fliter`", "did you mean `filter` (same as `where`)?"),
    ("from logs | where x > 1 take 5", 1, 25, "missing `|` before `take`", "separated by `|`"),
    ("from logs since 5", 1, 17, "a duration needs a unit", "5m"),
    ("from logs since 5x", 1, 17, "`5x` is not a duration", "units"),
    ("from logs{service=api}", 1, 19, "label values are strings", "service=\"api\""),
    ("from logs{service~\"a\"}", 1, 18, "expected `=`, `!=`, `=~` or `!~` after label `service`", ""),
    ("from logs | search", 1, 19, "needs at least one term", "search timeout"),
    ("from logs | search status:", 1, 20, "missing value after `status:`", "status:500"),
    ("from logs | search (timeout or refused", 1, 20, "`(` is never closed", "add `)`"),
    ("from logs | search - foo", 1, 20, "`-` must touch", "-healthcheck"),
    ("from logs | where status >", 1, 27, "expected an expression after `>`", ""),
    ("from logs | where a < b < c", 1, 25, "comparisons can't be chained", "and"),
    ("from logs | where by = 1", 1, 19, "found the keyword `by`", "backquotes"),
    ("from logs | stats cnt()", 1, 19, "unknown aggregate `cnt`", "did you mean `count`"),
    ("from logs | stats avg()", 1, 19, "`avg` takes 1 argument, got 0", "avg(field)"),
    ("from logs | stats exact sum(x)", 1, 19, "`exact` only applies to dcount", "always exact"),
    ("from logs | stats count", 1, 24, "expected `(` after `count`", "count(…)"),
    ("from logs | parse xml", 1, 19, "unknown parse format `xml`", "parse json"),
    ("from logs | parse jsn", 1, 19, "unknown parse format `jsn`", "did you mean `json`"),
    ("from logs | parse pattern \"no fields\"", 1, 27, "captures no fields", "<name>"),
    ("from logs | parse pattern \"<ip> <ip>\"", 1, 27, "field `ip` appears twice", ""),
    ("from logs | parse regex /user=\\w+/", 1, 25, "no named groups", "(?P<user>"),
    ("from logs | sample 150%", 1, 20, "at most 100%", ""),
    ("from logs | sample 5", 1, 21, "`sample` takes a percentage", "sample 5%"),
    ("from logs | tail | take 5", 1, 20, "`tail` must be the last step", ""),
    ("from logs | take 0", 1, 18, "must be at least 1", ""),
    ("from logs | where msg = \"abc", 1, 25, "unterminated string", ""),
    ("from logs | search msg ~ /abc", 1, 26, "unterminated regex", "end it with `/`"),
    ("from logs | extend x", 1, 21, "expected `=` after `x`", "extend name = expression"),
    ("create alert a every 1m from logs | take 1", 1, 43, "needs `notify ore(\"function\")`", ""),
    ("from logs\n| where x > 1\n| stats avg(y) bye z", 3, 16, "expected `|` or the end of the query, found `bye`", "did you mean `by`"),
    ("from logs | join (from users on id", 1, 30, "expected `)` after the joined query", ""),
    ("from logs | where x & y", 1, 21, "unexpected character `&`", "use `and`"),
    ("from logs | lookup pg.users", 1, 28, "expected `on`", ""),
    ("from logs | where msg = \"a\\qb\"", 1, 27, "unknown escape `\\q`", "escapes are"),
    ("from logs | where 4bf9 = 1", 1, 19, "`4bf9` is not a number or a duration", "quote it"),
    ("from logs | stats percentile(x)", 1, 19, "`percentile` takes 2 arguments, got 1", "percentile(field, 99)"),
    ("from logs | join kind=outer (from a) on id", 1, 23, "unknown join kind `outer`", "inner, left, right or full"),
];

#[test]
fn errors_point_at_the_problem() {
    let mut failures = Vec::new();
    for (src, line, col, msg, hint) in ERRORS {
        match parse_script(src) {
            Ok(v) => failures.push(format!("{src:?}: parsed, expected an error ({v:?})")),
            Err(e) => {
                let h = e.hint.clone().unwrap_or_default();
                if e.line != *line || e.col != *col || !e.msg.contains(msg) || !h.contains(hint) {
                    failures.push(format!("{src:?}: expected {line}:{col} {msg:?} hint {hint:?}, got\n{e}"));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{} of {} error cases wrong:\n\n{}", failures.len(), ERRORS.len(), failures.join("\n\n"));
}

#[test]
fn error_display_has_caret() {
    let e = parse_script("from logs\n| fliter x").unwrap_err();
    assert_eq!(e.to_string(), "error at 2:3: unknown step `fliter`\n2 | | fliter x\n      ^^^^^^\nhint: did you mean `filter` (same as `where`)?");
}
