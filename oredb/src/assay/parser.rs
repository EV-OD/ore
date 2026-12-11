//! Assay parser: tokens -> syntax tree (recursive descent, Pratt-style
//! expressions). Grammar: doc://ore/assay-design section 3.10.

use super::ast::*;
use super::error::ParseError;
use super::lexer::{lex, Tok, Token};

/// Words that can't be bare field names in expressions (write `by` with
/// backquotes: `by`).
pub const RESERVED: &[&str] = &["and", "or", "not", "in", "between", "is", "null", "true", "false", "by", "as", "asc", "desc"];

const STMT_KW: &[&str] = &["from", "create", "insert", "retain", "rollup", "index", "mirror"];

const STEPS: &[&str] = &[
    "search", "where", "parse", "extend", "project", "drop", "rename", "dedup", "sort", "take", "head", "sample",
    "stats", "timechart", "top", "patterns", "lookup", "join", "tail",
];
/// names other languages use for the same steps
const STEP_ALIASES: &[(&str, &str)] = &[
    ("filter", "where"),
    ("eval", "extend"),
    ("fields", "project"),
    ("keep", "project"),
    ("limit", "take"),
    ("summarize", "stats"),
    ("order", "sort"),
];

const AGGS: &[&str] = &[
    "count", "countif", "sum", "sumif", "avg", "min", "max", "stddev", "variance", "median", "percentile", "dcount",
    "top", "first", "last", "values", "rate", "any",
];

/// Parse a script: one or more statements, separated by `;` or by starting
/// the next statement on a new line.
pub fn parse_script(src: &str) -> Result<Vec<Stmt>, ParseError> {
    Parser::new(src)?.script()
}

/// Parse exactly one statement.
pub fn parse_statement(src: &str) -> Result<Stmt, ParseError> {
    let mut v = parse_script(src)?;
    if v.len() > 1 {
        return Err(ParseError::at(src, 0, 0, format!("expected one statement, found {}", v.len())));
    }
    Ok(v.remove(0))
}

/// Parse exactly one query (`from …`).
pub fn parse_query(src: &str) -> Result<Query, ParseError> {
    match parse_statement(src)? {
        Stmt::Query(q) => Ok(q),
        _ => Err(ParseError::at(src, 0, 0, "expected a query (`from …`), found another kind of statement")),
    }
}

struct Parser<'a> {
    src: &'a str,
    toks: Vec<Token>,
    pos: usize,
}

