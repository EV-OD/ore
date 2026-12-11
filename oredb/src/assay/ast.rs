//! Assay syntax tree. `Display` prints canonical Assay, which parses back
//! to an equal tree (the tests check this for every example).

use std::fmt::{self, Display, Formatter, Write};

/// Byte range in the source. Spans never take part in `==`, so trees
/// parsed from differently formatted text compare equal.
#[derive(Debug, Clone, Copy, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}
impl PartialEq for Span {
    fn eq(&self, _: &Span) -> bool {
        true
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Query(Query),
    CreateView { name: String, query: Query },
    CreateAlert { name: String, every: Duration, query: Query, notify: String },
    Insert { target: SourceItem, values: Vec<(Option<String>, Expr)> },
    Retain { target: SourceItem, keep: Duration },
    Rollup { source: SourceItem, into: String, every: Duration, stats: Stats },
    Index { source: String, field: String },
    Mirror { conninfo: String, tables: Vec<String> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    pub sources: Vec<SourceItem>,
    pub time: Option<TimeRange>,
    pub as_of: Option<Expr>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SourceItem {
    /// `logs`, `logs{service="api"}`, `pg.public.orders`
    Named { name: String, labels: Vec<Label> },
    /// `changes(pg.public.orders)`: the table's change stream
    Changes(String),
    /// `view errors_5m`
    View(String),
}

impl SourceItem {
    /// Mirrored Postgres tables and views hold current rows, not events, so
    /// they get no default time range.
    pub fn is_event_stream(&self) -> bool {
        match self {
            SourceItem::Named { name, .. } => !name.starts_with("pg."),
            SourceItem::Changes(_) => true,
            SourceItem::View(_) => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    pub name: String,
    pub op: LabelOp,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LabelOp {
    Eq,
    Ne,
    Match,
    NotMatch,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TimeRange {
    Since(Duration),
    All,
    Between(Expr, Expr),
}

/// A length of time, kept with the text it was written as.
#[derive(Debug, Clone, PartialEq)]
pub struct Duration {
    pub nanos: i128,
    pub text: String,
}

impl Duration {
    pub fn parse(text: &str) -> Option<Duration> {
        let mut nanos: f64 = 0.0;
        let mut rest = text;
        if rest.is_empty() {
            return None;
        }
        while !rest.is_empty() {
            let n = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
            if n == 0 {
                return None;
            }
            let num: f64 = rest[..n].parse().ok()?;
            rest = &rest[n..];
            let u = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
            let unit = match &rest[..u] {
                "ns" => 1.0,
                "us" => 1e3,
                "ms" => 1e6,
                "s" => 1e9,
                "m" => 60e9,
                "h" => 3600e9,
                "d" => 86400e9,
                "w" => 604800e9,
                _ => return None,
            };
            nanos += num * unit;
            rest = &rest[u..];
        }
        Some(Duration { nanos: nanos as i128, text: text.to_string() })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub kind: StepKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StepKind {
    Search(Search),
    Where(Expr),
    Parse { format: ParseFormat, from: Option<Expr> },
    Extend(Vec<(String, Expr)>),
    Project(Vec<(Expr, Option<String>)>),
    Drop(Vec<Expr>),
    Rename(Vec<(Expr, String)>),
    Dedup(Vec<Expr>),
    Sort(Vec<(Expr, bool)>), // bool: descending
    Take(u64),
    Sample(f64), // percent
    Stats(Stats),
    Timechart { bin: Duration, aggs: Vec<Agg>, by: Vec<Expr> },
    Top { n: u64, field: Expr, by: Agg },
    Patterns(Expr),
    Lookup { table: String, left: Expr, right: Option<Expr>, project: Vec<Expr> },
    Join { kind: JoinKind, query: Box<Query>, left: Expr, right: Option<Expr> },
    Tail,
}

impl StepKind {
    pub fn name(&self) -> &'static str {
        match self {
            StepKind::Search(_) => "search",
            StepKind::Where(_) => "where",
            StepKind::Parse { .. } => "parse",
            StepKind::Extend(_) => "extend",
            StepKind::Project(_) => "project",
            StepKind::Drop(_) => "drop",
            StepKind::Rename(_) => "rename",
            StepKind::Dedup(_) => "dedup",
            StepKind::Sort(_) => "sort",
            StepKind::Take(_) => "take",
            StepKind::Sample(_) => "sample",
            StepKind::Stats(_) => "stats",
            StepKind::Timechart { .. } => "timechart",
            StepKind::Top { .. } => "top",
            StepKind::Patterns(_) => "patterns",
            StepKind::Lookup { .. } => "lookup",
            StepKind::Join { .. } => "join",
            StepKind::Tail => "tail",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JoinKind {
    Inner,
    Left,
    Right,
    Full,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParseFormat {
    Json,
    Logfmt,
    /// `<name>` captures a field, `<_>` skips
    Pattern { pattern: String, fields: Vec<String> },
    Regex { pattern: String, flags: String, fields: Vec<String> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stats {
    pub aggs: Vec<Agg>,
    pub by: Vec<(Expr, Option<String>)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Agg {
    pub func: String,
    pub args: Vec<Expr>,
    pub exact: bool,
    pub alias: Option<String>,
}

impl Agg {
    /// Output column name: the alias, or `count`, `avg_latency`, `p95_took_ms`.
    pub fn out_name(&self) -> String {
        if let Some(a) = &self.alias {
            return a.clone();
        }
        match self.args.first() {
            Some(Expr::Field(p)) => format!("{}_{}", self.func, path_name(p, "_")),
            _ => self.func.clone(),
        }
    }
}

/// The search sub-language: everything here can be checked against block
/// bloom filters, min/max or postings before rows are read (except regex).
#[derive(Debug, Clone, PartialEq)]
pub enum Search {
    And(Vec<Search>),
    Or(Vec<Search>),
    Not(Box<Search>),
    /// a token of _msg; `prefix` for `time*`
    Word { text: String, prefix: bool },
    Phrase(String),
    Field { field: String, op: CmpOp, value: String, quoted: bool, prefix: bool },
    Regex { field: String, pattern: String, flags: String },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PathSeg {
    Name(String),
    Index(i64),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Duration(Duration),
    Regex { pattern: String, flags: String },
    /// `status`, `new.total`, `payload.items[0].sku`
    Field(Vec<PathSeg>),
    /// `count(*)`
    Star,
    Call { name: String, args: Vec<Expr> },
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Binary { op: BinOp, left: Box<Expr>, right: Box<Expr> },
    In { expr: Box<Expr>, list: Vec<Expr>, negated: bool },
    Between { expr: Box<Expr>, low: Box<Expr>, high: Box<Expr>, negated: bool },
    IsNull { expr: Box<Expr>, negated: bool },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Match,
    NotMatch,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

impl BinOp {
    pub fn prec(self) -> u8 {
        match self {
            BinOp::Or => 1,
            BinOp::And => 2,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Match | BinOp::NotMatch => 4,
            BinOp::Add | BinOp::Sub => 5,
            BinOp::Mul | BinOp::Div | BinOp::Rem => 6,
        }
    }
    pub fn text(self) -> &'static str {
        match self {
            BinOp::Or => "or",
            BinOp::And => "and",
            BinOp::Eq => "=",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::Match => "=~",
            BinOp::NotMatch => "!~",
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
        }
    }
}

pub fn path_name(p: &[PathSeg], sep: &str) -> String {
    let mut s = String::new();
    for (i, seg) in p.iter().enumerate() {
        match seg {
            PathSeg::Name(n) => {
                if i > 0 {
                    s.push_str(sep);
                }
                s.push_str(n);
            }
            PathSeg::Index(i) => {
                if sep == "." {
                    let _ = write!(s, "[{i}]");
                } else {
                    let _ = write!(s, "{sep}{i}");
                }
            }
        }
    }
    s
}

// ---------------------------------------------------------------- printing

pub fn quote(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            '\r' => o.push_str("\\r"),
            '\0' => o.push_str("\\0"),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn regex_text(pattern: &str, flags: &str) -> String {
    format!("/{}/{}", pattern.replace('/', "\\/"), flags)
}

fn is_plain_name(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(ch) if ch.is_ascii_alphabetic() || ch == '_')
        && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        && !super::parser::RESERVED.contains(&s.to_ascii_lowercase().as_str())
}

pub fn name(s: &str) -> String {
    if is_plain_name(s) {
        s.to_string()
    } else {
        format!("`{s}`")
    }
}

fn list<T>(f: &mut Formatter, items: &[T], each: impl Fn(&mut Formatter, &T) -> fmt::Result) -> fmt::Result {
    for (i, it) in items.iter().enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        each(f, it)?;
    }
    Ok(())
}

impl Display for Stmt {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Stmt::Query(q) => write!(f, "{q}"),
            Stmt::CreateView { name: n, query } => write!(f, "create view {} as\n{query}", name(n)),
            Stmt::CreateAlert { name: n, every, query, notify } => {
                write!(f, "create alert {} every {}\n{query}\nnotify ore({})", name(n), every.text, quote(notify))
            }
            Stmt::Insert { target, values } => {
                write!(f, "insert into {target} values (")?;
                list(f, values, |f, (n, v)| match n {
                    Some(n) => write!(f, "{} = {v}", name(n)),
                    None => write!(f, "{v}"),
                })?;
                f.write_str(")")
            }
            Stmt::Retain { target, keep } => write!(f, "retain {target} {}", keep.text),
            Stmt::Rollup { source, into, every, stats } => {
                write!(f, "rollup {source} into {} every {} {stats}", name(into), every.text)
            }
            Stmt::Index { source, field } => write!(f, "index {source} field {}", name(field)),
            Stmt::Mirror { conninfo, tables } => write!(f, "mirror pg {} tables {}", quote(conninfo), tables.join(", ")),
        }
    }
}

impl Display for Query {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str("from ")?;
        list(f, &self.sources, |f, s| write!(f, "{s}"))?;
        match &self.time {
            Some(TimeRange::Since(d)) => write!(f, " since {}", d.text)?,
            Some(TimeRange::All) => f.write_str(" since all")?,
            Some(TimeRange::Between(a, b)) => write!(f, " between {a} and {b}")?,
            None => {}
        }
        if let Some(t) = &self.as_of {
            write!(f, " as of {t}")?;
        }
        for s in &self.steps {
            write!(f, "\n| {}", s.kind)?;
        }
        Ok(())
    }
}

impl Display for SourceItem {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            SourceItem::Named { name, labels } => {
                f.write_str(name)?;
                if !labels.is_empty() {
                    f.write_str("{")?;
                    list(f, labels, |f, l| {
                        let op = match l.op {
                            LabelOp::Eq => "=",
                            LabelOp::Ne => "!=",
                            LabelOp::Match => "=~",
                            LabelOp::NotMatch => "!~",
                        };
                        write!(f, "{}{op}{}", l.name, quote(&l.value))
                    })?;
                    f.write_str("}")?;
                }
                Ok(())
            }
            SourceItem::Changes(t) => write!(f, "changes({t})"),
            SourceItem::View(v) => write!(f, "view {v}"),
        }
    }
}

impl Display for StepKind {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        write!(f, "{}", self.name())?;
        match self {
            StepKind::Search(s) => write!(f, " {s}"),
            StepKind::Where(e) => write!(f, " {e}"),
            StepKind::Parse { format, from } => {
                match format {
                    ParseFormat::Json => f.write_str(" json")?,
                    ParseFormat::Logfmt => f.write_str(" logfmt")?,
                    ParseFormat::Pattern { pattern, .. } => write!(f, " pattern {}", quote(pattern))?,
                    ParseFormat::Regex { pattern, flags, .. } => write!(f, " regex {}", regex_text(pattern, flags))?,
                }
                if let Some(e) = from {
                    write!(f, " from {e}")?;
                }
                Ok(())
            }
            StepKind::Extend(v) => {
                f.write_str(" ")?;
                list(f, v, |f, (n, e)| write!(f, "{} = {e}", name(n)))
            }
            StepKind::Project(v) => {
                f.write_str(" ")?;
                list(f, v, |f, (e, a)| match a {
                    Some(a) => write!(f, "{e} as {}", name(a)),
                    None => write!(f, "{e}"),
                })
            }
            StepKind::Drop(v) | StepKind::Dedup(v) => {
                f.write_str(" ")?;
                list(f, v, |f, e| write!(f, "{e}"))
            }
            StepKind::Rename(v) => {
                f.write_str(" ")?;
                list(f, v, |f, (e, n)| write!(f, "{e} as {}", name(n)))
            }
            StepKind::Sort(v) => {
                f.write_str(" ")?;
                list(f, v, |f, (e, d)| write!(f, "{e} {}", if *d { "desc" } else { "asc" }))
            }
            StepKind::Take(n) => write!(f, " {n}"),
            StepKind::Sample(p) => write!(f, " {p}%"),
            StepKind::Stats(s) => write!(f, "{}", &s.to_string()["stats".len()..]),
            StepKind::Timechart { bin, aggs, by } => {
                write!(f, " {} ", bin.text)?;
                list(f, aggs, |f, a| write!(f, "{a}"))?;
                if !by.is_empty() {
                    f.write_str(" by ")?;
                    list(f, by, |f, e| write!(f, "{e}"))?;
                }
                Ok(())
            }
            StepKind::Top { n, field, by } => write!(f, " {n} {field} by {by}"),
            StepKind::Patterns(e) => write!(f, " {e}"),
            StepKind::Lookup { table, left, right, project } => {
                write!(f, " {table} on {left}")?;
                if let Some(r) = right {
                    write!(f, " = {r}")?;
                }
                if !project.is_empty() {
                    f.write_str(" project ")?;
                    list(f, project, |f, e| write!(f, "{e}"))?;
                }
                Ok(())
            }
            StepKind::Join { kind, query, left, right } => {
                let k = match kind {
                    JoinKind::Inner => "",
                    JoinKind::Left => " kind=left",
                    JoinKind::Right => " kind=right",
                    JoinKind::Full => " kind=full",
                };
                write!(f, "{k} ({}) on {left}", query.to_string().replace('\n', " "))?;
                if let Some(r) = right {
                    write!(f, " = {r}")?;
                }
                Ok(())
            }
            StepKind::Tail => Ok(()),
        }
    }
}

impl Display for Stats {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str("stats ")?;
        list(f, &self.aggs, |f, a| write!(f, "{a}"))?;
        if !self.by.is_empty() {
            f.write_str(" by ")?;
            list(f, &self.by, |f, (e, a)| match a {
                Some(a) => write!(f, "{e} as {}", name(a)),
                None => write!(f, "{e}"),
            })?;
        }
        Ok(())
    }
}

impl Display for Agg {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        if self.exact {
            f.write_str("exact ")?;
        }
        write!(f, "{}(", self.func)?;
        list(f, &self.args, |f, e| write!(f, "{e}"))?;
        f.write_str(")")?;
        if let Some(a) = &self.alias {
            write!(f, " as {}", name(a))?;
        }
        Ok(())
    }
}

impl Display for Search {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Search::And(v) => {
                for (i, s) in v.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" ")?;
                    }
                    write!(f, "{s}")?;
                }
                Ok(())
            }
            Search::Or(v) => {
                f.write_str("(")?;
                for (i, s) in v.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" or ")?;
                    }
                    match s {
                        Search::And(_) => write!(f, "({s})")?,
                        _ => write!(f, "{s}")?,
                    }
                }
                f.write_str(")")
            }
            Search::Not(s) => match **s {
                // `--` would start a comment
                Search::And(_) | Search::Not(_) => write!(f, "-({s})"),
                _ => write!(f, "-{s}"),
            },
            Search::Word { text, prefix } => write!(f, "{text}{}", if *prefix { "*" } else { "" }),
            Search::Phrase(p) => f.write_str(&quote(p)),
            Search::Field { field, op, value, quoted, prefix } => {
                let op = match op {
                    CmpOp::Eq => "",
                    CmpOp::Ne => "!=",
                    CmpOp::Lt => "<",
                    CmpOp::Le => "<=",
                    CmpOp::Gt => ">",
                    CmpOp::Ge => ">=",
                };
                let v = if *quoted { quote(value) } else { value.clone() };
                write!(f, "{field}:{op}{v}{}", if *prefix { "*" } else { "" })
            }
            Search::Regex { field, pattern, flags } => write!(f, "{field} ~ {}", regex_text(pattern, flags)),
        }
    }
}

