//! Recursive-descent parser.
//!
//! `#[x86] { ... }` and `#[arm] { ... }` blocks are resolved here: both are
//! parsed (so syntax errors are caught for every target), but only the block
//! matching the current target is kept.

use crate::ast::*;
use crate::lexer::{Tok, Token};
use crate::target::Platform;

#[derive(Debug)]
pub struct ParseError {
    pub line: usize,
    pub msg: String,
}

type R<T> = Result<T, ParseError>;

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
    plat: Platform,
    in_arm: bool,
}

fn tok_name(t: &Tok) -> String {
    match t {
        Tok::Ident(s) => format!("`{s}`"),
        Tok::Int(v) => format!("number {v}"),
        Tok::Str(_) => "string".into(),
        Tok::Phys(r) => format!("`@{r}`"),
        Tok::Eof => "end of file".into(),
        other => format!("`{}`", punct(other)),
    }
}

fn punct(t: &Tok) -> &'static str {
    match t {
        Tok::LParen => "(",
        Tok::RParen => ")",
        Tok::LBrace => "{",
        Tok::RBrace => "}",
        Tok::LBracket => "[",
        Tok::RBracket => "]",
        Tok::Comma => ",",
        Tok::Semi => ";",
        Tok::Colon => ":",
        Tok::Arrow => "->",
        Tok::DotDot => "..",
        Tok::Hash => "#",
        Tok::Dot => ".",
        Tok::FatArrow => "=>",
        Tok::At => "@",
        Tok::Assign => "=",
        _ => "operator",
    }
}

fn binop_of(t: &Tok) -> Option<(BinOp, u8)> {
    // Rust-like precedence: `a & MASK == 0` means `(a & MASK) == 0`.
    Some(match t {
        Tok::OrOr => (BinOp::LOr, 1),
        Tok::AndAnd => (BinOp::LAnd, 2),
        Tok::EqEq => (BinOp::Eq, 3),
        Tok::Ne => (BinOp::Ne, 3),
        Tok::Lt => (BinOp::Lt, 3),
        Tok::Le => (BinOp::Le, 3),
        Tok::Gt => (BinOp::Gt, 3),
        Tok::Ge => (BinOp::Ge, 3),
        Tok::Pipe => (BinOp::Or, 4),
        Tok::Caret => (BinOp::Xor, 5),
        Tok::Amp => (BinOp::And, 6),
        Tok::Shl => (BinOp::Shl, 7),
        Tok::Shr => (BinOp::Shr, 7),
        Tok::Plus => (BinOp::Add, 8),
        Tok::Minus => (BinOp::Sub, 8),
        Tok::Star => (BinOp::Mul, 9),
        Tok::Slash => (BinOp::Div, 9),
        Tok::Percent => (BinOp::Rem, 9),
        _ => return None,
    })
}

