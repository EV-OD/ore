//! Assay lexer: source text -> tokens with byte positions.
//!
//! A few things are decided here because the parser can't undo them:
//! * `5m`, `1h`, `4bf92f35` (digits followed directly by letters) are one
//!   `NumWord` token: a duration or a bare word, the parser decides.
//! * `/…/flags` is a regex only right after `~`, `=~`, `!~` or the word
//!   `regex`; everywhere else `/` is division (or part of a search word
//!   such as `path:/api/*`).
//! * every token knows if whitespace came before it (search words are runs
//!   of touching tokens: `status:5*`) and if it starts a line (a script's
//!   next statement).

use super::error::ParseError;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    /// a name or a keyword (keywords are contextual)
    Ident(String),
    /// a `backquoted name`: never a keyword
    Name(String),
    Int(i64),
    Float(f64),
    /// digits directly followed by letters: 5m, 1h30m, 4bf92f3577b34da6
    NumWord(String),
    Str(String),
    Regex { pattern: String, flags: String },
    Sym(&'static str),
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub start: usize,
    pub end: usize,
    pub space_before: bool,
    pub line_start: bool,
}

const SYMS: &[&str] = &[
    "|>", "==", "!=", "<=", ">=", "=~", "!~", "|", ",", "(", ")", "{", "}", "[", "]", ".", ":", "=", "<", ">", "~",
    "+", "-", "*", "/", "%", ";",
];

pub fn lex(src: &str) -> Result<Vec<Token>, ParseError> {
    let b = src.as_bytes();
    let mut out: Vec<Token> = Vec::new();
    let mut i = 0;
    let mut space = true;
    let mut line_start = true;
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line_start = true;
            space = true;
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            space = true;
            i += 1;
            continue;
        }
        if c == b'-' && b.get(i + 1) == Some(&b'-') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        let tok = if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            Tok::Ident(src[start..i].to_string())
        } else if c == b'`' {
            i += 1;
            while i < b.len() && b[i] != b'`' && b[i] != b'\n' {
                i += 1;
            }
            if i >= b.len() || b[i] != b'`' {
                return Err(ParseError::at(src, start, i, "unterminated `name`"));
            }
            i += 1;
            if i - start == 2 {
                return Err(ParseError::at(src, start, i, "empty `` name"));
            }
            Tok::Name(src[start + 1..i - 1].to_string())
        } else if c.is_ascii_digit() {
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let mut float = false;
            if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
                float = true;
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < b.len() && (b[i].is_ascii_alphabetic() || b[i] == b'_') {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'.') {
                    i += 1;
                }
                Tok::NumWord(src[start..i].to_string())
            } else if float {
                Tok::Float(src[start..i].parse().unwrap())
            } else {
                match src[start..i].parse() {
                    Ok(v) => Tok::Int(v),
                    Err(_) => return Err(ParseError::at(src, start, i, "integer too large")),
                }
            }
        } else if c == b'"' || c == b'\'' {
            let (s, end) = lex_string(src, start)?;
            i = end;
            Tok::Str(s)
        } else if c == b'/' && regex_allowed(out.last()) {
            let (pattern, flags, end) = lex_regex(src, start)?;
            i = end;
            Tok::Regex { pattern, flags }
        } else if let Some(s) = SYMS.iter().find(|s| src[i..].starts_with(**s)) {
            i += s.len();
            Tok::Sym(s)
        } else {
            let ch = src[i..].chars().next().unwrap();
            let mut e = ParseError::at(src, start, start + ch.len_utf8(), format!("unexpected character `{ch}`"));
            match ch {
                '!' => e = e.hint("use `not`, `!=` or `!~`"),
                '&' => e = e.hint("use `and`"),
                '#' => e = e.hint("comments start with `--`"),
                _ => {}
            }
            return Err(e);
        };
        out.push(Token { tok, start, end: i, space_before: space, line_start });
        space = false;
        line_start = false;
    }
    out.push(Token { tok: Tok::Eof, start: src.len(), end: src.len(), space_before: true, line_start: true });
    Ok(out)
}

fn regex_allowed(prev: Option<&Token>) -> bool {
    match prev.map(|t| &t.tok) {
        Some(Tok::Sym(s)) => matches!(*s, "~" | "=~" | "!~"),
        Some(Tok::Ident(w)) => w.eq_ignore_ascii_case("regex"),
        _ => false,
    }
}

fn lex_string(src: &str, start: usize) -> Result<(String, usize), ParseError> {
    let quote = src.as_bytes()[start] as char;
    let mut s = String::new();
    let mut chars = src[start + 1..].char_indices();
    while let Some((off, ch)) = chars.next() {
        let pos = start + 1 + off;
        match ch {
            c if c == quote => return Ok((s, pos + 1)),
            '\\' => match chars.next() {
                Some((_, 'n')) => s.push('\n'),
                Some((_, 't')) => s.push('\t'),
                Some((_, 'r')) => s.push('\r'),
                Some((_, '0')) => s.push('\0'),
                Some((_, c @ ('\\' | '"' | '\''))) => s.push(c),
                Some((o, c)) => {
                    let p = start + 1 + o;
                    return Err(ParseError::at(src, pos, p + c.len_utf8(), format!("unknown escape `\\{c}` in string"))
                        .hint("escapes are \\n \\t \\r \\0 \\\\ \\\" \\'"));
                }
                None => break,
            },
            '\n' => {
                return Err(ParseError::at(src, start, pos, "unterminated string")
                    .hint(format!("close it with {quote} before the end of the line")))
            }
            c => s.push(c),
        }
    }
    Err(ParseError::at(src, start, src.len(), "unterminated string").hint(format!("close it with {quote}")))
}

fn lex_regex(src: &str, start: usize) -> Result<(String, String, usize), ParseError> {
    let b = src.as_bytes();
    let mut i = start + 1;
    let mut pat = String::new();
    while i < b.len() && b[i] != b'/' {
        if b[i] == b'\n' {
            break;
        }
        if b[i] == b'\\' && b.get(i + 1) == Some(&b'/') {
            pat.push('/');
            i += 2;
            continue;
        }
        let ch = src[i..].chars().next().unwrap();
        pat.push(ch);
        i += ch.len_utf8();
    }
    if i >= b.len() || b[i] != b'/' {
        return Err(ParseError::at(src, start, i, "unterminated regex").hint("end it with `/`, e.g. /time(d)? out/i"));
    }
    if pat.is_empty() {
        return Err(ParseError::at(src, start, i + 1, "empty regex"));
    }
    i += 1;
    let fs = i;
    while i < b.len() && b[i].is_ascii_alphabetic() {
        i += 1;
    }
    let flags = src[fs..i].to_string();
    if let Some(bad) = flags.chars().find(|c| !"imsx".contains(*c)) {
        return Err(ParseError::at(src, fs, i, format!("unknown regex flag `{bad}`")).hint("flags: i m s x"));
    }
    Ok((pat, flags, i))
}
