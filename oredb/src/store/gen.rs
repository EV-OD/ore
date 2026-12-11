//! Synthetic logs for tests and benchmarks: HTTP access logs from a few
//! hundred service instances, with the fields a logfmt parser would pull out.

use super::model::{Event, Value};

pub struct Gen {
    state: u64,
    pub streams: u64,
    pub start: i64,
    /// time between consecutive events, ns
    pub step: i64,
    pub seq: u64,
    /// length of the last event written as one logfmt text line
    pub last_line_len: u64,
}

const SERVICES: &[&str] = &["api", "pay", "auth", "web", "search", "cart", "mail", "agent"];
const METHODS: &[&str] = &["GET", "GET", "GET", "POST", "PUT", "DELETE"];
const PATHS: &[&str] = &["/api/orders", "/api/users", "/api/cart", "/api/search", "/login", "/health", "/api/pay", "/api/items"];
const ERRORS: &[&str] = &["connection refused", "upstream timeout", "deadlock detected", "invalid token", "rate limited"];

impl Gen {
    /// `streams` service instances; `count` events spread evenly over `span_ns` ending at `end_ns`.
    pub fn new(seed: u64, streams: u64, count: u64, end_ns: i64, span_ns: i64) -> Gen {
        let step = (span_ns / count.max(1) as i64).max(1);
        Gen { state: seed | 1, streams: streams.max(1), start: end_ns - step * count as i64, step, seq: 0, last_line_len: 0 }
    }

    fn rnd(&mut self) -> u64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        self.state
    }

    fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
        v[(self.rnd() % v.len() as u64) as usize]
    }

    pub fn event(&mut self) -> Event {
        let seq = self.seq;
        self.seq += 1;
        let time = self.start + seq as i64 * self.step;
        let inst = self.rnd() % self.streams;
        let service = SERVICES[(inst % SERVICES.len() as u64) as usize];
        let env = if inst.is_multiple_of(10) { "dev" } else { "prod" };
        let method = self.pick(METHODS);
        let path = self.pick(PATHS);
        let r = self.rnd() % 1000;
        let status: i64 = if r < 900 { 200 } else if r < 950 { 404 } else if r < 985 { 500 } else { 503 };
        let took = (self.rnd() % 50) as i64 + if status >= 500 { 1000 + (self.rnd() % 4000) as i64 } else { 0 };
        let user = format!("u{}", self.rnd() % 50_000);
        let trace = format!("{:016x}", self.rnd());
        let level = if status >= 500 { "error" } else if status == 404 { "warn" } else { "info" };
        // a structured log: a short message plus fields. The same event as
        // one text line (`line_len`) is what raw-size numbers compare with.
        let mut msg = format!("{method} {path} {status} {took}ms");
        if status >= 500 {
            msg.push_str(": ");
            msg.push_str(self.pick(ERRORS));
        }
        self.last_line_len = format!("level={level} method={method} path={path} status={status} took_ms={took} user={user} trace_id={trace} msg=\"{msg}\"").len() as u64 + 1;
        Event {
            time,
            stream: vec![("service".into(), service.into()), ("env".into(), env.into()), ("instance".into(), format!("{service}-{inst}"))],
            msg,
            fields: vec![
                ("level".into(), Value::Str(level.into())),
                ("method".into(), Value::Str(method.into())),
                ("path".into(), Value::Str(path.into())),
                ("status".into(), Value::Int(status)),
                ("took_ms".into(), Value::Int(took)),
                ("user".into(), Value::Str(user)),
                ("trace_id".into(), Value::Str(trace)),
                ("seq".into(), Value::Int(seq as i64)),
            ],
        }
    }
}