impl Parser {
    pub fn new(toks: Vec<Token>, plat: Platform) -> Parser {
        Parser { toks, pos: 0, plat, in_arm: false }
    }

    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn peek2(&self) -> &Tok {
        &self.toks[(self.pos + 1).min(self.toks.len() - 1)].tok
    }
    fn line(&self) -> usize {
        self.toks[self.pos].line
    }
    fn next(&mut self) -> Tok {
        let t = self.toks[self.pos].tok.clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek() == t {
            self.next();
            true
        } else {
            false
        }
    }
    fn err<T>(&self, msg: impl Into<String>) -> R<T> {
        Err(ParseError { line: self.line(), msg: msg.into() })
    }
    fn expect(&mut self, t: Tok) -> R<()> {
        if self.eat(&t) {
            Ok(())
        } else {
            self.err(format!("expected `{}`, found {}", punct(&t), tok_name(self.peek())))
        }
    }
    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Tok::Ident(s) if s == kw)
    }
    fn ident(&mut self, what: &str) -> R<String> {
        match self.peek().clone() {
            Tok::Ident(s) => {
                self.next();
                Ok(s)
            }
            t => self.err(format!("expected {what}, found {}", tok_name(&t))),
        }
    }

    // ---------------------------------------------------------------- items

    pub fn program(&mut self) -> R<Vec<Item>> {
        let mut items = Vec::new();
        while *self.peek() != Tok::Eof {
            items.extend(self.item()?);
        }
        Ok(items)
    }

    /// `#[x86]` / `#[arm]` -> does it match the current target?
    fn attr(&mut self) -> R<bool> {
        self.expect(Tok::Hash)?;
        self.expect(Tok::LBracket)?;
        let name = self.ident("a target name (x86, arm, bare, macos, linux, hosted)")?;
        let Some(m) = self.plat.matches_attr(&name) else {
            return self.err(format!("unknown target `{name}` (use x86, arm, bare, macos, linux or hosted)"));
        };
        self.expect(Tok::RBracket)?;
        Ok(m)
    }

    fn item(&mut self) -> R<Vec<Item>> {
        let line = self.line();
        if *self.peek() == Tok::Hash {
            let keep = self.attr()?;
            self.expect(Tok::LBrace)?;
            let mut items = Vec::new();
            while !self.eat(&Tok::RBrace) {
                if *self.peek() == Tok::Eof {
                    return self.err("unclosed `#[...] {` block");
                }
                items.extend(self.item()?);
            }
            return Ok(if keep { items } else { Vec::new() });
        }
        let kw = match self.peek() {
            Tok::Ident(s) => s.clone(),
            t => return self.err(format!("expected `fn`, `const`, `static` or `#[x86]`/`#[arm]`, found {}", tok_name(t))),
        };
        match kw.as_str() {
            "const" => {
                self.next();
                let name = self.ident("a constant name")?;
                let ty = if self.eat(&Tok::Colon) { Some(self.ty()?) } else { None };
                self.expect(Tok::Assign)?;
                let value = self.expr()?;
                self.expect(Tok::Semi)?;
                Ok(vec![Item::Const { name, ty, value, line }])
            }
            "static" => {
                self.next();
                let name = self.ident("a static name")?;
                self.expect(Tok::Colon)?;
                let ty = self.ty()?;
                let init = if self.eat(&Tok::Assign) {
                    if self.eat(&Tok::LBracket) {
                        let mut list = Vec::new();
                        while !self.eat(&Tok::RBracket) {
                            list.push(self.expr()?);
                            if !self.eat(&Tok::Comma) {
                                self.expect(Tok::RBracket)?;
                                break;
                            }
                        }
                        Some(Init::List(list))
                    } else {
                        Some(Init::Expr(self.expr()?))
                    }
                } else {
                    None
                };
                self.expect(Tok::Semi)?;
                Ok(vec![Item::Static { name, ty, init, extern_: false, line }])
            }
            "fn" | "naked" | "isr" => Ok(vec![Item::Fn(self.func()?)]),
            "extern" => {
                // extern fn f(..) -> T;   or   extern static NAME: T;
                self.next();
                if self.is_kw("static") {
                    self.next();
                    let name = self.ident("a static name")?;
                    self.expect(Tok::Colon)?;
                    let ty = self.ty()?;
                    self.expect(Tok::Semi)?;
                    return Ok(vec![Item::Static { name, ty, init: None, extern_: true, line }]);
                }
                if !self.is_kw("fn") {
                    return self.err("expected `fn` or `static` after `extern`");
                }
                self.next();
                let name = self.ident("a function name")?;
                self.expect(Tok::LParen)?;
                let mut params = Vec::new();
                while !self.eat(&Tok::RParen) {
                    let p = self.ident("a parameter name")?;
                    self.expect(Tok::Colon)?;
                    params.push((p, self.ty()?));
                    if !self.eat(&Tok::Comma) {
                        self.expect(Tok::RParen)?;
                        break;
                    }
                }
                let ret = if self.eat(&Tok::Arrow) { Some(self.ty()?) } else { None };
                self.expect(Tok::Semi)?;
                Ok(vec![Item::Fn(FnDef { name, params, ret, ret2: None, naked: false, isr: false, extern_: true, body: Vec::new(), line })])
            }
            "struct" => {
                self.next();
                let name = self.ident("a struct name")?;
                self.expect(Tok::LBrace)?;
                let mut fields = Vec::new();
                while !self.eat(&Tok::RBrace) {
                    let fname = self.ident("a field name")?;
                    self.expect(Tok::Colon)?;
                    let ty = self.ty()?;
                    let at = if self.eat(&Tok::At) {
                        match self.next() {
                            Tok::Int(v) => Some(v),
                            t => return self.err(format!("expected a byte offset after `@`, found {}", tok_name(&t))),
                        }
                    } else {
                        None
                    };
                    fields.push(Field { name: fname, ty, at });
                    if !self.eat(&Tok::Comma) {
                        self.expect(Tok::RBrace)?;
                        break;
                    }
                }
                Ok(vec![Item::Struct { name, fields, line }])
            }
            "vectors" => {
                self.next();
                self.expect(Tok::LBrace)?;
                let mut entries = Vec::new();
                while !self.eat(&Tok::RBrace) {
                    let l = self.line();
                    let key = match self.next() {
                        Tok::Int(v) => VecKey::Num(v),
                        Tok::Ident(n) => VecKey::Name(n),
                        t => return self.err(format!("expected a vector number (x86) or name like irq (arm), found {}", tok_name(&t))),
                    };
                    self.expect(Tok::FatArrow)?;
                    let h = self.ident("an isr name")?;
                    entries.push((key, h, l));
                    if !self.eat(&Tok::Comma) {
                        self.expect(Tok::RBrace)?;
                        break;
                    }
                }
                Ok(vec![Item::Vectors { entries }])
            }
            "enum" => {
                self.next();
                let name = self.ident("an enum name")?;
                let ty = if self.eat(&Tok::Colon) { Some(self.ty()?) } else { None };
                self.expect(Tok::LBrace)?;
                let mut variants = Vec::new();
                while !self.eat(&Tok::RBrace) {
                    let v = self.ident("a variant name")?;
                    let val = if self.eat(&Tok::Assign) { Some(self.expr()?) } else { None };
                    variants.push((v, val));
                    if !self.eat(&Tok::Comma) {
                        self.expect(Tok::RBrace)?;
                        break;
                    }
                }
                Ok(vec![Item::Enum { name, ty, variants, line }])
            }
            "link" => {
                // link "-framework", "AppKit";   link "-lobjc";
                self.next();
                let mut args = Vec::new();
                loop {
                    match self.next() {
                        Tok::Str(s) => args.push(String::from_utf8_lossy(&s).into_owned()),
                        t => return self.err(format!("expected a linker argument string, found {}", tok_name(&t))),
                    }
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(Tok::Semi)?;
                Ok(vec![Item::Link { args, line }])
            }
            "static_assert" => {
                self.next();
                self.expect(Tok::LParen)?;
                let cond = self.expr()?;
                let msg = if self.eat(&Tok::Comma) {
                    match self.next() {
                        Tok::Str(s) => String::from_utf8_lossy(&s).into_owned(),
                        t => return self.err(format!("expected a message string, found {}", tok_name(&t))),
                    }
                } else {
                    "static_assert failed".to_string()
                };
                self.expect(Tok::RParen)?;
                self.expect(Tok::Semi)?;
                Ok(vec![Item::StaticAssert { cond, msg, line }])
            }
            "import" => self.err("`import` must be alone on its own line: import \"file.ore\";"),
            other => self.err(format!("expected `fn`, `isr`, `struct`, `const`, `static`, `vectors` or `#[x86]`/`#[arm]`, found `{other}`")),
        }
    }

    fn func(&mut self) -> R<FnDef> {
        let line = self.line();
        let naked = self.is_kw("naked");
        let isr = self.is_kw("isr");
        if naked || isr {
            self.next();
        }
        if isr {
            // `isr name() {}` — the `fn` is optional
            if self.is_kw("fn") {
                self.next();
            }
        } else {
            if !self.is_kw("fn") {
                return self.err("expected `fn`");
            }
            self.next();
        }
        let name = self.ident("a function name")?;
        self.expect(Tok::LParen)?;
        let mut params = Vec::new();
        while !self.eat(&Tok::RParen) {
            let p = self.ident("a parameter name")?;
            self.expect(Tok::Colon)?;
            let t = self.ty()?;
            params.push((p, t));
            if !self.eat(&Tok::Comma) {
                self.expect(Tok::RParen)?;
                break;
            }
        }
        let (mut ret, mut ret2) = (None, None);
        if self.eat(&Tok::Arrow) {
            if self.eat(&Tok::LParen) {
                ret = Some(self.ty()?);
                self.expect(Tok::Comma)?;
                ret2 = Some(self.ty()?);
                self.expect(Tok::RParen)?;
            } else {
                ret = Some(self.ty()?);
            }
        }
        let body = self.block()?;
        Ok(FnDef { name, params, ret, ret2, naked, isr, extern_: false, body, line })
    }

    fn ty(&mut self) -> R<Ty> {
        if self.eat(&Tok::Star) {
            return Ok(Ty::Ptr(Box::new(self.ty()?)));
        }
        if self.eat(&Tok::LBracket) {
            let t = self.ty()?;
            self.expect(Tok::Semi)?;
            let n = match self.next() {
                Tok::Int(n) => n,
                t => return self.err(format!("expected array length, found {}", tok_name(&t))),
            };
            self.expect(Tok::RBracket)?;
            return Ok(Ty::Array(Box::new(t), n));
        }
        let name = self.ident("a type (u8 u16 u32 u64 i8 i16 i32 i64, *T, [T; N], or a struct name)")?;
        Ok(Ty::from_name(&name).unwrap_or(Ty::Struct(name)))
    }

    // ----------------------------------------------------------- statements

    fn block(&mut self) -> R<Vec<Stmt>> {
        self.expect(Tok::LBrace)?;
        let mut v = Vec::new();
        while !self.eat(&Tok::RBrace) {
            if *self.peek() == Tok::Eof {
                return self.err("unclosed `{`");
            }
            v.push(self.stmt()?);
        }
        Ok(v)
    }

    /// `;` ends a statement; a single-statement match arm may end with `,` or `}`
    fn end_stmt(&mut self) -> R<()> {
        if self.in_arm && matches!(self.peek(), Tok::Comma | Tok::RBrace) {
            return Ok(());
        }
        self.expect(Tok::Semi)
    }

    fn stmt(&mut self) -> R<Stmt> {
        let line = self.line();
        let s = |kind| Ok(Stmt { kind, line });

        if *self.peek() == Tok::Hash {
            let keep = self.attr()?;
            let b = self.block()?;
            return s(StmtKind::Block(if keep { b } else { Vec::new() }));
        }
        if *self.peek() == Tok::LBrace {
            return s(StmtKind::Block(self.block()?));
        }

        let kw = match self.peek() {
            Tok::Ident(k) => k.clone(),
            _ => String::new(),
        };
        match kw.as_str() {
            "reg" if matches!(self.toks.get(self.pos + 2).map(|t| &t.tok), Some(Tok::Comma))
                || self.multi_reg_ahead() => {
                // reg q, r = divmod(a, b);   (also: reg q: u64, r: u64 = ...)
                self.next();
                let mut decls = Vec::new();
                let mut targets = Vec::new();
                loop {
                    let l = self.line();
                    let name = self.ident("a variable name")?;
                    let ty = if self.eat(&Tok::Colon) { Some(self.ty()?) } else { None };
                    targets.push(Expr::new(ExprKind::Name(name.clone()), l));
                    decls.push(Stmt { kind: StmtKind::Reg { name, ty, pin: None, init: None }, line: l });
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(Tok::Assign)?;
                let value = self.expr()?;
                self.end_stmt()?;
                decls.push(Stmt { kind: StmtKind::MultiAssign { targets, value }, line });
                s(StmtKind::Seq(decls))
            }
            "reg" => {
                self.next();
                let name = self.ident("a variable name")?;
                let ty = if self.eat(&Tok::Colon) { Some(self.ty()?) } else { None };
                let pin = if self.is_kw("in") {
                    self.next();
                    match self.next() {
                        Tok::Ident(r) if vreg_index(&r).is_some() => Some(Pin::V(vreg_index(&r).unwrap())),
                        Tok::Phys(r) => Some(Pin::P(r)),
                        t => return self.err(format!("expected r0..r11 or @reg after `in`, found {}", tok_name(&t))),
                    }
                } else {
                    None
                };
                let init = if self.eat(&Tok::Assign) { Some(self.expr()?) } else { None };
                self.end_stmt()?;
                s(StmtKind::Reg { name, ty, pin, init })
            }
            "let" => {
                self.next();
                let name = self.ident("a variable name")?;
                let ty = if self.eat(&Tok::Colon) { Some(self.ty()?) } else { None };
                let init = if self.eat(&Tok::Assign) { Some(self.expr()?) } else { None };
                self.end_stmt()?;
                s(StmtKind::Let { name, ty, init })
            }
            "if" => {
                self.next();
                self.if_rest(line)
            }
            "while" => {
                self.next();
                let cond = self.expr()?;
                let body = self.block()?;
                s(StmtKind::While { cond, body })
            }
            "loop" => {
                self.next();
                s(StmtKind::Loop(self.block()?))
            }
            "for" => {
                self.next();
                let var = self.ident("a loop variable")?;
                if !self.is_kw("in") {
                    return self.err("expected `in` (for i in 0..10 { ... })");
                }
                self.next();
                let start = self.expr()?;
                self.expect(Tok::DotDot)?;
                let end = self.expr()?;
                let body = self.block()?;
                s(StmtKind::For { var, start, end, body })
            }
            "cmp" | "test" => {
                self.next();
                let a = self.expr()?;
                self.expect(Tok::Comma)?;
                let b = self.expr()?;
                self.end_stmt()?;
                s(if kw == "cmp" { StmtKind::Cmp(a, b) } else { StmtKind::Test(a, b) })
            }
            "match" => {
                self.next();
                let scrut = self.expr()?;
                self.expect(Tok::LBrace)?;
                let mut arms = Vec::new();
                while !self.eat(&Tok::RBrace) {
                    let l = self.line();
                    let mut pats = Vec::new();
                    loop {
                        if matches!(self.peek(), Tok::Ident(n) if n == "_") {
                            self.next();
                            pats.push(Pat::Default);
                        } else {
                            // patterns stop below `|` (which separates alternatives)
                            let a = self.binary(5)?;
                            if self.eat(&Tok::DotDot) {
                                pats.push(Pat::Range(a, self.binary(5)?));
                            } else {
                                pats.push(Pat::Value(a));
                            }
                        }
                        if !self.eat(&Tok::Pipe) {
                            break;
                        }
                    }
                    self.expect(Tok::FatArrow)?;
                    let body = if *self.peek() == Tok::LBrace {
                        self.block()?
                    } else {
                        let outer = std::mem::replace(&mut self.in_arm, true);
                        let st = self.stmt();
                        self.in_arm = outer;
                        vec![st?]
                    };
                    self.eat(&Tok::Comma);
                    arms.push(Arm { pats, body, line: l });
                }
                s(StmtKind::Match { scrut, arms })
            }
            "repeat" => {
                self.next();
                let count = self.expr()?;
                let body = self.block()?;
                s(StmtKind::Repeat { count, body })
            }
            "break" => {
                self.next();
                self.end_stmt()?;
                s(StmtKind::Break)
            }
            "continue" => {
                self.next();
                self.end_stmt()?;
                s(StmtKind::Continue)
            }
            "return" => {
                self.next();
                let mut vals = Vec::new();
                if *self.peek() != Tok::Semi {
                    vals.push(self.expr()?);
                    // in a one-line match arm the comma ends the arm (use { } for `return a, b;`)
                    if !self.in_arm && self.eat(&Tok::Comma) {
                        vals.push(self.expr()?);
                    }
                }
                self.end_stmt()?;
                s(StmtKind::Return(vals))
            }
            "asm" => {
                self.next();
                // optional `asm x86 { ... }` / `asm arm { ... }`
                let keep = match self.peek().clone() {
                    Tok::Ident(a) => {
                        self.next();
                        match self.plat.matches_attr(&a) {
                            Some(m) => m,
                            None => return self.err(format!("unknown target `{a}` (use x86, arm, bare, macos, linux or hosted)")),
                        }
                    }
                    _ => true,
                };
                self.expect(Tok::LBrace)?;
                let mut lines = Vec::new();
                loop {
                    match self.next() {
                        Tok::Str(bytes) => lines.push(String::from_utf8_lossy(&bytes).into_owned()),
                        Tok::Semi | Tok::Comma => {}
                        Tok::RBrace => break,
                        t => return self.err(format!("inside asm {{ }} write instructions as strings, found {}", tok_name(&t))),
                    }
                }
                s(if keep { StmtKind::Asm(lines) } else { StmtKind::Block(Vec::new()) })
            }
            "import" => self.err("`import` must be alone on its own line: import \"file.ore\";"),
            _ => {
                let lhs = self.expr()?;
                // `a, b = f();` — but in a one-line match arm the comma ends the arm
                if *self.peek() == Tok::Comma && !self.in_arm {
                    // q, r = divmod(a, b);
                    let mut targets = vec![lhs];
                    while self.eat(&Tok::Comma) {
                        targets.push(self.expr()?);
                    }
                    self.expect(Tok::Assign)?;
                    let value = self.expr()?;
                    self.end_stmt()?;
                    return s(StmtKind::MultiAssign { targets, value });
                }
                let op = match self.peek() {
                    Tok::Assign => Some(None),
                    Tok::OpAssign(op) => Some(Some(*op)),
                    _ => None,
                };
                if let Some(op) = op {
                    self.next();
                    let value = self.expr()?;
                    self.end_stmt()?;
                    s(StmtKind::Assign { target: lhs, op, value })
                } else {
                    self.end_stmt()?;
                    s(StmtKind::Expr(lhs))
                }
            }
        }
    }

    /// `reg a: T, b = ...` — a comma after the first declaration
    fn multi_reg_ahead(&self) -> bool {
        let mut i = self.pos + 2; // past `reg name`
        if !matches!(self.toks.get(i).map(|t| &t.tok), Some(Tok::Colon)) {
            return false;
        }
        // skip a type: *, [, idents, ;, ints, ]
        i += 1;
        let mut depth = 0;
        while let Some(t) = self.toks.get(i) {
            match &t.tok {
                Tok::LBracket => depth += 1,
                Tok::RBracket => depth -= 1,
                Tok::Comma if depth == 0 => return true,
                Tok::Star | Tok::Ident(_) | Tok::Int(_) | Tok::Semi if depth > 0 || !matches!(t.tok, Tok::Semi) => {}
                _ => return false,
            }
            i += 1;
        }
        false
    }

    fn if_rest(&mut self, line: usize) -> R<Stmt> {
        let cond = self.expr()?;
        let then = self.block()?;
        let els = if self.is_kw("else") {
            self.next();
            if self.is_kw("if") {
                let l = self.line();
                self.next();
                Some(vec![self.if_rest(l)?])
            } else {
                Some(self.block()?)
            }
        } else {
            None
        };
        Ok(Stmt { kind: StmtKind::If { cond, then, els }, line })
    }

    // ---------------------------------------------------------- expressions

    pub fn expr(&mut self) -> R<Expr> {
        self.binary(1)
    }

    fn binary(&mut self, min: u8) -> R<Expr> {
        let mut lhs = self.cast()?;
        while let Some((op, prec)) = binop_of(self.peek()) {
            if prec < min {
                break;
            }
            let line = self.line();
            self.next();
            let rhs = self.binary(prec + 1)?;
            lhs = Expr::new(ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), line);
        }
        Ok(lhs)
    }

    fn cast(&mut self) -> R<Expr> {
        let mut e = self.unary()?;
        while self.is_kw("as") {
            let line = self.line();
            self.next();
            let t = self.ty()?;
            e = Expr::new(ExprKind::Cast(Box::new(e), t), line);
        }
        Ok(e)
    }

    fn unary(&mut self) -> R<Expr> {
        let line = self.line();
        let op = match self.peek() {
            Tok::Minus => UnOp::Neg,
            Tok::Tilde => UnOp::Not,
            Tok::Bang => UnOp::LNot,
            Tok::Amp => {
                self.next();
                let e = self.unary()?;
                return Ok(Expr::new(ExprKind::AddrOf(Box::new(e)), line));
            }
            _ => return self.postfix(),
        };
        self.next();
        let e = self.unary()?;
        Ok(Expr::new(ExprKind::Unary(op, Box::new(e)), line))
    }

    /// primary followed by `.field` and `(args)` (call through a pointer)
    fn postfix(&mut self) -> R<Expr> {
        let mut e = self.primary()?;
        loop {
            let line = self.line();
            if self.eat(&Tok::Dot) {
                let f = self.ident("a field name after `.`")?;
                e = Expr::new(ExprKind::Field(Box::new(e), f), line);
            } else if *self.peek() == Tok::LBracket {
                // x[lo..hi] — a bit range
                self.next();
                let lo = self.expr()?;
                if !self.eat(&Tok::DotDot) {
                    return self.err("x[lo..hi] selects bits lo..hi-1 of x; to access memory write [x + i] or u8[x + i]");
                }
                let hi = self.expr()?;
                self.expect(Tok::RBracket)?;
                e = Expr::new(ExprKind::Bits(Box::new(e), Box::new(lo), Box::new(hi)), line);
            } else if *self.peek() == Tok::LParen && !matches!(e.kind, ExprKind::Call(..)) {
                self.next();
                let args = self.args()?;
                e = Expr::new(ExprKind::CallPtr(Box::new(e), args), line);
            } else {
                return Ok(e);
            }
        }
    }

    fn args(&mut self) -> R<Vec<Expr>> {
        let mut args = Vec::new();
        while !self.eat(&Tok::RParen) {
            args.push(self.expr()?);
            if !self.eat(&Tok::Comma) {
                self.expect(Tok::RParen)?;
                break;
            }
        }
        Ok(args)
    }

    fn primary(&mut self) -> R<Expr> {
        let line = self.line();
        let e = |k| Ok(Expr::new(k, line));
        match self.next() {
            Tok::Int(v) => e(ExprKind::Int(v)),
            Tok::Str(s) => e(ExprKind::Str(s)),
            Tok::Phys(r) => e(ExprKind::Phys(r)),
            Tok::LParen => {
                let x = self.expr()?;
                self.expect(Tok::RParen)?;
                Ok(x)
            }
            Tok::LBracket => {
                let a = self.expr()?;
                self.expect(Tok::RBracket)?;
                e(ExprKind::Mem(None, Box::new(a)))
            }
            Tok::Ident(name) => {
                if let (Some(t), Tok::LBracket) = (Ty::from_name(&name), self.peek()) {
                    self.next();
                    let a = self.expr()?;
                    self.expect(Tok::RBracket)?;
                    return e(ExprKind::Mem(Some(t), Box::new(a)));
                }
                if name == "sizeof" {
                    self.expect(Tok::LParen)?;
                    let t = self.ty()?;
                    self.expect(Tok::RParen)?;
                    return e(ExprKind::SizeOf(t));
                }
                if *self.peek() == Tok::LParen {
                    self.next();
                    let args = self.args()?;
                    return e(ExprKind::Call(name, args));
                }
                let _ = self.peek2();
                e(ExprKind::Name(name))
            }
            t => {
                self.pos -= 1;
                self.err(format!("expected an expression, found {}", tok_name(&t)))
            }
        }
    }
}

/// `r0`..`r11` -> 0..11
pub fn vreg_index(s: &str) -> Option<usize> {
    let n: usize = s.strip_prefix('r')?.parse().ok()?;
    if n <= 11 && s == format!("r{n}") {
        Some(n)
    } else {
        None
    }
}
