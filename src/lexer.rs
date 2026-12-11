//! Hand-written lexer. Produces tokens tagged with their expanded-source line.

use crate::ast::BinOp;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(u64),
    Str(Vec<u8>),
    Phys(String), // @rax
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Semi,
    Colon,
    Arrow,
    DotDot,
    Dot,
    FatArrow,
    At,
    Hash,
    Assign,
    OpAssign(BinOp),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Amp,
    Pipe,
    Caret,
    Tilde,
    Bang,
    Shl,
    Shr,
    EqEq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub line: usize,
}

#[derive(Debug)]
pub struct LexError {
    pub line: usize,
    pub msg: String,
}

pub fn lex(src: &str) -> Result<Vec<Token>, LexError> {
    let b = src.as_bytes();
    let mut i = 0;
    let mut line = 0;
    let mut out = Vec::new();
    let err = |line, msg: String| Err(LexError { line, msg });

    while i < b.len() {
        let c = b[i];
        // whitespace & comments
        if c == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            let start = line;
            i += 2;
            loop {
                if i + 1 >= b.len() {
                    return err(start, "unterminated /* comment".into());
                }
                if b[i] == b'\n' {
                    line += 1;
                }
                if b[i] == b'*' && b[i + 1] == b'/' {
                    i += 2;
                    break;
                }
                i += 1;
            }
            continue;
        }

        let tok_line = line;
        let push = |out: &mut Vec<Token>, t| out.push(Token { tok: t, line: tok_line });

        // identifiers / keywords
        if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            push(&mut out, Tok::Ident(src[s..i].to_string()));
            continue;
        }
        // physical register
        if c == b'@' && !b.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic()) {
            i += 1;
            push(&mut out, Tok::At);
            continue;
        }
        if c == b'@' {
            let s = i + 1;
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            if s == i {
                return err(line, "expected a register name after `@`".into());
            }
            push(&mut out, Tok::Phys(src[s..i].to_string()));
            continue;
        }
        // numbers
        if c.is_ascii_digit() {
            let (radix, mut j) = match (c, b.get(i + 1)) {
                (b'0', Some(b'x' | b'X')) => (16, i + 2),
                (b'0', Some(b'b' | b'B')) => (2, i + 2),
                (b'0', Some(b'o' | b'O')) => (8, i + 2),
                _ => (10, i),
            };
            let s = j;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            let digits: String = src[s..j].chars().filter(|&c| c != '_').collect();
            i = j;
            match u64::from_str_radix(&digits, radix) {
                Ok(v) => push(&mut out, Tok::Int(v)),
                Err(_) => return err(line, format!("bad number literal `{}`", &src[s..j])),
            }
            continue;
        }
        // char literal -> integer
        if c == b'\'' {
            i += 1;
            let (v, n) = escape(b, i).map_err(|m| LexError { line, msg: m })?;
            i += n;
            if b.get(i) != Some(&b'\'') {
                return err(line, "unterminated character literal".into());
            }
            i += 1;
            push(&mut out, Tok::Int(v as u64));
            continue;
        }
        // string literal
        if c == b'"' {
            i += 1;
            let mut s = Vec::new();
            loop {
                match b.get(i) {
                    None | Some(b'\n') => return err(line, "unterminated string".into()),
                    Some(b'"') => {
                        i += 1;
                        break;
                    }
                    _ => {
                        let (v, n) = escape(b, i).map_err(|m| LexError { line, msg: m })?;
                        s.push(v);
                        i += n;
                    }
                }
            }
            push(&mut out, Tok::Str(s));
            continue;
        }

        // punctuation (longest match first)
        let rest = &b[i..];
        let three: &[(&[u8], Tok)] = &[
            (b"<<=", Tok::OpAssign(BinOp::Shl)),
            (b">>=", Tok::OpAssign(BinOp::Shr)),
        ];
        let two: &[(&[u8], Tok)] = &[
            (b"->", Tok::Arrow),
            (b"=>", Tok::FatArrow),
            (b"..", Tok::DotDot),
            (b"==", Tok::EqEq),
            (b"!=", Tok::Ne),
            (b"<=", Tok::Le),
            (b">=", Tok::Ge),
            (b"<<", Tok::Shl),
            (b">>", Tok::Shr),
            (b"&&", Tok::AndAnd),
            (b"||", Tok::OrOr),
            (b"+=", Tok::OpAssign(BinOp::Add)),
            (b"-=", Tok::OpAssign(BinOp::Sub)),
            (b"*=", Tok::OpAssign(BinOp::Mul)),
            (b"/=", Tok::OpAssign(BinOp::Div)),
            (b"%=", Tok::OpAssign(BinOp::Rem)),
            (b"&=", Tok::OpAssign(BinOp::And)),
            (b"|=", Tok::OpAssign(BinOp::Or)),
            (b"^=", Tok::OpAssign(BinOp::Xor)),
        ];
        if let Some((p, t)) = three.iter().chain(two).find(|(p, _)| rest.starts_with(p)) {
            i += p.len();
            push(&mut out, t.clone());
            continue;
        }
        let t = match c {
            b'(' => Tok::LParen,
            b')' => Tok::RParen,
            b'{' => Tok::LBrace,
            b'}' => Tok::RBrace,
            b'[' => Tok::LBracket,
            b']' => Tok::RBracket,
            b',' => Tok::Comma,
            b';' => Tok::Semi,
            b':' => Tok::Colon,
            b'#' => Tok::Hash,
            b'.' => Tok::Dot,
            b'=' => Tok::Assign,
            b'+' => Tok::Plus,
            b'-' => Tok::Minus,
            b'*' => Tok::Star,
            b'/' => Tok::Slash,
            b'%' => Tok::Percent,
            b'&' => Tok::Amp,
            b'|' => Tok::Pipe,
            b'^' => Tok::Caret,
            b'~' => Tok::Tilde,
            b'!' => Tok::Bang,
            b'<' => Tok::Lt,
            b'>' => Tok::Gt,
            _ => return err(line, format!("unexpected character `{}`", c as char)),
        };
        i += 1;
        push(&mut out, t);
    }
    out.push(Token { tok: Tok::Eof, line });
    Ok(out)
}

/// Decode one (possibly escaped) byte at b[i]; returns (byte, bytes consumed).
fn escape(b: &[u8], i: usize) -> Result<(u8, usize), String> {
    match b.get(i) {
        None => Err("unexpected end of input".into()),
        Some(b'\\') => {
            let v = match b.get(i + 1) {
                Some(b'n') => b'\n',
                Some(b't') => b'\t',
                Some(b'r') => b'\r',
                Some(b'0') => 0,
                Some(b'\\') => b'\\',
                Some(b'\'') => b'\'',
                Some(b'"') => b'"',
                Some(b'x') => {
                    let h = b.get(i + 2..i + 4).ok_or("bad \\x escape")?;
                    let h = std::str::from_utf8(h).map_err(|_| "bad \\x escape")?;
                    let v = u8::from_str_radix(h, 16).map_err(|_| "bad \\x escape")?;
                    return Ok((v, 4));
                }
                _ => return Err("unknown escape".into()),
            };
            Ok((v, 2))
        }
        Some(&c) => Ok((c, 1)),
    }
}