impl Expr {
    fn prec(&self) -> u8 {
        match self {
            Expr::Binary { op, .. } => op.prec(),
            Expr::Not(_) => 3,
            Expr::In { .. } | Expr::Between { .. } | Expr::IsNull { .. } => 4,
            Expr::Neg(_) => 7,
            _ => 9,
        }
    }
}

fn wrap(f: &mut Formatter, e: &Expr, min: u8) -> fmt::Result {
    if e.prec() < min {
        write!(f, "({e})")
    } else {
        write!(f, "{e}")
    }
}

impl Display for Expr {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Expr::Null => f.write_str("null"),
            Expr::Bool(b) => write!(f, "{b}"),
            Expr::Int(i) => write!(f, "{i}"),
            Expr::Float(x) => write!(f, "{x:?}"),
            Expr::Str(s) => f.write_str(&quote(s)),
            Expr::Duration(d) => f.write_str(&d.text),
            Expr::Regex { pattern, flags } => f.write_str(&regex_text(pattern, flags)),
            Expr::Field(p) => {
                for (i, seg) in p.iter().enumerate() {
                    match seg {
                        PathSeg::Name(n) => {
                            if i > 0 {
                                f.write_str(".")?;
                            }
                            f.write_str(&name(n))?;
                        }
                        PathSeg::Index(ix) => write!(f, "[{ix}]")?,
                    }
                }
                Ok(())
            }
            Expr::Star => f.write_str("*"),
            Expr::Call { name: n, args } => {
                write!(f, "{n}(")?;
                list(f, args, |f, e| write!(f, "{e}"))?;
                f.write_str(")")
            }
            Expr::Neg(e) => {
                f.write_str("-")?;
                wrap(f, e, 8) // -(-x), never --x (a comment)
            }
            Expr::Not(e) => {
                f.write_str("not ")?;
                wrap(f, e, 3)
            }
            Expr::Binary { op, left, right } => {
                let p = op.prec();
                // comparisons don't chain: both sides need parens at equal precedence
                let lmin = if p == 4 { 5 } else { p };
                wrap(f, left, lmin)?;
                write!(f, " {} ", op.text())?;
                wrap(f, right, p + 1)
            }
            Expr::In { expr, list: l, negated } => {
                wrap(f, expr, 5)?;
                f.write_str(if *negated { " not in (" } else { " in (" })?;
                list(f, l, |f, e| write!(f, "{e}"))?;
                f.write_str(")")
            }
            Expr::Between { expr, low, high, negated } => {
                wrap(f, expr, 5)?;
                f.write_str(if *negated { " not between " } else { " between " })?;
                wrap(f, low, 5)?;
                f.write_str(" and ")?;
                wrap(f, high, 5)
            }
            Expr::IsNull { expr, negated } => {
                wrap(f, expr, 5)?;
                f.write_str(if *negated { " is not null" } else { " is null" })
            }
        }
    }
}