type R<T> = Result<T, ParseError>;

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push((prev[j] + (ca != *cb) as usize).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The closest word within 2 edits; ties go to the longest shared prefix
/// (`cnt` -> `count`, not `any`).
fn closest<'w>(word: &str, words: &[&'w str]) -> Option<&'w str> {
    let w = word.to_ascii_lowercase();
    let prefix = |c: &str| w.chars().zip(c.chars()).take_while(|(a, b)| a == b).count();
    words
        .iter()
        .map(|c| (edit_distance(&w, c), std::cmp::Reverse(prefix(c)), *c))
        .filter(|(d, _, c)| *d <= 2 && *d < c.len())
        .min()
        .map(|(_, _, c)| c)
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> R<Parser<'a>> {
        Ok(Parser { src, toks: lex(src)?, pos: 0 })
    }

    // ------------------------------------------------------------ tokens

    fn peek(&self) -> &Token {
        &self.toks[self.pos]
    }
    fn peek_n(&self, n: usize) -> &Token {
        &self.toks[(self.pos + n).min(self.toks.len() - 1)]
    }
    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn at_eof(&self) -> bool {
        self.peek().tok == Tok::Eof
    }
    fn is_sym(&self, s: &str) -> bool {
        matches!(&self.peek().tok, Tok::Sym(x) if *x == s)
    }
    fn eat_sym(&mut self, s: &str) -> bool {
        if self.is_sym(s) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn expect_sym(&mut self, s: &str, context: &str) -> R<Token> {
        if self.is_sym(s) {
            Ok(self.bump())
        } else {
            Err(self.err(format!("expected `{s}` {context}, found {}", self.found())))
        }
    }
    fn tok_is_kw(t: &Token, k: &str) -> bool {
        matches!(&t.tok, Tok::Ident(w) if w.eq_ignore_ascii_case(k))
    }
    fn is_kw(&self, k: &str) -> bool {
        Self::tok_is_kw(self.peek(), k)
    }
    fn eat_kw(&mut self, k: &str) -> bool {
        if self.is_kw(k) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn expect_kw(&mut self, k: &str, context: &str) -> R<()> {
        if self.eat_kw(k) {
            Ok(())
        } else {
            Err(self.err(format!("expected `{k}` {context}, found {}", self.found())))
        }
    }
    fn is_pipe(&self) -> bool {
        self.is_sym("|") || self.is_sym("|>")
    }

    fn describe(t: &Token) -> String {
        match &t.tok {
            Tok::Ident(s) | Tok::NumWord(s) => format!("`{s}`"),
            Tok::Name(s) => format!("`{s}` (quoted name)"),
            Tok::Int(i) => format!("number {i}"),
            Tok::Float(f) => format!("number {f}"),
            Tok::Str(s) => format!("string {}", quote(s)),
            Tok::Regex { .. } => "a regex".into(),
            Tok::Sym(s) => format!("`{s}`"),
            Tok::Eof => "the end of the query".into(),
        }
    }
    fn found(&self) -> String {
        Self::describe(self.peek())
    }
    fn err(&self, msg: impl Into<String>) -> ParseError {
        let t = self.peek();
        ParseError::at(self.src, t.start, t.end, msg)
    }
    fn err_span(&self, start: usize, end: usize, msg: impl Into<String>) -> ParseError {
        ParseError::at(self.src, start, end, msg)
    }

    /// a field / view / table name (not a reserved word unless `quoted`)
    fn ident(&mut self, what: &str) -> R<String> {
        match &self.peek().tok {
            Tok::Ident(w) if !RESERVED.contains(&w.to_ascii_lowercase().as_str()) => {
                let w = w.clone();
                self.bump();
                Ok(w)
            }
            Tok::Name(w) => {
                let w = w.clone();
                self.bump();
                Ok(w)
            }
            Tok::Ident(w) => Err(self
                .err(format!("expected {what}, found the keyword `{w}`"))
                .hint(format!("to use `{w}` as a name, write it in backquotes: `{w}`"))),
            _ => Err(self.err(format!("expected {what}, found {}", self.found()))),
        }
    }

    /// dotted name: `logs`, `pg.public.orders`
    fn qname(&mut self, what: &str) -> R<String> {
        let mut s = self.ident(what)?;
        while self.is_sym(".") && !self.peek().space_before && !self.peek_n(1).space_before {
            self.bump();
            s.push('.');
            s.push_str(&self.ident("a name after `.`")?);
        }
        Ok(s)
    }

    fn duration(&mut self, context: &str) -> R<Duration> {
        let t = self.peek().clone();
        match &t.tok {
            Tok::NumWord(w) => match Duration::parse(w) {
                Some(d) if d.nanos > 0 => {
                    self.bump();
                    Ok(d)
                }
                Some(_) => Err(self.err("a duration must be longer than 0")),
                None => Err(self.err(format!("`{w}` is not a duration")).hint("units: ns us ms s m h d w, e.g. 5m, 1h30m, 7d")),
            },
            Tok::Int(n) => Err(self
                .err(format!("a duration needs a unit {context}"))
                .hint(format!("e.g. {n}m, {n}h or {n}d"))),
            _ => Err(self.err(format!("expected a duration {context}, found {}", self.found())).hint("e.g. 5m, 1h, 7d")),
        }
    }

    fn uint(&mut self, context: &str) -> R<u64> {
        match self.peek().tok {
            Tok::Int(n) if n > 0 => {
                self.bump();
                Ok(n as u64)
            }
            Tok::Int(_) => Err(self.err(format!("{context} must be at least 1"))),
            _ => Err(self.err(format!("expected a number {context}, found {}", self.found()))),
        }
    }

    fn string(&mut self, context: &str) -> R<String> {
        match &self.peek().tok {
            Tok::Str(s) => {
                let s = s.clone();
                self.bump();
                Ok(s)
            }
            _ => Err(self.err(format!("expected a string {context}, found {}", self.found()))),
        }
    }

    // ------------------------------------------------------------ statements

    fn at_statement_start(&self) -> bool {
        let t = self.peek();
        t.line_start && STMT_KW.iter().any(|k| Self::tok_is_kw(t, k))
    }

    fn script(&mut self) -> R<Vec<Stmt>> {
        let mut out = Vec::new();
        loop {
            while self.eat_sym(";") {}
            if self.at_eof() {
                break;
            }
            out.push(self.statement()?);
            if self.is_sym(";") || self.at_eof() || self.at_statement_start() {
                continue;
            }
            return Err(self.after_statement_error());
        }
        if out.is_empty() {
            return Err(self.err("empty query").hint("a query starts with `from`, e.g. from logs since 1h | take 10"));
        }
        Ok(out)
    }

    fn after_statement_error(&self) -> ParseError {
        if let Tok::Ident(w) = &self.peek().tok {
            let lw = w.to_ascii_lowercase();
            if STEPS.contains(&lw.as_str()) || STEP_ALIASES.iter().any(|(a, _)| *a == lw) {
                return self.err(format!("missing `|` before `{w}`")).hint("steps are separated by `|`");
            }
            if STMT_KW.contains(&lw.as_str()) {
                return self.err(format!("`{w}` starts a new statement")).hint("put it on its own line, or separate statements with `;`");
            }
        }
        if self.is_sym(")") {
            return self.err("`)` without a matching `(`");
        }
        let e = self.err(format!("expected `|` or the end of the query, found {}", self.found()));
        if let Tok::Ident(w) = &self.peek().tok {
            let mut words: Vec<&str> = STEPS.to_vec();
            words.extend(["by", "as", "asc", "desc", "since", "on", "project"]);
            if let Some(c) = closest(w, &words) {
                return e.hint(format!("did you mean `{c}`?"));
            }
        }
        e
    }

    fn statement(&mut self) -> R<Stmt> {
        let t = self.peek().clone();
        let kw = match &t.tok {
            Tok::Ident(w) => w.to_ascii_lowercase(),
            _ => String::new(),
        };
        match kw.as_str() {
            "from" => Ok(Stmt::Query(self.query()?)),
            "create" => {
                self.bump();
                if self.eat_kw("view") {
                    let name = self.ident("a view name")?;
                    self.expect_kw("as", "after the view name")?;
                    Ok(Stmt::CreateView { name, query: self.query()? })
                } else if self.eat_kw("alert") {
                    let name = self.ident("an alert name")?;
                    self.expect_kw("every", "after the alert name (how often it runs, e.g. every 1m)")?;
                    let every = self.duration("after `every`")?;
                    let query = self.query()?;
                    if !self.is_kw("notify") {
                        return Err(if self.at_eof() {
                            self.err("an alert needs `notify ore(\"function\")` at the end")
                        } else {
                            self.after_statement_error()
                        });
                    }
                    self.bump();
                    self.expect_kw("ore", "after `notify`")?;
                    self.expect_sym("(", "after `ore`")?;
                    let f = self.string("(the Ore function to call)")?;
                    self.expect_sym(")", "after the function name")?;
                    Ok(Stmt::CreateAlert { name, every, query, notify: f })
                } else {
                    Err(self.err(format!("expected `view` or `alert` after `create`, found {}", self.found())))
                }
            }
            "insert" => {
                self.bump();
                self.expect_kw("into", "after `insert`")?;
                let target = self.source_item()?;
                self.expect_kw("values", "after the target")?;
                self.expect_sym("(", "after `values`")?;
                let mut values = Vec::new();
                loop {
                    let named = matches!(self.peek().tok, Tok::Ident(_) | Tok::Name(_))
                        && matches!(self.peek_n(1).tok, Tok::Sym("="));
                    if named {
                        let n = self.ident("a field name")?;
                        self.bump();
                        values.push((Some(n), self.expr()?));
                    } else {
                        values.push((None, self.expr()?));
                    }
                    if !self.eat_sym(",") {
                        break;
                    }
                }
                self.expect_sym(")", "after the values")?;
                Ok(Stmt::Insert { target, values })
            }
            "retain" => {
                self.bump();
                let target = self.source_item()?;
                let keep = self.duration("(how long to keep data, e.g. retain logs 30d)")?;
                Ok(Stmt::Retain { target, keep })
            }
            "rollup" => {
                self.bump();
                let source = self.source_item()?;
                self.expect_kw("into", "after the rollup source")?;
                let into = self.ident("the rollup's name")?;
                self.expect_kw("every", "after the rollup name")?;
                let every = self.duration("after `every`")?;
                self.expect_kw("stats", "(a rollup is `every <duration> stats …`)")?;
                Ok(Stmt::Rollup { source, into, every, stats: self.stats()? })
            }
            "index" => {
                self.bump();
                let source = self.qname("a source name")?;
                self.expect_kw("field", "after the source")?;
                Ok(Stmt::Index { source, field: self.ident("a field name")? })
            }
            "mirror" => {
                self.bump();
                self.expect_kw("pg", "after `mirror`")?;
                let conninfo = self.string("(the standby's connection string)")?;
                self.expect_kw("tables", "after the connection string")?;
                let mut tables = vec![self.qname("a table name")?];
                while self.eat_sym(",") {
                    tables.push(self.qname("a table name")?);
                }
                Ok(Stmt::Mirror { conninfo, tables })
            }
            _ => {
                let mut e = self.err(format!("expected a statement, found {}", self.found()));
                if let Some(c) = closest(&kw, STMT_KW) {
                    e = e.hint(format!("did you mean `{c}`?"));
                } else if STEPS.contains(&kw.as_str()) {
                    e = e.hint(format!("a query starts with `from <source>`, e.g. from logs | {kw} …"));
                } else {
                    e = e.hint("statements start with from, create, insert, retain, rollup, index or mirror");
                }
                Err(e)
            }
        }
    }

    fn query(&mut self) -> R<Query> {
        self.expect_kw("from", "to start a query")?;
        let mut sources = vec![self.source_item()?];
        while self.eat_sym(",") {
            sources.push(self.source_item()?);
        }
        let mut time = None;
        if self.eat_kw("since") {
            time = Some(if self.eat_kw("all") { TimeRange::All } else { TimeRange::Since(self.duration("after `since`")?) });
        } else if self.eat_kw("between") {
            let a = self.expr_bp(5)?;
            self.expect_kw("and", "between the two times")?;
            let b = self.expr_bp(5)?;
            time = Some(TimeRange::Between(a, b));
        }
        let mut as_of = None;
        if self.is_kw("as") && Self::tok_is_kw(self.peek_n(1), "of") {
            self.bump();
            self.bump();
            as_of = Some(self.expr_bp(5)?);
        }
        let mut steps: Vec<Step> = Vec::new();
        while self.is_pipe() {
            self.bump();
            if let Some(prev) = steps.last() {
                if prev.kind == StepKind::Tail {
                    return Err(self.err("`tail` must be the last step").hint("tail streams new rows as they arrive"));
                }
            }
            steps.push(self.step()?);
        }
        Ok(Query { sources, time, as_of, steps })
    }

    fn source_item(&mut self) -> R<SourceItem> {
        if self.is_kw("changes") && matches!(self.peek_n(1).tok, Tok::Sym("(")) {
            self.bump();
            self.bump();
            let t = self.qname("a mirrored table name, e.g. changes(pg.public.orders)")?;
            self.expect_sym(")", "after the table name")?;
            return Ok(SourceItem::Changes(t));
        }
        if self.is_kw("view") && matches!(self.peek_n(1).tok, Tok::Ident(_) | Tok::Name(_)) {
            self.bump();
            return Ok(SourceItem::View(self.qname("a view name")?));
        }
        if !matches!(self.peek().tok, Tok::Ident(_) | Tok::Name(_)) {
            return Err(self
                .err(format!("expected a source, found {}", self.found()))
                .hint("e.g. from logs, from logs{service=\"api\"}, from pg.public.orders, from changes(pg.public.orders)"));
        }
        let name = self.qname("a source name")?;
        let mut labels = Vec::new();
        if self.eat_sym("{") {
            if !self.is_sym("}") {
                loop {
                    // any word can be a label name: logs{kind="agent"}
                    let lname = match &self.peek().tok {
                        Tok::Ident(w) | Tok::Name(w) => w.clone(),
                        _ => return Err(self.err(format!("expected a label name, found {}", self.found()))),
                    };
                    self.bump();
                    let op = match self.peek().tok {
                        Tok::Sym("=") | Tok::Sym("==") => LabelOp::Eq,
                        Tok::Sym("!=") => LabelOp::Ne,
                        Tok::Sym("=~") => LabelOp::Match,
                        Tok::Sym("!~") => LabelOp::NotMatch,
                        _ => {
                            return Err(self.err(format!(
                                "expected `=`, `!=`, `=~` or `!~` after label `{lname}`, found {}",
                                self.found()
                            )))
                        }
                    };
                    self.bump();
                    let value = match &self.peek().tok {
                        Tok::Str(s) => s.clone(),
                        _ => {
                            return Err(self
                                .err(format!("label values are strings, found {}", self.found()))
                                .hint(format!("e.g. {lname}=\"api\"")))
                        }
                    };
                    self.bump();
                    labels.push(Label { name: lname, op, value });
                    if !self.eat_sym(",") {
                        break;
                    }
                }
            }
            self.expect_sym("}", "to close the label selector")?;
        }
        Ok(SourceItem::Named { name, labels })
    }

    // ------------------------------------------------------------ steps

    fn step(&mut self) -> R<Step> {
        let t = self.peek().clone();
        let word = match &t.tok {
            Tok::Ident(w) => w.to_ascii_lowercase(),
            _ => {
                return Err(self.err(format!("expected a step after `|`, found {}", self.found())).hint(format!(
                    "steps: {}",
                    STEPS.join(", ")
                )))
            }
        };
        let canonical = STEP_ALIASES.iter().find(|(a, _)| *a == word).map(|(_, c)| *c).unwrap_or(word.as_str());
        if !STEPS.contains(&canonical) {
            let mut all: Vec<&str> = STEPS.to_vec();
            all.extend(STEP_ALIASES.iter().map(|(a, _)| *a));
            let hint = match closest(&word, &all) {
                Some(c) => match STEP_ALIASES.iter().find(|(a, _)| *a == c) {
                    Some((_, main)) => format!("did you mean `{c}` (same as `{main}`)?"),
                    None => format!("did you mean `{c}`?"),
                },
                None => format!("steps: {}", STEPS.join(", ")),
            };
            return Err(self.err(format!("unknown step `{word}`")).hint(hint));
        }
        let canonical = canonical.to_string();
        self.bump();
        let kind = match canonical.as_str() {
            "search" => StepKind::Search(self.search()?),
            "where" => StepKind::Where(self.expr()?),
            "parse" => self.parse_step()?,
            "extend" => {
                let mut v = Vec::new();
                loop {
                    let n = self.ident("a new field name")?;
                    if !self.eat_sym("=") {
                        return Err(self.err(format!("expected `=` after `{n}`, found {}", self.found())).hint("extend name = expression, …"));
                    }
                    v.push((n, self.expr()?));
                    if !self.eat_sym(",") {
                        break;
                    }
                }
                StepKind::Extend(v)
            }
            "project" => {
                let mut v = Vec::new();
                loop {
                    if matches!(self.peek().tok, Tok::Ident(_) | Tok::Name(_)) && matches!(self.peek_n(1).tok, Tok::Sym("=")) {
                        let n = self.ident("a field name")?;
                        self.bump();
                        v.push((self.expr()?, Some(n)));
                    } else {
                        let e = self.expr()?;
                        let alias = if self.eat_kw("as") { Some(self.ident("a name after `as`")?) } else { None };
                        v.push((e, alias));
                    }
                    if !self.eat_sym(",") {
                        break;
                    }
                }
                StepKind::Project(v)
            }
            "drop" => StepKind::Drop(self.field_list()?),
            "dedup" => StepKind::Dedup(self.field_list()?),
            "rename" => {
                let mut v = Vec::new();
                loop {
                    let f = self.field()?;
                    self.expect_kw("as", "in rename (rename old as new)")?;
                    v.push((f, self.ident("the new name")?));
                    if !self.eat_sym(",") {
                        break;
                    }
                }
                StepKind::Rename(v)
            }
            "sort" => {
                self.eat_kw("by");
                let mut v = Vec::new();
                loop {
                    let e = self.expr()?;
                    let desc = if self.eat_kw("desc") {
                        true
                    } else {
                        self.eat_kw("asc");
                        false
                    };
                    v.push((e, desc));
                    if !self.eat_sym(",") {
                        break;
                    }
                }
                StepKind::Sort(v)
            }
            "take" | "head" => StepKind::Take(self.uint("after `take`")?),
            "sample" => {
                let p = match self.peek().tok {
                    Tok::Int(n) => n as f64,
                    Tok::Float(x) => x,
                    _ => return Err(self.err(format!("expected a percentage after `sample`, found {}", self.found())).hint("e.g. sample 1%")),
                };
                let t = self.bump();
                if !self.is_sym("%") {
                    return Err(self.err("`sample` takes a percentage").hint(format!("e.g. sample {p}%")));
                }
                self.bump();
                if !(p > 0.0 && p <= 100.0) {
                    return Err(self.err_span(t.start, t.end, "a sample must be more than 0% and at most 100%"));
                }
                StepKind::Sample(p)
            }
            "stats" => StepKind::Stats(self.stats()?),
            "timechart" => {
                let bin = self.duration("(the bucket size, e.g. timechart 5m count())")?;
                let aggs = self.aggs()?;
                let by = if self.eat_kw("by") { self.field_list()? } else { vec![] };
                StepKind::Timechart { bin, aggs, by }
            }
            "top" => {
                let n = self.uint("after `top` (how many, e.g. top 10 path)")?;
                let field = self.expr()?;
                let by = if self.eat_kw("by") {
                    self.agg()?
                } else {
                    Agg { func: "count".into(), args: vec![], exact: false, alias: None }
                };
                StepKind::Top { n, field, by }
            }
            "patterns" => {
                if self.at_step_end() {
                    StepKind::Patterns(Expr::Field(vec![PathSeg::Name("_msg".into())]))
                } else {
                    StepKind::Patterns(self.field()?)
                }
            }
            "lookup" => {
                let table = self.qname("a table to look up, e.g. pg.public.users")?;
                self.expect_kw("on", "after the lookup table")?;
                let left = self.field()?;
                let right = if self.eat_sym("=") || self.eat_sym("==") { Some(self.field()?) } else { None };
                let project = if self.eat_kw("project") { self.field_list()? } else { vec![] };
                StepKind::Lookup { table, left, right, project }
            }
            "join" => {
                let mut kind = JoinKind::Inner;
                if self.eat_kw("kind") {
                    self.expect_sym("=", "after `kind`")?;
                    let k = self.ident("a join kind")?;
                    kind = match k.to_ascii_lowercase().as_str() {
                        "inner" => JoinKind::Inner,
                        "left" => JoinKind::Left,
                        "right" => JoinKind::Right,
                        "full" => JoinKind::Full,
                        _ => {
                            let t = &self.toks[self.pos - 1];
                            return Err(self.err_span(t.start, t.end, format!("unknown join kind `{k}`")).hint("inner, left, right or full"));
                        }
                    };
                }
                self.expect_sym("(", "before the joined query, e.g. join (from users) on id")?;
                let query = Box::new(self.query()?);
                if !self.is_sym(")") {
                    return Err(self.err(format!("expected `)` after the joined query, found {}", self.found())));
                }
                self.bump();
                self.expect_kw("on", "after the joined query")?;
                let left = self.field()?;
                let right = if self.eat_sym("=") || self.eat_sym("==") { Some(self.field()?) } else { None };
                StepKind::Join { kind, query, left, right }
            }
            "tail" => StepKind::Tail,
            _ => unreachable!(),
        };
        let end = self.toks[self.pos.saturating_sub(1)].end;
        Ok(Step { kind, span: Span { start: t.start, end } })
    }

    fn at_step_end(&self) -> bool {
        self.is_pipe()
            || self.at_eof()
            || self.is_sym(";")
            || self.is_sym(")")
            || self.at_statement_start()
            || (self.is_kw("notify") && Self::tok_is_kw(self.peek_n(1), "ore"))
    }

    /// a field path: `status`, `new.total`, `payload.items[0].sku`
    fn field(&mut self) -> R<Expr> {
        let t = self.peek().clone();
        let e = self.postfix()?;
        match e {
            Expr::Field(_) => Ok(e),
            _ => Err(self.err_span(t.start, self.toks[self.pos - 1].end, "expected a field name")),
        }
    }

    fn field_list(&mut self) -> R<Vec<Expr>> {
        let mut v = vec![self.field()?];
        while self.eat_sym(",") {
            v.push(self.field()?);
        }
        Ok(v)
    }

    fn parse_step(&mut self) -> R<StepKind> {
        let t = self.peek().clone();
        let fmt = match &t.tok {
            Tok::Ident(w) => w.to_ascii_lowercase(),
            _ => String::new(),
        };
        let format = match fmt.as_str() {
            "json" => {
                self.bump();
                ParseFormat::Json
            }
            "logfmt" => {
                self.bump();
                ParseFormat::Logfmt
            }
            "pattern" => {
                self.bump();
                let st = self.peek().clone();
                let pattern = self.string("after `pattern`, e.g. parse pattern \"<ip> <method> <path>\"")?;
                let fields = self.pattern_fields(&pattern, &st)?;
                ParseFormat::Pattern { pattern, fields }
            }
            "regex" => {
                self.bump();
                let rt = self.peek().clone();
                let (pattern, flags) = match &rt.tok {
                    Tok::Regex { pattern, flags } => (pattern.clone(), flags.clone()),
                    _ => {
                        return Err(self
                            .err(format!("expected a regex after `regex`, found {}", self.found()))
                            .hint("e.g. parse regex /user=(?P<user>\\w+)/"))
                    }
                };
                self.bump();
                let fields = regex_fields(&pattern);
                if fields.is_empty() {
                    return Err(self
                        .err_span(rt.start, rt.end, "the regex has no named groups, so it would add no fields")
                        .hint("name what you want to keep: (?P<user>\\w+)"));
                }
                ParseFormat::Regex { pattern, flags, fields }
            }
            _ => {
                let mut e = self.err(format!("unknown parse format {}", self.found()));
                e = e.hint(match closest(&fmt, &["json", "logfmt", "pattern", "regex"]) {
                    Some(c) => format!("did you mean `{c}`?"),
                    None => "parse json | parse logfmt | parse pattern \"…\" | parse regex /…/".to_string(),
                });
                return Err(e);
            }
        };
        let from = if self.eat_kw("from") { Some(self.field()?) } else { None };
        Ok(StepKind::Parse { format, from })
    }

    fn pattern_fields(&self, pattern: &str, tok: &Token) -> R<Vec<String>> {
        let bad = |msg: String| Err(self.err_span(tok.start, tok.end, msg));
        let mut fields: Vec<String> = Vec::new();
        let mut rest = pattern;
        while let Some(open) = rest.find('<') {
            let after = &rest[open + 1..];
            let Some(close) = after.find('>') else {
                return bad(format!("pattern: `<` without `>` in \"{pattern}\""));
            };
            let name = &after[..close];
            if name != "_" {
                let ok = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                if !ok {
                    return bad(format!("pattern: `<{name}>` is not a field name (use <name> to capture, <_> to skip)"));
                }
                if fields.iter().any(|f| f == name) {
                    return bad(format!("pattern: field `{name}` appears twice"));
                }
                fields.push(name.to_string());
            }
            rest = &after[close + 1..];
        }
        if fields.is_empty() {
            return Err(self
                .err_span(tok.start, tok.end, "the pattern captures no fields")
                .hint("put <name> where a value is, e.g. \"<ip> - - [<_>] <status>\""));
        }
        Ok(fields)
    }

    fn stats(&mut self) -> R<Stats> {
        let aggs = self.aggs()?;
        let mut by = Vec::new();
        if self.eat_kw("by") {
            loop {
                let e = self.expr()?;
                let alias = if self.eat_kw("as") { Some(self.ident("a name after `as`")?) } else { None };
                by.push((e, alias));
                if !self.eat_sym(",") {
                    break;
                }
            }
        }
        Ok(Stats { aggs, by })
    }

    fn aggs(&mut self) -> R<Vec<Agg>> {
        let mut v = vec![self.agg()?];
        while self.eat_sym(",") {
            v.push(self.agg()?);
        }
        Ok(v)
    }

    fn agg(&mut self) -> R<Agg> {
        let exact_tok = self.peek().clone();
        let exact = self.eat_kw("exact");
        let t = self.peek().clone();
        let func = match &t.tok {
            Tok::Ident(w) => w.to_ascii_lowercase(),
            _ => return Err(self.err(format!("expected an aggregate, found {}", self.found())).hint("e.g. count(), avg(latency), p95(took_ms)")),
        };
        let pct = func.strip_prefix('p').and_then(|n| n.parse::<u32>().ok()).filter(|n| *n <= 100);
        if !AGGS.contains(&func.as_str()) && pct.is_none() {
            let hint = match closest(&func, AGGS) {
                Some(c) => format!("did you mean `{c}`?"),
                None => format!("aggregates: {}, p50…p99", AGGS.join(", ")),
            };
            return Err(self.err(format!("unknown aggregate `{func}`")).hint(hint));
        }
        self.bump();
        if !self.is_sym("(") {
            return Err(self.err(format!("expected `(` after `{func}`")).hint(format!("aggregates are calls: {func}(…)")));
        }
        self.bump();
        let mut args = Vec::new();
        if !self.is_sym(")") {
            loop {
                if self.is_sym("*") && matches!(self.peek_n(1).tok, Tok::Sym(")")) {
                    self.bump();
                    args.push(Expr::Star);
                } else {
                    args.push(self.expr()?);
                }
                if !self.eat_sym(",") {
                    break;
                }
            }
        }
        let close = self.expect_sym(")", &format!("to close {func}("))?;
        let (min, max) = match func.as_str() {
            "count" => (0, 1),
            "rate" => (0, 1),
            "top" => (1, 2),
            "percentile" | "sumif" => (2, 2),
            _ => (1, 1),
        };
        if args.len() < min || args.len() > max {
            let want = if min == max { format!("{min}") } else { format!("{min} to {max}") };
            return Err(self
                .err_span(t.start, close.end, format!("`{func}` takes {want} argument{}, got {}", if max == 1 { "" } else { "s" }, args.len()))
                .hint(match func.as_str() {
                    "percentile" => "percentile(field, 99)".to_string(),
                    "top" => "top(field) or top(field, 5)".to_string(),
                    "countif" => "countif(status >= 500)".to_string(),
                    "sumif" => "sumif(field, condition)".to_string(),
                    _ => format!("{func}(field)"),
                }));
        }
        if exact && !(func == "dcount" || func == "median" || func == "percentile" || pct.is_some()) {
            return Err(self
                .err_span(exact_tok.start, t.end, format!("`exact` only applies to dcount, median and percentiles, not `{func}`"))
                .hint(format!("{func} is always exact")));
        }
        let alias = if self.eat_kw("as") { Some(self.ident("a name after `as`")?) } else { None };
        Ok(Agg { func, args, exact, alias })
    }

    // ------------------------------------------------------------ search

    fn search_end(&self) -> bool {
        self.at_step_end()
    }

    fn search(&mut self) -> R<Search> {
        if self.search_end() {
            return Err(self
                .err("`search` needs at least one term")
                .hint("e.g. search timeout, search \"connection refused\", search status:5*"));
        }
        let s = self.search_or()?;
        if self.is_sym(")") {
            return Err(self.err("`)` without a matching `(`"));
        }
        Ok(s)
    }

    fn search_or(&mut self) -> R<Search> {
        let mut v = Vec::new();
        loop {
            match self.search_and()? {
                Search::Or(inner) => v.extend(inner),
                s => v.push(s),
            }
            if !self.eat_kw("or") {
                break;
            }
        }
        Ok(if v.len() == 1 { v.pop().unwrap() } else { Search::Or(v) })
    }

    fn search_and(&mut self) -> R<Search> {
        let mut v = Vec::new();
        loop {
            if self.search_end() || self.is_kw("or") {
                break;
            }
            if self.eat_kw("and") {
                if self.search_end() || self.is_kw("or") || self.is_kw("and") {
                    return Err(self.err(format!("expected a search term after `and`, found {}", self.found())));
                }
                continue;
            }
            match self.search_unary()? {
                Search::And(inner) => v.extend(inner),
                s => v.push(s),
            }
        }
        if v.is_empty() {
            return Err(self.err(format!("expected a search term, found {}", self.found())));
        }
        Ok(if v.len() == 1 { v.pop().unwrap() } else { Search::And(v) })
    }

    fn search_unary(&mut self) -> R<Search> {
        if self.is_sym("-") {
            if self.peek_n(1).space_before || self.peek_n(1).tok == Tok::Eof {
                return Err(self.err("`-` must touch the term it excludes").hint("e.g. -healthcheck"));
            }
            self.bump();
            return Ok(Search::Not(Box::new(self.search_unary()?)));
        }
        if self.eat_kw("not") {
            if self.search_end() {
                return Err(self.err(format!("expected a search term after `not`, found {}", self.found())));
            }
            return Ok(Search::Not(Box::new(self.search_unary()?)));
        }
        if self.is_sym("(") {
            let open = self.bump();
            if self.is_sym(")") {
                return Err(self.err("empty `()` in search"));
            }
            let s = self.search_or()?;
            if !self.is_sym(")") {
                return Err(self.err_span(open.start, open.end, "`(` is never closed").hint("add `)`"));
            }
            self.bump();
            return Ok(s);
        }
        if let Tok::Str(s) = &self.peek().tok {
            let s = s.clone();
            self.bump();
            if s.is_empty() {
                let t = &self.toks[self.pos - 1];
                return Err(self.err_span(t.start, t.end, "empty phrase"));
            }
            return Ok(Search::Phrase(s));
        }
        self.search_run()
    }

    /// A word: a run of touching tokens, e.g. `timeout`, `time*`,
    /// `status:5*`, `took_ms:>1000`, `path:/api/*`, `user:"bo"`, `msg ~ /x/`.
    fn search_run(&mut self) -> R<Search> {
        const STOP: &[&str] = &["|", "|>", "(", ")", ";", "~", "=~", "!~"];
        let stop = |t: &Token| t.tok == Tok::Eof || matches!(&t.tok, Tok::Sym(s) if STOP.contains(s));
        let first = self.pos;
        if stop(&self.toks[first]) {
            return Err(self.err(format!("expected a search term, found {}", self.found())));
        }
        if let Tok::Regex { .. } = self.toks[first].tok {
            return Err(self.err("a regex needs a field: msg ~ /…/"));
        }
        let mut last = first;
        loop {
            let i = last + 1;
            let t = &self.toks[i];
            if t.space_before || stop(t) {
                break;
            }
            if let Tok::Str(_) = t.tok {
                // a quoted value only right after `field:` or `field:>`
                let prev_is_value_start = matches!(&self.toks[last].tok, Tok::Sym(":" | ">" | ">=" | "<" | "<=" | "!=" | "="));
                if !prev_is_value_start {
                    break;
                }
            }
            last = i;
        }
        let (start, end) = (self.toks[first].start, self.toks[last].end);
        self.pos = last + 1;

        // field ~ /regex/
        if matches!(self.peek().tok, Tok::Sym("~" | "=~" | "!~")) {
            let negated = self.is_sym("!~");
            self.bump();
            let field = self.src[start..end].to_string();
            check_search_field(self, &field, start, end)?;
            let (pattern, flags) = match &self.peek().tok {
                Tok::Regex { pattern, flags } => (pattern.clone(), flags.clone()),
                _ => return Err(self.err(format!("expected a regex after `~`, found {}", self.found())).hint("e.g. msg ~ /time(d)? out/i")),
            };
            self.bump();
            let r = Search::Regex { field, pattern, flags };
            return Ok(if negated { Search::Not(Box::new(r)) } else { r });
        }

        let colon = (first..=last).find(|&i| matches!(self.toks[i].tok, Tok::Sym(":")));
        let Some(ci) = colon else {
            let text = &self.src[start..end];
            let (text, prefix) = match text.strip_suffix('*') {
                Some("") => return Err(self.err_span(start, end, "`*` alone matches everything").hint("drop it, or use field:* to require a field")),
                Some(t) => (t, true),
                None => (text, false),
            };
            if text.contains('*') {
                return Err(self.err_span(start, end, "`*` only works at the end of a word (prefix match)"));
            }
            return Ok(Search::Word { text: text.to_string(), prefix });
        };
        let field = self.src[start..self.toks[ci].start].to_string();
        if field.is_empty() {
            return Err(self.err_span(start, end, "missing field name before `:`").hint("e.g. status:500"));
        }
        check_search_field(self, &field, start, self.toks[ci].start)?;
        let mut vi = ci + 1;
        if vi > last {
            return Err(self.err_span(start, end, format!("missing value after `{field}:`")).hint(format!("e.g. {field}:500 or {field}:\"text\"")));
        }
        let op = match &self.toks[vi].tok {
            Tok::Sym(">") => CmpOp::Gt,
            Tok::Sym(">=") => CmpOp::Ge,
            Tok::Sym("<") => CmpOp::Lt,
            Tok::Sym("<=") => CmpOp::Le,
            Tok::Sym("!=") => CmpOp::Ne,
            Tok::Sym("=") => CmpOp::Eq,
            _ => CmpOp::Eq,
        };
        if matches!(&self.toks[vi].tok, Tok::Sym(">" | ">=" | "<" | "<=" | "!=" | "=")) {
            vi += 1;
            if vi > last {
                return Err(self.err_span(start, end, format!("missing value after `{}`", &self.src[self.toks[ci].start..end])));
            }
        }
        if let Tok::Str(s) = &self.toks[vi].tok {
            if vi != last {
                return Err(self.err_span(start, end, "a quoted value must stand alone").hint(format!("{field}:\"…\"")));
            }
            return Ok(Search::Field { field, op, value: s.clone(), quoted: true, prefix: false });
        }
        let raw = &self.src[self.toks[vi].start..end];
        let (value, prefix) = match raw.strip_suffix('*') {
            Some(v) => (v.to_string(), true),
            None => (raw.to_string(), false),
        };
        if value.contains('*') {
            return Err(self.err_span(start, end, "`*` only works at the end of a value (prefix match)"));
        }
        if prefix && op != CmpOp::Eq {
            return Err(self.err_span(start, end, "`*` only works with `field:value*`, not with comparisons"));
        }
        if !prefix && value.is_empty() {
            return Err(self.err_span(start, end, format!("missing value after `{field}:`")));
        }
        Ok(Search::Field { field, op, value, quoted: false, prefix })
    }

    // ------------------------------------------------------------ expressions

    fn expr(&mut self) -> R<Expr> {
        self.expr_bp(1)
    }

    fn binop(&self) -> Option<BinOp> {
        Some(match &self.peek().tok {
            Tok::Sym("=") | Tok::Sym("==") => BinOp::Eq,
            Tok::Sym("!=") => BinOp::Ne,
            Tok::Sym("<") => BinOp::Lt,
            Tok::Sym("<=") => BinOp::Le,
            Tok::Sym(">") => BinOp::Gt,
            Tok::Sym(">=") => BinOp::Ge,
            Tok::Sym("=~") | Tok::Sym("~") => BinOp::Match,
            Tok::Sym("!~") => BinOp::NotMatch,
            Tok::Sym("+") => BinOp::Add,
            Tok::Sym("-") => BinOp::Sub,
            Tok::Sym("*") => BinOp::Mul,
            Tok::Sym("/") => BinOp::Div,
            Tok::Sym("%") => BinOp::Rem,
            Tok::Ident(w) if w.eq_ignore_ascii_case("and") => BinOp::And,
            Tok::Ident(w) if w.eq_ignore_ascii_case("or") => BinOp::Or,
            _ => return None,
        })
    }

    fn expr_bp(&mut self, min: u8) -> R<Expr> {
        let start = self.peek().start;
        let mut left = self.unary()?;
        loop {
            if min <= 4 {
                let negated = self.is_kw("not")
                    && (Self::tok_is_kw(self.peek_n(1), "in") || Self::tok_is_kw(self.peek_n(1), "between"));
                if self.is_kw("in") || (negated && Self::tok_is_kw(self.peek_n(1), "in")) {
                    if negated {
                        self.bump();
                    }
                    self.bump();
                    self.expect_sym("(", "after `in`, e.g. in (\"api\", \"pay\")")?;
                    let mut list = Vec::new();
                    if !self.is_sym(")") {
                        loop {
                            list.push(self.expr()?);
                            if !self.eat_sym(",") {
                                break;
                            }
                        }
                    }
                    self.expect_sym(")", "to close the `in` list")?;
                    left = Expr::In { expr: Box::new(left), list, negated };
                    continue;
                }
                if self.is_kw("between") || negated {
                    if negated {
                        self.bump();
                    }
                    self.bump();
                    let low = self.expr_bp(5)?;
                    self.expect_kw("and", "in `between low and high`")?;
                    let high = self.expr_bp(5)?;
                    left = Expr::Between { expr: Box::new(left), low: Box::new(low), high: Box::new(high), negated };
                    continue;
                }
                if self.is_kw("is") {
                    self.bump();
                    let negated = self.eat_kw("not");
                    self.expect_kw("null", "after `is`")?;
                    left = Expr::IsNull { expr: Box::new(left), negated };
                    continue;
                }
            }
            let Some(op) = self.binop() else { break };
            if op.prec() < min {
                break;
            }
            if op.prec() == 4 && matches!(&left, Expr::Binary { op, .. } if op.prec() == 4) {
                return Err(self
                    .err(format!("comparisons can't be chained (`{}` after a comparison)", op.text()))
                    .hint("join them with `and`, e.g. a < b and b < c"));
            }
            self.bump();
            if self.at_step_end() || self.is_sym(",") {
                return Err(self.err(format!("expected an expression after `{}`, found {}", op.text(), self.found())));
            }
            let right = self.expr_bp(op.prec() + 1)?;
            left = Expr::Binary { op, left: Box::new(left), right: Box::new(right) };
        }
        let _ = start;
        Ok(left)
    }

    fn unary(&mut self) -> R<Expr> {
        if self.is_kw("not") {
            self.bump();
            return Ok(Expr::Not(Box::new(self.expr_bp(3)?)));
        }
        if self.is_sym("-") {
            self.bump();
            let e = self.unary()?;
            return Ok(match e {
                Expr::Int(i) => Expr::Int(-i),
                Expr::Float(x) => Expr::Float(-x),
                e => Expr::Neg(Box::new(e)),
            });
        }
        self.postfix()
    }

    fn postfix(&mut self) -> R<Expr> {
        let mut e = self.primary()?;
        loop {
            if self.is_sym(".") && !self.peek().space_before {
                let Expr::Field(ref mut path) = e else {
                    return Err(self.err("`.` can only follow a field name"));
                };
                self.bump();
                let n = self.ident("a field name after `.`")?;
                path.push(PathSeg::Name(n));
            } else if self.is_sym("[") && !self.peek().space_before {
                let Expr::Field(ref mut path) = e else {
                    return Err(self.err("`[…]` can only follow a field name"));
                };
                self.bump();
                let ix = match self.peek().tok {
                    Tok::Int(i) => i,
                    _ => return Err(self.err(format!("expected an array index, found {}", self.found()))),
                };
                self.bump();
                self.expect_sym("]", "after the index")?;
                path.push(PathSeg::Index(ix));
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn primary(&mut self) -> R<Expr> {
        let t = self.peek().clone();
        let e = match &t.tok {
            Tok::Int(i) => Expr::Int(*i),
            Tok::Float(x) => Expr::Float(*x),
            Tok::Str(s) => Expr::Str(s.clone()),
            Tok::Regex { pattern, flags } => Expr::Regex { pattern: pattern.clone(), flags: flags.clone() },
            Tok::NumWord(w) => match Duration::parse(w) {
                Some(d) => Expr::Duration(d),
                None => {
                    return Err(self
                        .err(format!("`{w}` is not a number or a duration"))
                        .hint(format!("for text, quote it: \"{w}\"; durations look like 5m, 1h, 7d")))
                }
            },
            Tok::Name(n) => Expr::Field(vec![PathSeg::Name(n.clone())]),
            Tok::Sym("(") => {
                self.bump();
                let e = self.expr()?;
                if !self.is_sym(")") {
                    return Err(self.err_span(t.start, t.end, "`(` is never closed").hint("add `)`"));
                }
                self.bump();
                return Ok(e);
            }
            Tok::Sym("*") => return Err(self.err("`*` only works as count(*)")),
            Tok::Ident(w) => {
                let lw = w.to_ascii_lowercase();
                match lw.as_str() {
                    "true" => Expr::Bool(true),
                    "false" => Expr::Bool(false),
                    "null" => Expr::Null,
                    _ if matches!(self.peek_n(1).tok, Tok::Sym("(")) && !self.peek_n(1).space_before => {
                        self.bump();
                        self.bump();
                        let mut args = Vec::new();
                        if !self.is_sym(")") {
                            loop {
                                if self.is_sym("*") && matches!(self.peek_n(1).tok, Tok::Sym(")")) {
                                    self.bump();
                                    args.push(Expr::Star);
                                } else {
                                    args.push(self.expr()?);
                                }
                                if !self.eat_sym(",") {
                                    break;
                                }
                            }
                        }
                        self.expect_sym(")", &format!("to close {lw}("))?;
                        return Ok(Expr::Call { name: lw, args });
                    }
                    _ if RESERVED.contains(&lw.as_str()) => {
                        return Err(self
                            .err(format!("expected an expression, found the keyword `{w}`"))
                            .hint(format!("a field named `{w}` must be written in backquotes: `{w}`")))
                    }
                    _ => Expr::Field(vec![PathSeg::Name(w.clone())]),
                }
            }
            _ => return Err(self.err(format!("expected an expression, found {}", self.found()))),
        };
        self.bump();
        Ok(e)
    }
}

fn check_search_field(p: &Parser, field: &str, start: usize, end: usize) -> R<()> {
    let ok = field.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && field.chars().all(|c| c.is_ascii_alphanumeric() || "_.[]".contains(c));
    if ok {
        Ok(())
    } else {
        Err(p.err_span(start, end, format!("`{field}` is not a field name")))
    }
}

/// Named groups of a regex: (?P<name>…) or (?<name>…).
pub fn regex_fields(re: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = re;
    while let Some(i) = rest.find("(?") {
        let after = &rest[i + 2..];
        let after = after.strip_prefix('P').unwrap_or(after);
        if let Some(name) = after.strip_prefix('<') {
            if !name.starts_with('=') && !name.starts_with('!') {
                if let Some(end) = name.find('>') {
                    out.push(name[..end].to_string());
                }
            }
        }
        rest = &rest[i + 2..];
    }
    out
}
