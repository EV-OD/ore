//! Events, values, stream labels and tokens.

use super::enc::{hash64, put_bytes, put_ivar, put_uvar, Error, Rd, Result};
use std::fmt;

/// A field value. A missing field is null.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Value::Str(s) => f.write_str(s),
            Value::Int(i) => write!(f, "{i}"),
            Value::Float(x) => write!(f, "{x}"),
            Value::Bool(b) => write!(f, "{b}"),
        }
    }
}

/// Stream labels, sorted by name: `{env="prod",service="api"}`.
pub type Labels = Vec<(String, String)>;

/// What callers insert.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// nanoseconds since the Unix epoch
    pub time: i64,
    pub stream: Labels,
    pub msg: String,
    pub fields: Vec<(String, Value)>,
}

/// A stored row: the stream is an id (see `Store::labels`).
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub stream: u32,
    pub time: i64,
    pub msg: String,
    pub fields: Vec<(String, Value)>,
}

impl Row {
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
    pub(crate) fn mem_size(&self) -> usize {
        64 + self.msg.len() + self.fields.iter().map(|(n, v)| 48 + n.len() + if let Value::Str(s) = v { s.len() } else { 0 }).sum::<usize>()
    }
}

/// Sort labels and render the canonical key `{a="x",b="y"}`.
pub fn canonical(labels: &Labels) -> (Labels, String) {
    let mut l = labels.clone();
    l.sort();
    l.dedup_by(|a, b| a.0 == b.0);
    let mut key = String::from("{");
    for (i, (n, v)) in l.iter().enumerate() {
        if i > 0 {
            key.push(',');
        }
        key.push_str(n);
        key.push_str("=\"");
        for c in v.chars() {
            if c == '"' || c == '\\' {
                key.push('\\');
            }
            key.push(c);
        }
        key.push('"');
    }
    key.push('}');
    (l, key)
}

/// Inverse of `canonical`'s key.
pub fn parse_key(key: &str) -> Result<Labels> {
    let bad = || Error::corrupt(format!("stream key {key}"));
    let inner = key.strip_prefix('{').and_then(|k| k.strip_suffix('}')).ok_or_else(bad)?;
    let mut out = Vec::new();
    let mut chars = inner.chars().peekable();
    while chars.peek().is_some() {
        let mut name = String::new();
        for c in chars.by_ref() {
            if c == '=' {
                break;
            }
            name.push(c);
        }
        if chars.next() != Some('"') {
            return Err(bad());
        }
        let mut val = String::new();
        loop {
            match chars.next().ok_or_else(bad)? {
                '\\' => val.push(chars.next().ok_or_else(bad)?),
                '"' => break,
                c => val.push(c),
            }
        }
        out.push((name, val));
        match chars.next() {
            None => break,
            Some(',') => {}
            _ => return Err(bad()),
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- tokens

/// Calls `f` with each token of `text`: runs of letters, digits and `_`,
/// lowercased. Search words match these tokens.
pub fn for_each_token(text: &str, mut f: impl FnMut(&str)) {
    let mut buf = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() || c == '_' {
            buf.extend(c.to_lowercase());
        } else if !buf.is_empty() {
            f(&buf);
            buf.clear();
        }
    }
    if !buf.is_empty() {
        f(&buf);
    }
}

/// Is `word` (already lowercase) one of the tokens of `text`?
pub fn has_token(text: &str, word: &str) -> bool {
    let mut found = false;
    for_each_token(text, |t| found |= t == word);
    found
}

pub fn token_hash(token: &str) -> u64 {
    hash64(&[b"t", token.as_bytes()])
}

pub fn field_hash(field: &str, value: &str) -> u64 {
    hash64(&[b"f", field.as_bytes(), value.as_bytes()])
}

// ---------------------------------------------------------------- WAL payload

pub fn put_value(o: &mut Vec<u8>, v: &Value) {
    match v {
        Value::Str(s) => {
            o.push(0);
            put_bytes(o, s.as_bytes());
        }
        Value::Int(i) => {
            o.push(1);
            put_ivar(o, *i);
        }
        Value::Float(x) => {
            o.push(2);
            o.extend_from_slice(&x.to_le_bytes());
        }
        Value::Bool(b) => {
            o.push(3);
            o.push(*b as u8);
        }
    }
}

pub fn get_value(r: &mut Rd) -> Result<Value> {
    Ok(match r.u8()? {
        0 => Value::Str(r.str()?.to_string()),
        1 => Value::Int(r.ivar()?),
        2 => Value::Float(r.f64le()?),
        3 => Value::Bool(r.u8()? != 0),
        t => return Err(Error::corrupt(format!("value tag {t}"))),
    })
}

/// A batch of events with canonical stream keys, as written to the WAL.
pub fn encode_batch(events: &[(String, &Event)]) -> Vec<u8> {
    let mut o = Vec::with_capacity(events.len() * 128);
    put_uvar(&mut o, events.len() as u64);
    for (key, e) in events {
        put_ivar(&mut o, e.time);
        put_bytes(&mut o, key.as_bytes());
        put_bytes(&mut o, e.msg.as_bytes());
        put_uvar(&mut o, e.fields.len() as u64);
        for (n, v) in &e.fields {
            put_bytes(&mut o, n.as_bytes());
            put_value(&mut o, v);
        }
    }
    o
}

/// (stream key, time, msg, fields) per event.
pub fn decode_batch(b: &[u8], mut f: impl FnMut(&str, i64, String, Vec<(String, Value)>) -> Result<()>) -> Result<()> {
    let mut r = Rd::new(b);
    let n = r.uvar()?;
    for _ in 0..n {
        let time = r.ivar()?;
        let key = r.str()?;
        let msg = r.str()?.to_string();
        let nf = r.uvar()?;
        let mut fields = Vec::with_capacity(nf as usize);
        for _ in 0..nf {
            let name = r.str()?.to_string();
            fields.push((name, get_value(&mut r)?));
        }
        f(key, time, msg, fields)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip() {
        let l: Labels = vec![("service".into(), "a\"pi".into()), ("env".into(), "pr\\od".into())];
        let (sorted, key) = canonical(&l);
        assert_eq!(key, r#"{env="pr\\od",service="a\"pi"}"#);
        assert_eq!(parse_key(&key).unwrap(), sorted);
        assert_eq!(parse_key("{}").unwrap(), vec![]);
    }

    #[test]
    fn tokens() {
        let mut v = Vec::new();
        for_each_token("GET /api/v1 took=12ms Timeout! user_id=ü42", |t| v.push(t.to_string()));
        assert_eq!(v, ["get", "api", "v1", "took", "12ms", "timeout", "user_id", "ü42"]);
        assert!(has_token("Connection TIMEOUT", "timeout"));
        assert!(!has_token("timeouts", "timeout"));
    }
}
