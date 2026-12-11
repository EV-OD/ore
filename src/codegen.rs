//! Code generator: AST -> assembly text, through the `Target` vocabulary.
//!
//! Strategy (deliberately simple and predictable — it's a teaching compiler):
//!   * every expression is evaluated into `acc`
//!   * a binary op evaluates the left side into acc; if the right side is a
//!     constant or a register it is used directly, otherwise acc is pushed,
//!     the right side evaluated, moved to `tmp`, and acc popped back
//!   * `reg` variables get a callee-saved register (r6..r11) for their scope
//!   * `let` variables get stack slots at [sp + 8*k]
//!   * the function prologue saves exactly the callee-saved registers the
//!     body wrote, and the asm output says which ones and why
//!   * struct fields are just named offsets: `p.x` is `u32[p + 8]`
//!
//! Every Ore statement is preceded in the output by a comment with its
//! source location and text, so you can read Ore and assembly side by side.

use crate::ast::*;
use crate::parser::vreg_index;
use crate::preprocess::Source;
use crate::target::*;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug)]
pub struct CompileError {
    pub line: usize,
    pub msg: String,
}

type R<T> = Result<T, CompileError>;

fn err<T>(line: usize, msg: impl Into<String>) -> R<T> {
    Err(CompileError { line, msg: msg.into() })
}

#[derive(Clone, Debug)]
enum Loc {
    VReg(usize),
    Phys(String),
    Stack(i64),
    Static(String),
    Const(i64),
    Func(String),
}

#[derive(Clone, Debug)]
struct Var {
    loc: Loc,
    ty: Ty,
}

struct FnInfo {
    nparams: usize,
    ret: Option<Ty>,
    ret2: Option<Ty>,
    isr: bool,
    extern_: bool,
}

struct StructInfo {
    size: u64,
    align: u64,
    fields: Vec<(String, u64, Ty)>,
}

#[derive(Default)]
struct Scope {
    vars: HashMap<String, Var>,
    owned: Vec<usize>,
}

const KEYWORDS: &[&str] = &[
    "reg", "let", "const", "static", "fn", "naked", "isr", "struct", "vectors", "if", "else", "while", "loop", "for",
    "in", "break", "continue", "return", "asm", "as", "import", "sp", "cmp", "test", "sizeof", "match", "repeat",
    "enum", "static_assert", "extern", "link",
];
const FLAGS: &[&str] = &["zero", "carry", "overflow", "negative", "below", "above", "less", "greater"];
pub const INTRINSICS: &[&str] = &[
    "outb", "outw", "outl", "inb", "inw", "inl", "irq_on", "irq_off", "wait", "barrier", "cycles", "mrs", "msr",
    "clz", "ctz", "popcount", "bswap16", "bswap32", "bswap64", "rotl", "rotr", "syscall", "atomic_add", "atomic_swap",
    "atomic_cas", "atomic_load", "atomic_store", "pause",
];
/// things a user-mode process isn't allowed to do
const BARE_ONLY: &[&str] = &["outb", "outw", "outl", "inb", "inw", "inl", "irq_on", "irq_off", "wait", "msr"];

pub struct Gen<'a> {
    t: Box<dyn Target>,
    plat: Platform,
    tables: Out,
    /// `link` items: Mach-O linker options
    links: Vec<Vec<String>>,
    src: &'a Source,
    out: Out,
    data: Out,
    bss: Out,
    rodata: Out,
    globals: HashMap<String, Var>,
    fns: HashMap<String, FnInfo>,
    structs: HashMap<String, StructInfo>,
    /// enum name -> (underlying type, variants)
    enums: HashMap<String, (Ty, Vec<(String, i64)>)>,
    vectors: Vec<(VecKey, String, usize)>,
    strings: HashMap<Vec<u8>, String>,
    nlabel: usize,
    // per function
    fn_name: String,
    scopes: Vec<Scope>,
    busy: [Option<String>; 12],
    saved: BTreeSet<usize>,
    depth: i64,
    nslots: i64,
    loops: Vec<(String, String)>,
    ret_label: String,
    naked: bool,
    is_isr: bool,
    ret2: bool,
    last_line: Option<usize>,
    // flags
    want_flags: bool,
    flags: Option<FlagSrc>,
}

pub fn generate(items: &[Item], src: &Source, plat: Platform) -> R<String> {
    let mut g = Gen {
        t: for_platform(plat),
        plat,
        tables: Vec::new(),
        links: Vec::new(),
        src,
        out: Vec::new(),
        data: Vec::new(),
        bss: Vec::new(),
        rodata: Vec::new(),
        globals: HashMap::new(),
        fns: HashMap::new(),
        structs: HashMap::new(),
        enums: HashMap::new(),
        vectors: Vec::new(),
        strings: HashMap::new(),
        nlabel: 0,
        fn_name: String::new(),
        scopes: Vec::new(),
        busy: Default::default(),
        saved: BTreeSet::new(),
        depth: 0,
        nslots: 0,
        loops: Vec::new(),
        ret_label: String::new(),
        naked: false,
        is_isr: false,
        ret2: false,
        last_line: None,
        want_flags: false,
        flags: None,
    };
    g.program(items)
}

fn is_reserved(name: &str) -> bool {
    KEYWORDS.contains(&name)
        || FLAGS.contains(&name)
        || INTRINSICS.contains(&name)
        || Ty::from_name(name).is_some()
        || vreg_index(name).is_some()
        || for_arch(Arch::X86_64).is_phys(name)
        || for_arch(Arch::Aarch64).is_phys(name)
}

fn truncate(v: i64, t: &Ty) -> i64 {
    if !t.is_scalar() {
        return v;
    }
    let w = t.width();
    match (w.bytes, w.signed) {
        (1, false) => v as u8 as i64,
        (2, false) => v as u16 as i64,
        (4, false) => v as u32 as i64,
        (1, true) => v as i8 as i64,
        (2, true) => v as i16 as i64,
        (4, true) => v as i32 as i64,
        _ => v,
    }
}

fn arith(op: BinOp) -> Op {
    match op {
        BinOp::Add => Op::Add,
        BinOp::Sub => Op::Sub,
        BinOp::Mul => Op::Mul,
        BinOp::Div => Op::Div,
        BinOp::Rem => Op::Rem,
        BinOp::And => Op::And,
        BinOp::Or => Op::Or,
        BinOp::Xor => Op::Xor,
        BinOp::Shl => Op::Shl,
        BinOp::Shr => Op::Shr,
        _ => unreachable!("not an arithmetic op: {op:?}"),
    }
}

fn cmp_cc(op: BinOp) -> Cc {
    match op {
        BinOp::Eq => Cc::Eq,
        BinOp::Ne => Cc::Ne,
        BinOp::Lt => Cc::Lt,
        BinOp::Le => Cc::Le,
        BinOp::Gt => Cc::Gt,
        BinOp::Ge => Cc::Ge,
        _ => unreachable!(),
    }
}

fn bin(op: BinOp, a: Expr, b: Expr, line: usize) -> Expr {
    Expr::new(ExprKind::Binary(op, Box::new(a), Box::new(b)), line)
}

fn round_up(v: u64, a: u64) -> u64 {
    v.div_ceil(a.max(1)) * a.max(1)
}

/// Does a condition read the CPU flags (`carry`, `zero`, ...)?
fn uses_flags(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Name(n) => FLAGS.contains(&n.as_str()),
        ExprKind::Unary(_, x) => uses_flags(x),
        ExprKind::Binary(_, a, b) => uses_flags(a) || uses_flags(b),
        _ => false,
    }
}

fn stmt_uses_flags(s: &Stmt) -> bool {
    matches!(&s.kind, StmtKind::If { cond, .. } if uses_flags(cond))
}

impl<'a> Gen<'a> {
    // ------------------------------------------------------------ helpers

    fn label(&mut self, what: &str) -> String {
        self.nlabel += 1;
        format!(".L{}_{}{}", self.fn_name, what, self.nlabel)
    }
    fn place(&mut self, l: &str) {
        self.out.push(format!("{l}:"));
    }
    fn comment(&mut self, text: impl AsRef<str>) {
        let c = self.t.comment();
        ins(&mut self.out, format!("{c} {}", text.as_ref()));
    }
    fn note(&mut self, line: usize) {
        if self.last_line == Some(line) {
            return;
        }
        self.last_line = Some(line);
        let c = self.t.comment();
        self.out.push(format!("                                        {c} {} | {}", self.src.loc(line), self.src.line_text(line)));
    }
    fn push(&mut self, r: &str) {
        self.t.push(&mut self.out, r);
        self.depth += self.t.push_size();
    }
    fn pop(&mut self, r: &str) {
        self.t.pop(&mut self.out, r);
        self.depth -= self.t.push_size();
    }
    fn string(&mut self, s: &[u8]) -> String {
        if let Some(l) = self.strings.get(s) {
            return l.clone();
        }
        let l = format!(".Lstr{}", self.strings.len());
        let c = self.t.comment();
        let shown: String = s.iter().flat_map(|&b| std::ascii::escape_default(b)).map(|b| b as char).collect();
        self.rodata.push(format!("{l}:                                  {c} \"{shown}\""));
        let bytes: Vec<String> = s.iter().chain(&[0u8]).map(|b| b.to_string()).collect();
        for chunk in bytes.chunks(16) {
            ins(&mut self.rodata, format!(".byte {}", chunk.join(", ")));
        }
        self.strings.insert(s.to_vec(), l.clone());
        l
    }

    fn lookup_opt(&self, name: &str) -> Option<Var> {
        for s in self.scopes.iter().rev() {
            if let Some(v) = s.vars.get(name) {
                return Some(v.clone());
            }
        }
        if let Some(v) = self.globals.get(name) {
            return Some(v.clone());
        }
        if let Some(i) = vreg_index(name) {
            return Some(Var { loc: Loc::VReg(i), ty: Ty::U64 });
        }
        if name == "sp" {
            return Some(Var { loc: Loc::Phys(self.t.sp().into()), ty: Ty::U64 });
        }
        None
    }
    fn lookup(&self, name: &str, line: usize) -> R<Var> {
        if let Some(v) = self.lookup_opt(name) {
            return Ok(v);
        }
        if FLAGS.contains(&name) {
            return err(line, format!("`{name}` is a CPU flag; it can only be tested in an `if` right after cmp/test/+=/-=/&="));
        }
        if self.structs.contains_key(name) {
            return err(line, format!("`{name}` is a struct type; use sizeof({name}) or {name}.field (an offset)"));
        }
        err(line, format!("unknown name `{name}`"))
    }
    fn phys(&self, r: &str, line: usize) -> R<String> {
        if self.t.is_phys(r) {
            Ok(r.to_string())
        } else {
            let other = match self.t.arch() {
                Arch::X86_64 => "arm",
                Arch::Aarch64 => "x86",
            };
            err(line, format!(
                "`@{r}` is not a {} register (if it is an {other} register, put this code inside #[{other}] {{ }})",
                self.t.arch().short()
            ))
        }
    }
    /// Remember that a callee-saved register was written, so the prologue saves it.
    fn mark_write(&mut self, reg: &str) {
        if self.naked {
            return;
        }
        for i in 6..12 {
            if self.t.vreg(i) == reg {
                self.saved.insert(i);
            }
        }
    }

    /// The register a variable/expression lives in, if any (no code emitted).
    fn reg_of(&self, e: &Expr) -> Option<String> {
        match &e.kind {
            ExprKind::Name(n) => match self.lookup_opt(n)?.loc {
                Loc::VReg(i) => Some(self.t.vreg(i).into()),
                Loc::Phys(r) => Some(r),
                _ => None,
            },
            ExprKind::Phys(r) if self.t.is_phys(r) => Some(r.clone()),
            _ => None,
        }
    }

    // ------------------------------------------------------------ types

    /// Resolve enum names to their underlying integer type.
    fn rt(&self, t: &Ty) -> Ty {
        match t {
            Ty::Struct(n) => match self.enums.get(n) {
                Some((u, _)) => u.clone(),
                None => t.clone(),
            },
            Ty::Ptr(i) => Ty::Ptr(Box::new(self.rt(i))),
            Ty::Array(i, n) => Ty::Array(Box::new(self.rt(i)), *n),
            t => t.clone(),
        }
    }

    fn size_of(&self, t: &Ty, line: usize) -> R<u64> {
        let t = &self.rt(t);
        Ok(match t {
            Ty::Array(e, n) => self.size_of(e, line)? * n,
            Ty::Struct(s) => match self.structs.get(s) {
                Some(i) => i.size,
                None => return err(line, format!("unknown struct `{s}` (structs must be declared before use)")),
            },
            t => t.width().bytes as u64,
        })
    }
    fn align_of(&self, t: &Ty) -> u64 {
        match &self.rt(t) {
            Ty::Array(e, _) => self.align_of(e),
            Ty::Struct(s) => self.structs.get(s).map_or(8, |i| i.align),
            t => t.width().bytes as u64,
        }
    }
    fn field(&self, s: &str, f: &str, line: usize) -> R<(u64, Ty)> {
        let Some(info) = self.structs.get(s) else {
            return err(line, format!("unknown struct `{s}`"));
        };
        match info.fields.iter().find(|(n, _, _)| n == f) {
            Some((_, off, t)) => Ok((*off, t.clone())),
            None => {
                let names: Vec<&str> = info.fields.iter().map(|(n, _, _)| n.as_str()).collect();
                err(line, format!("struct `{s}` has no field `{f}` (fields: {})", names.join(", ")))
            }
        }
    }

    /// For `base.field`: an expression for the struct's address, and its name.
    fn struct_ptr(&self, base: &Expr) -> R<(Expr, String)> {
        match self.type_of(base) {
            Some(Ty::Ptr(t)) => match *t {
                Ty::Struct(s) => Ok((base.clone(), s)),
                t => err(base.line, format!("`.field` needs a struct or *struct, but this is *{t}")),
            },
            Some(Ty::Struct(s)) => Ok((Expr::new(ExprKind::AddrOf(Box::new(base.clone())), base.line), s)),
            Some(t) => err(base.line, format!("`.field` needs a struct or *struct, but this is {t}")),
            None => err(base.line, "`.field` needs a struct or *struct, but this is a plain number"),
        }
    }

    /// `x.f` -> `T[addr + off]`, or for array/struct fields their address.
    fn lower_field(&self, e: &Expr) -> R<Expr> {
        let ExprKind::Field(base, f) = &e.kind else { unreachable!() };
        let line = e.line;
        // `Color.Red` -> the variant's value; `Point.y` -> the byte offset of y
        if let ExprKind::Name(n) = &base.kind {
            if let (None, Some((ty, vars))) = (self.lookup_opt(n), self.enums.get(n)) {
                let Some((_, v)) = vars.iter().find(|(name, _)| name == f) else {
                    let names: Vec<&str> = vars.iter().map(|(n, _)| n.as_str()).collect();
                    return err(line, format!("enum `{n}` has no variant `{f}` (variants: {})", names.join(", ")));
                };
                let int = Expr::new(ExprKind::Int(*v as u64), line);
                return Ok(Expr::new(ExprKind::Cast(Box::new(int), ty.clone()), line));
            }
            if self.lookup_opt(n).is_none() && self.structs.contains_key(n) {
                let (off, _) = self.field(n, f, line)?;
                return Ok(Expr::new(ExprKind::Int(off), line));
            }
        }
        let (p, s) = self.struct_ptr(base)?;
        let (off, fty) = self.field(&s, f, line)?;
        let addr = if off == 0 { p } else { bin(BinOp::Add, p, Expr::new(ExprKind::Int(off), line), line) };
        Ok(if fty.is_scalar() {
            Expr::new(ExprKind::Mem(Some(fty), Box::new(addr)), line)
        } else {
            let elem = match fty {
                Ty::Array(t, _) => *t,
                t => t,
            };
            Expr::new(ExprKind::Cast(Box::new(addr), Ty::Ptr(Box::new(elem))), line)
        })
    }

    fn const_eval(&self, e: &Expr) -> Option<i64> {
        use BinOp::*;
        Some(match &e.kind {
            ExprKind::Int(v) => *v as i64,
            ExprKind::SizeOf(t) => self.size_of(t, e.line).ok()? as i64,
            ExprKind::Field(..) => return self.const_eval(&self.lower_field(e).ok()?),
            ExprKind::Name(n) => match self.lookup_opt(n)?.loc {
                Loc::Const(v) => v,
                _ => return None,
            },
            ExprKind::Unary(op, x) => {
                let v = self.const_eval(x)?;
                match op {
                    UnOp::Neg => v.wrapping_neg(),
                    UnOp::Not => !v,
                    UnOp::LNot => (v == 0) as i64,
                }
            }
            ExprKind::Binary(op, a, b) => {
                let (x, y) = (self.const_eval(a)?, self.const_eval(b)?);
                let s = self.signed(a) || self.signed(b);
                let (ux, uy) = (x as u64, y as u64);
                match op {
                    Add => x.wrapping_add(y),
                    Sub => x.wrapping_sub(y),
                    Mul => x.wrapping_mul(y),
                    Div if y == 0 => return None,
                    Rem if y == 0 => return None,
                    Div if s => x.wrapping_div(y),
                    Div => (ux / uy) as i64,
                    Rem if s => x.wrapping_rem(y),
                    Rem => (ux % uy) as i64,
                    And => x & y,
                    Or => x | y,
                    Xor => x ^ y,
                    Shl => x.wrapping_shl((y & 63) as u32),
                    Shr if self.signed(a) => x >> (y & 63),
                    Shr => (ux >> (y & 63)) as i64,
                    Eq => (x == y) as i64,
                    Ne => (x != y) as i64,
                    Lt if s => (x < y) as i64,
                    Le if s => (x <= y) as i64,
                    Gt if s => (x > y) as i64,
                    Ge if s => (x >= y) as i64,
                    Lt => (ux < uy) as i64,
                    Le => (ux <= uy) as i64,
                    Gt => (ux > uy) as i64,
                    Ge => (ux >= uy) as i64,
                    LAnd => (x != 0 && y != 0) as i64,
                    LOr => (x != 0 || y != 0) as i64,
                }
            }
            ExprKind::Cast(x, t) => truncate(self.const_eval(x)?, &self.rt(t)),
            ExprKind::Bits(x, lo, hi) => {
                let (lo, w) = self.bit_range(lo, hi, e.line).ok()?;
                let v = self.const_eval(x)? as u64 >> lo;
                (if w >= 64 { v } else { v & ((1u64 << w) - 1) }) as i64
            }
            _ => return None,
        })
    }

    /// Static type of an expression; None = untyped integer literal.
    fn type_of(&self, e: &Expr) -> Option<Ty> {
        match &e.kind {
            ExprKind::Int(_) | ExprKind::SizeOf(_) => None,
            ExprKind::Str(_) => Some(Ty::Ptr(Box::new(Ty::U8))),
            ExprKind::Name(n) => {
                let v = self.lookup_opt(n)?;
                match (&v.loc, v.ty) {
                    (Loc::Const(_), Ty::U64) => None, // untyped const behaves like a literal
                    (_, Ty::Array(t, _)) => Some(Ty::Ptr(t)),
                    (_, t) => Some(t),
                }
            }
            ExprKind::Phys(_) => Some(Ty::U64),
            ExprKind::Mem(w, a) => w.as_ref().map(|t| self.rt(t)).or_else(|| match self.type_of(a) {
                Some(Ty::Ptr(t)) => Some(*t),
                _ => None,
            }),
            ExprKind::Field(..) => self.type_of(&self.lower_field(e).ok()?),
            ExprKind::Unary(UnOp::LNot, _) => Some(Ty::U64),
            ExprKind::Unary(_, x) => self.type_of(x),
            ExprKind::Binary(op, a, b) => {
                if op.is_cmp() || op.is_logic() {
                    return Some(Ty::U64);
                }
                let (ta, tb) = (self.type_of(a), self.type_of(b));
                match (&ta, &tb) {
                    (Some(Ty::Ptr(_)), _) => ta,
                    (_, Some(Ty::Ptr(_))) if *op == BinOp::Add => tb,
                    _ if matches!(op, BinOp::Shl | BinOp::Shr) => ta,
                    _ => ta.or(tb),
                }
            }
            ExprKind::Cast(_, t) => Some(self.rt(t)),
            ExprKind::Bits(..) => Some(Ty::U64),
            ExprKind::InAcc => None,
            ExprKind::Call(n, _) => self.fns.get(n).and_then(|f| f.ret.clone()).or(Some(Ty::U64)),
            ExprKind::CallPtr(..) => Some(Ty::U64),
            ExprKind::AddrOf(x) => {
                let inner = match &x.kind {
                    ExprKind::Name(n) => self.lookup_opt(n).map(|v| v.ty).unwrap_or(Ty::U8),
                    ExprKind::Field(..) => match self.lower_field(x).ok()?.kind {
                        ExprKind::Mem(Some(t), _) => t,
                        ExprKind::Cast(_, Ty::Ptr(t)) => *t,
                        _ => Ty::U8,
                    },
                    ExprKind::Mem(..) => self.type_of(x).unwrap_or(Ty::U8),
                    _ => Ty::U8,
                };
                Some(Ty::Ptr(Box::new(match inner {
                    Ty::Array(t, _) => *t,
                    t => t,
                })))
            }
        }
    }
    fn signed(&self, e: &Expr) -> bool {
        self.type_of(e).map(|t| t.is_scalar() && t.is_signed()).unwrap_or(false)
    }

    fn mem_width(&self, w: &Option<Ty>, addr: &Expr, line: usize) -> R<Width> {
        if let Some(t) = w {
            return Ok(self.rt(t).width());
        }
        match self.type_of(addr) {
            Some(Ty::Ptr(t)) if t.is_scalar() => Ok(t.width()),
            Some(Ty::Ptr(t)) => err(line, format!("[p] on a *{t} reads a whole {t}; read a field instead (p.field)")),
            _ => err(line, "can't tell how many bytes to access here: write u8[...], u16[...], u32[...] or u64[...], or use a typed pointer like *u8"),
        }
    }

    // --------------------------------------------------------- program

    fn program(&mut self, items: &[Item]) -> R<String> {
        // pass 0: function signatures and vectors (usable before their definition)
        for it in items {
            match it {
                Item::Fn(f) => {
                    self.declare(&f.name, f.line)?;
                    if f.params.len() > 6 {
                        return err(f.line, "at most 6 parameters (they travel in r0..r5)");
                    }
                    self.fns.insert(
                        f.name.clone(),
                        FnInfo { nparams: f.params.len(), ret: f.ret.clone(), ret2: f.ret2.clone(), isr: f.isr, extern_: f.extern_ },
                    );
                    self.globals.insert(f.name.clone(), Var { loc: Loc::Func(f.name.clone()), ty: Ty::U64 });
                }
                Item::Vectors { entries } => {
                    for (k, h, l) in entries {
                        let dup = self.vectors.iter().any(|(k2, _, _)| format!("{k:?}") == format!("{k2:?}"));
                        if dup {
                            return err(*l, "this vector is already assigned (vectors blocks are merged)");
                        }
                        self.vectors.push((k.clone(), h.clone(), *l));
                    }
                }
                _ => {}
            }
        }
        // pass 1: types, constants and statics — in source order (declare before use)
        for it in items {
            match it {
                Item::Struct { name, fields, line } => self.declare_struct(name, fields, *line)?,
                Item::Enum { name, ty, variants, line } => self.declare_enum(name, ty.as_ref(), variants, *line)?,
                Item::Link { args, line } => {
                    if self.t.os() == Os::Bare {
                        return err(*line, "`link` needs an OS target (--target arm-macos, x86-linux or arm-linux): bare-metal programs link nothing");
                    }
                    // `{ore}` stands for the Ore installation (where std/ lives),
                    // so libraries can ship next to the compiler: "-L{ore}/oredb/target/release"
                    // A `-L{ore}/…` folder that doesn't exist is dropped, so a
                    // library can list both its source-tree and release paths.
                    let home = crate::ore_home();
                    let args: Vec<String> = args
                        .iter()
                        .map(|a| a.replace("{ore}", &home.to_string_lossy()))
                        .filter(|a| !(a.starts_with("-L") && !std::path::Path::new(&a[2..]).is_dir()))
                        .collect();
                    if !self.links.contains(&args) {
                        self.links.push(args);
                    }
                }
                Item::StaticAssert { cond, msg, line } => match self.const_eval(cond) {
                    Some(0) => return err(*line, format!("static_assert failed: {msg}")),
                    Some(_) => {}
                    None => return err(*line, "static_assert needs a compile-time constant condition"),
                },
                Item::Const { name, ty, value, line } => {
                    self.declare(name, *line)?;
                    let Some(v) = self.const_eval(value) else {
                        return err(*line, format!("`{name}` must be a compile-time constant"));
                    };
                    let ty = self.rt(&ty.clone().unwrap_or(Ty::U64));
                    let v = truncate(v, &ty);
                    self.globals.insert(name.clone(), Var { loc: Loc::Const(v), ty });
                }
                Item::Static { name, ty, init, extern_, line } => {
                    self.declare(name, *line)?;
                    let ty = &self.rt(ty);
                    self.size_of(ty, *line)?;
                    self.globals.insert(name.clone(), Var { loc: Loc::Static(name.clone()), ty: ty.clone() });
                    if *extern_ {
                        // the symbol lives elsewhere (boot stub, linker script); nothing to emit
                        continue;
                    }
                    self.emit_static(name, ty, init.as_ref(), *line)?;
                }
                _ => {}
            }
        }
        // pass 2: code
        for it in items {
            if let Item::Fn(f) = it {
                if f.isr && self.t.os() != Os::Bare {
                    return err(f.line, "interrupt handlers need bare metal: a user-mode process never sees interrupts (--target x86 / arm)");
                }
                if !f.extern_ {
                    self.func(f)?;
                }
            }
        }
        if !self.vectors.is_empty() && self.t.os() != Os::Bare {
            return err(self.vectors[0].2, "`vectors` needs bare metal: the OS owns the interrupt table");
        }
        if self.t.os() == Os::MacOs && self.fns.contains_key("main") {
            // the C runtime looks for `_main`
            let c = self.t.comment();
            self.out.push(String::new());
            self.out.push(format!("{c} macOS starts the program at `_main`"));
            self.out.push("    .globl _main".into());
            self.out.push("    .balign 4".into());
            self.out.push("_main:".into());
            ins(&mut self.out, "b main");
        }
        if self.t.os() == Os::Linux && self.fns.contains_key("main") {
            // the C runtime (crt1.o) calls `main` after setting up libc
            let c = self.t.comment();
            self.out.push(String::new());
            self.out.push(format!("{c} Linux: libc's start code calls `main`"));
            self.out.push("    .globl main".into());
        }
        if !self.vectors.is_empty() {
            for (_, h, l) in &self.vectors {
                match self.fns.get(h) {
                    Some(f) if f.isr => {}
                    Some(_) => return err(*l, format!("`{h}` is a normal fn; vector handlers must be declared with `isr`")),
                    None => return err(*l, format!("unknown isr `{h}`")),
                }
            }
            let entries: Vec<(VecKey, String)> = self.vectors.iter().map(|(k, h, _)| (k.clone(), h.clone())).collect();
            let line = self.vectors[0].2;
            self.t.vectors(&mut self.out, &mut self.data, &entries).map_err(|m| CompileError { line, msg: m })?;
        }

        let c = self.t.comment();
        let mut s = String::new();
        s += &format!("{c} Generated by orec for {} — every Ore line is shown as a comment\n", self.plat.short());
        if !self.t.header().is_empty() {
            s += self.t.header();
            s += "\n";
        }
        if self.t.os() == Os::Linux {
            // the stack is not executable
            s += "    .section .note.GNU-stack,\"\",%progbits\n";
        }
        for l in &self.links {
            if self.t.os() == Os::Linux {
                // ELF has no autolinking: orec passes these to the linker itself
                s += &format!("{c} link: {}\n", l.join("\x1f"));
                continue;
            }
            // Mach-O autolinking: the linker reads these from the object file
            let quoted: Vec<String> = l.iter().map(|a| format!("\"{a}\"")).collect();
            s += &format!("    .linker_option {}\n", quoted.join(", "));
        }
        s += "\n    .text\n";
        for l in &self.out {
            s += l;
            s += "\n";
        }
        let sections = [
            (self.t.section(Section::Data), &self.data),
            (self.t.section(Section::Bss), &self.bss),
            (self.t.section(Section::Rodata), &self.rodata),
            (self.t.section(Section::Tables), &self.tables),
        ];
        for (sec, lines) in sections {
            if !lines.is_empty() {
                s += "\n    ";
                s += sec;
                s += "\n";
                for l in lines {
                    s += l;
                    s += "\n";
                }
            }
        }
        Ok(s)
    }

    fn declare(&self, name: &str, line: usize) -> R<()> {
        if is_reserved(name) {
            return err(line, format!("`{name}` is a reserved name (keyword, flag, intrinsic, type or register)"));
        }
        if self.globals.contains_key(name) || self.structs.contains_key(name) || self.enums.contains_key(name) {
            return err(line, format!("`{name}` is defined twice (note: importing the same file twice pastes it twice)"));
        }
        Ok(())
    }

    fn declare_enum(&mut self, name: &str, ty: Option<&Ty>, variants: &[(String, Option<Expr>)], line: usize) -> R<()> {
        self.declare(name, line)?;
        let ty = ty.cloned().unwrap_or(Ty::U64);
        if !ty.is_scalar() || matches!(ty, Ty::Ptr(_)) {
            return err(line, "an enum's type must be an integer type (u8 .. i64)");
        }
        let mut out: Vec<(String, i64)> = Vec::new();
        let mut next = 0i64;
        for (v, val) in variants {
            if out.iter().any(|(n, _)| n == v) {
                return err(line, format!("variant `{v}` appears twice in `{name}`"));
            }
            if let Some(e) = val {
                next = self.const_eval(e).map_or_else(|| err(line, format!("`{name}.{v}` must be a constant")), Ok)?;
            }
            if truncate(next, &ty) != next {
                return err(line, format!("`{name}.{v}` = {next} doesn't fit in {ty}"));
            }
            out.push((v.clone(), next));
            next = next.wrapping_add(1);
        }
        self.enums.insert(name.to_string(), (ty, out));
        Ok(())
    }

    fn declare_struct(&mut self, name: &str, fields: &[Field], line: usize) -> R<()> {
        self.declare(name, line)?;
        let mut out = Vec::new();
        let (mut cur, mut end, mut align) = (0u64, 0u64, 1u64);
        for f in fields {
            if out.iter().any(|(n, _, _): &(String, u64, Ty)| *n == f.name) {
                return err(line, format!("field `{}` appears twice in `{name}`", f.name));
            }
            let fty = self.rt(&f.ty);
            let size = self.size_of(&fty, line)?;
            let a = self.align_of(&fty);
            let off = match f.at {
                Some(at) => at,
                None => round_up(cur, a),
            };
            cur = off + size;
            end = end.max(cur);
            align = align.max(a);
            out.push((f.name.clone(), off, fty));
        }
        self.structs.insert(name.to_string(), StructInfo { size: round_up(end, align), align, fields: out });
        Ok(())
    }

    fn emit_static(&mut self, name: &str, ty: &Ty, init: Option<&Init>, line: usize) -> R<()> {
        let c = self.t.comment();
        let size = self.size_of(ty, line)?;
        let align = self.align_of(ty).max(if size >= 8 { 8 } else { 1 });
        let (elem, count) = match ty {
            Ty::Array(t, n) if t.is_scalar() => ((**t).clone(), *n),
            t if t.is_scalar() => (t.clone(), 1),
            _ if init.is_none() => (Ty::U8, size),
            _ => return err(line, "only scalar statics and arrays of scalars can have initializers"),
        };
        let esize = elem.width().bytes;
        let dir = match esize {
            1 => ".byte",
            2 => ".short",
            4 => ".long",
            _ => ".quad",
        };
        // a constant, a string (-> its address) or a function name (-> its address)
        let value = |g: &mut Gen, e: &Expr| -> R<String> {
            if let ExprKind::Str(s) = &e.kind {
                if esize != 8 {
                    return err(line, "a string literal's address needs an 8-byte slot (*u8)");
                }
                return Ok(g.string(s));
            }
            if let ExprKind::Name(n) = &e.kind {
                if g.fns.contains_key(n) {
                    if esize != 8 {
                        return err(line, "a function address needs an 8-byte slot (u64)");
                    }
                    return Ok(n.clone());
                }
            }
            match g.const_eval(e) {
                Some(v) => Ok(truncate(v, &elem).to_string()),
                None => err(line, "static initializers must be constants, strings or function names"),
            }
        };
        let values: Vec<String> = match init {
            None => {
                self.bss.push(format!("    .balign {align}"));
                self.bss.push(format!("{name}:                                  {c} static {name}: {ty} ({size} bytes)"));
                ins(&mut self.bss, format!(".zero {size}"));
                return Ok(());
            }
            Some(Init::Expr(e)) => {
                if count != 1 {
                    return err(line, "initialize arrays with a list: [1, 2, 3]");
                }
                vec![value(self, e)?]
            }
            Some(Init::List(l)) => {
                if count == 1 && !matches!(ty, Ty::Array(..)) {
                    return err(line, "a [..] list initializes an array static");
                }
                if l.len() as u64 > count {
                    return err(line, format!("{} values for an array of {count}", l.len()));
                }
                l.iter().map(|e| value(self, e)).collect::<R<Vec<_>>>()?
            }
        };
        self.data.push(format!("    .balign {align}"));
        self.data.push(format!("{name}:                                  {c} static {name}: {ty}"));
        for chunk in values.chunks(16) {
            ins(&mut self.data, format!("{dir} {}", chunk.join(", ")));
        }
        let rest = (count - values.len() as u64) * esize as u64;
        if rest > 0 {
            ins(&mut self.data, format!(".zero {rest}"));
        }
        Ok(())
    }

    // -------------------------------------------------------- functions

    fn func(&mut self, f: &FnDef) -> R<()> {
        self.fn_name = f.name.clone();
        self.scopes = vec![Scope::default()];
        self.busy = Default::default();
        self.saved.clear();
        self.depth = 0;
        self.nslots = 0;
        self.loops.clear();
        self.ret_label = format!(".L{}_return", f.name);
        self.naked = f.naked;
        self.is_isr = f.isr;
        self.ret2 = f.ret2.is_some();
        self.last_line = None;
        self.flags = None;

        let has_err = f.isr && f.params.len() == 1;
        if f.isr {
            if f.ret.is_some() {
                return err(f.line, "an isr returns with iretq/eret, so it can't return a value");
            }
            if f.params.len() > 1 {
                return err(f.line, "an isr takes no parameters, or one: the CPU-pushed error code (x86 exceptions 8, 10-14, 17)");
            }
        }

        let outer = std::mem::take(&mut self.out);
        let mut param_notes = Vec::new();
        for (i, (p, ty)) in f.params.iter().enumerate() {
            if is_reserved(p) {
                return err(f.line, format!("`{p}` is a reserved name"));
            }
            self.busy[i] = Some(p.clone());
            let ty = self.rt(ty);
            let sc = self.scopes.last_mut().unwrap();
            sc.vars.insert(p.clone(), Var { loc: Loc::VReg(i), ty: ty.clone() });
            param_notes.push(format!("{p}: {ty} in r{i} ({})", self.t.vreg(i)));
        }
        self.block_stmts(&f.body)?;
        let body = std::mem::replace(&mut self.out, outer);

        let c = self.t.comment();
        let saved: Vec<&str> = self.saved.iter().map(|&i| self.t.vreg(i)).collect();
        let frame = (self.nslots * 8 + 15) / 16 * 16;
        let kind = if f.isr { "isr " } else if f.naked { "naked fn " } else { "fn " };
        self.out.push(String::new());
        self.out.push(format!("{c} ---- {kind}{} ----", f.name));
        if !param_notes.is_empty() {
            self.out.push(format!("{c} params: {}", param_notes.join(", ")));
        }
        if f.isr {
            self.out.push(format!("{c} interrupt handler: saves all scratch registers, returns with an interrupt-return"));
        }
        if !f.naked {
            let s = if saved.is_empty() { "none".to_string() } else { saved.join(" ") };
            self.out.push(format!("{c} callee-saved regs written (saved/restored): {s}; stack frame: {frame} bytes"));
        }
        self.out.push(format!("    .global {}", f.name));
        self.out.push("    .balign 4".into());
        self.out.push(format!("{}:", f.name));
        if f.isr {
            self.t.isr_entry(&mut self.out, has_err).map_err(|m| CompileError { line: f.line, msg: m })?;
        }
        if !f.naked {
            self.t.prologue(&mut self.out, &saved, frame);
        }
        self.out.extend(body);
        if !f.naked {
            let l = self.ret_label.clone();
            self.place(&l);
            self.t.epilogue(&mut self.out, &saved, frame);
            if f.isr {
                self.t.isr_exit(&mut self.out, has_err);
            } else {
                self.t.ret(&mut self.out);
            }
        }
        Ok(())
    }

    // ------------------------------------------------------- statements

    fn block_stmts(&mut self, stmts: &[Stmt]) -> R<()> {
        for (i, s) in stmts.iter().enumerate() {
            self.want_flags = stmts.get(i + 1).is_some_and(stmt_uses_flags);
            self.stmt(s)?;
        }
        Ok(())
    }

    fn block(&mut self, stmts: &[Stmt]) -> R<()> {
        self.scopes.push(Scope::default());
        self.block_stmts(stmts)?;
        let sc = self.scopes.pop().unwrap();
        for r in sc.owned {
            self.busy[r] = None;
        }
        Ok(())
    }

    fn declare_local(&mut self, name: &str, var: Var, owned: Option<usize>) {
        let sc = self.scopes.last_mut().unwrap();
        sc.vars.insert(name.to_string(), var);
        if let Some(r) = owned {
            sc.owned.push(r);
            self.busy[r] = Some(name.to_string());
        }
    }

    /// Allocate a register for a `reg` variable.
    fn alloc_reg(&mut self, name: &str, pin: Option<&Pin>, line: usize) -> R<(Loc, Option<usize>)> {
        match pin {
            Some(Pin::V(n)) => {
                if let Some(other) = &self.busy[*n] {
                    return err(line, format!("r{n} already holds `{other}`"));
                }
                if *n >= 6 && !self.naked {
                    self.saved.insert(*n);
                }
                Ok((Loc::VReg(*n), Some(*n)))
            }
            Some(Pin::P(r)) => {
                let r = self.phys(r, line)?;
                self.mark_write(&r);
                Ok((Loc::Phys(r), None))
            }
            None => {
                let Some(i) = (6..12).find(|&i| self.busy[i].is_none()) else {
                    if name.starts_with('#') {
                        return err(line, "no free callee-saved register for the repeat counter (r6..r11 are all in use); wrap some `reg`s in a { } block to free them");
                    }
                    return err(line, format!(
                        "no free callee-saved register for `{name}` (r6..r11 are all in use); use `let` (stack) or pin it: reg {name} in r0"
                    ));
                };
                if !self.naked {
                    self.saved.insert(i);
                }
                Ok((Loc::VReg(i), Some(i)))
            }
        }
    }

    fn stmt(&mut self, s: &Stmt) -> R<()> {
        let line = s.line;
        // flags survive exactly one statement: from the setter into the `if` after it
        let incoming = self.flags.take();
        let want_flags = std::mem::replace(&mut self.want_flags, false);
        if !matches!(s.kind, StmtKind::Block(_)) {
            self.note(line);
        }
        match &s.kind {
            StmtKind::Reg { name, ty, pin, init } => {
                if is_reserved(name) {
                    return err(line, format!("`{name}` is a reserved name"));
                }
                let ty = self.rt(&ty.clone().unwrap_or(Ty::U64));
                if !ty.is_scalar() {
                    return err(line, "arrays and structs can't live in a register; use `let` or `static`");
                }
                let (loc, owned) = self.alloc_reg(name, pin.as_ref(), line)?;
                let where_ = match &loc {
                    Loc::VReg(i) => format!("r{i} = {}", self.t.vreg(*i)),
                    Loc::Phys(r) => r.clone(),
                    _ => unreachable!(),
                };
                self.comment(format!("reg {name}: {ty} -> {where_}"));
                self.declare_local(name, Var { loc, ty }, owned);
                if let Some(e) = init {
                    let target = Expr::new(ExprKind::Name(name.clone()), line);
                    self.assign(&target, e)?;
                }
            }
            StmtKind::Let { name, ty, init } => {
                if self.naked {
                    return err(line, "`let` needs a stack frame, and naked functions have none; use `reg`");
                }
                if is_reserved(name) {
                    return err(line, format!("`{name}` is a reserved name"));
                }
                let ty = self.rt(&ty.clone().unwrap_or(Ty::U64));
                let size = self.size_of(&ty, line)?;
                let off = self.nslots * 8;
                self.nslots += size.div_ceil(8).max(1) as i64;
                self.comment(format!("let {name}: {ty} -> [sp + {off}] ({size} bytes)"));
                self.declare_local(name, Var { loc: Loc::Stack(off), ty: ty.clone() }, None);
                if let Some(e) = init {
                    if !ty.is_scalar() {
                        return err(line, "arrays and structs can't be initialized in one go; set their elements or fields");
                    }
                    let target = Expr::new(ExprKind::Name(name.clone()), line);
                    self.assign(&target, e)?;
                }
            }
            StmtKind::Assign { target, op, value } => match op {
                None => self.assign(target, value)?,
                Some(op) if want_flags => self.flag_assign(target, *op, value, line)?,
                Some(op) => {
                    // fast path: `reg x += 5;` -> one instruction
                    let fast = matches!(op, BinOp::Add | BinOp::Sub | BinOp::And | BinOp::Or | BinOp::Xor | BinOp::Shl | BinOp::Shr | BinOp::Mul);
                    if let (true, Some(r), Some(v)) = (fast, self.reg_of(target), self.const_eval(value)) {
                        let ty = self.type_of(target).unwrap_or(Ty::U64);
                        self.mark_write(&r);
                        self.t.binop(&mut self.out, arith(*op), &r, &Opnd::I(v), ty.is_signed());
                        if ty.width().bytes < 8 {
                            self.t.extend(&mut self.out, &r, ty.width());
                        }
                    } else {
                        let combined = bin(*op, target.clone(), value.clone(), line);
                        self.assign(target, &combined)?;
                    }
                }
            },
            StmtKind::Cmp(a, b) | StmtKind::Test(a, b) => {
                let is_cmp = matches!(s.kind, StmtKind::Cmp(..));
                let lhs = self.lhs_reg(a, b)?;
                let rhs = self.operand(b)?;
                if is_cmp {
                    self.t.cmp(&mut self.out, &lhs, &rhs);
                } else {
                    self.t.test(&mut self.out, &lhs, &rhs);
                }
                self.flags = Some(if is_cmp { FlagSrc::Sub } else { FlagSrc::Logic });
            }
            StmtKind::Expr(e) => self.gen(e)?,
            // `if cond { break; }` / `if cond { continue; }` -> one conditional jump
            StmtKind::If { cond, then, els: None }
                if then.len() == 1
                    && matches!(then[0].kind, StmtKind::Break | StmtKind::Continue)
                    && !self.loops.is_empty() =>
            {
                if uses_flags(cond) {
                    self.flags = incoming;
                }
                let (brk, cont) = self.loops.last().cloned().unwrap();
                let l = if matches!(then[0].kind, StmtKind::Break) { brk } else { cont };
                self.branch(cond, &l, true)?;
                self.flags = None;
            }
            StmtKind::If { cond, then, els } => {
                if uses_flags(cond) {
                    self.flags = incoming;
                }
                let else_l = self.label("else");
                let end_l = self.label("endif");
                self.branch(cond, &else_l, false)?;
                let after_cond = self.flags.take();
                self.block(then)?;
                if let Some(els) = els {
                    self.t.jmp(&mut self.out, &end_l);
                    self.place(&else_l);
                    // the else path jumps here straight from the condition,
                    // so the flags are still intact for an `else if carry`
                    self.flags = after_cond;
                    self.block(els)?;
                    self.flags = None;
                    self.place(&end_l);
                } else {
                    self.place(&else_l);
                }
            }
            StmtKind::While { cond, body } => {
                let top = self.label("while");
                let end = self.label("endwhile");
                self.place(&top);
                self.branch(cond, &end, false)?;
                self.loops.push((end.clone(), top.clone()));
                self.block(body)?;
                self.loops.pop();
                self.t.jmp(&mut self.out, &top);
                self.place(&end);
            }
            StmtKind::Loop(body) => {
                let top = self.label("loop");
                let end = self.label("endloop");
                self.place(&top);
                self.loops.push((end.clone(), top.clone()));
                self.block(body)?;
                self.loops.pop();
                self.t.jmp(&mut self.out, &top);
                self.place(&end);
            }
            StmtKind::For { var, start, end, body } => {
                self.scopes.push(Scope::default());
                let (loc, owned) = self.alloc_reg(var, None, line)?;
                let r = match loc {
                    Loc::VReg(i) => self.t.vreg(i),
                    _ => unreachable!(),
                };
                self.comment(format!("for {var}: u64 -> {r}"));
                self.declare_local(var, Var { loc, ty: Ty::U64 }, owned);
                let v = Expr::new(ExprKind::Name(var.clone()), line);
                self.assign(&v, start)?;
                let top = self.label("for");
                let cont = self.label("fornext");
                let brk = self.label("endfor");
                self.place(&top);
                self.branch(&bin(BinOp::Lt, v.clone(), end.clone(), line), &brk, false)?;
                self.loops.push((brk.clone(), cont.clone()));
                self.block(body)?;
                self.loops.pop();
                self.place(&cont);
                self.t.binop(&mut self.out, Op::Add, r, &Opnd::I(1), false);
                self.t.jmp(&mut self.out, &top);
                self.place(&brk);
                let sc = self.scopes.pop().unwrap();
                for r in sc.owned {
                    self.busy[r] = None;
                }
            }
            StmtKind::Break | StmtKind::Continue => {
                let Some((brk, cont)) = self.loops.last().cloned() else {
                    return err(line, "`break`/`continue` outside of a loop");
                };
                let l = if matches!(s.kind, StmtKind::Break) { brk } else { cont };
                self.t.jmp(&mut self.out, &l);
            }
            StmtKind::Return(vals) => {
                if self.naked {
                    return err(line, "naked functions have no epilogue to return through; write the `ret` yourself in asm { }");
                }
                if !vals.is_empty() && self.is_isr {
                    return err(line, "an isr can't return a value");
                }
                let (acc, ret, ret2) = (self.t.acc(), self.t.ret_reg(), self.t.ret2_reg());
                match (vals.len(), self.ret2) {
                    (2, false) => return err(line, "this function returns one value; declare `-> (T, U)` to return two"),
                    (1, true) => return err(line, "this function returns two values: return a, b;"),
                    (2, true) => {
                        self.comment(format!("two return values: {ret} and {ret2}"));
                        self.gen(&vals[1])?;
                        self.push(acc);
                        self.gen(&vals[0])?;
                        self.t.mov(&mut self.out, ret, acc);
                        self.pop(ret2);
                    }
                    (1, false) => {
                        self.gen(&vals[0])?;
                        self.t.mov(&mut self.out, ret, acc);
                    }
                    _ => {}
                }
                let l = self.ret_label.clone();
                self.t.jmp(&mut self.out, &l);
            }
            StmtKind::Match { scrut, arms } => self.gen_match(scrut, arms, line)?,
            StmtKind::Repeat { count, body } => {
                self.scopes.push(Scope::default());
                let name = format!("#repeat{}", self.nlabel);
                let (loc, owned) = self.alloc_reg(&name, None, line)?;
                let r = match loc {
                    Loc::VReg(i) => self.t.vreg(i),
                    _ => unreachable!(),
                };
                self.comment(format!("repeat counter -> {r}"));
                self.declare_local(&name, Var { loc, ty: Ty::U64 }, owned);
                self.assign(&Expr::new(ExprKind::Name(name.clone()), line), count)?;
                let top = self.label("repeat");
                let next = self.label("repeatnext");
                let end = self.label("endrepeat");
                self.t.cmp(&mut self.out, r, &Opnd::I(0));
                self.t.jcc(&mut self.out, Cc::Eq, false, &end);
                self.place(&top);
                self.loops.push((end.clone(), next.clone()));
                self.block(body)?;
                self.loops.pop();
                self.place(&next);
                self.t.binop_flags(&mut self.out, Op::Sub, r, &Opnd::I(1));
                self.t.jflag(&mut self.out, Flag::Zero, FlagSrc::Sub, false, &top);
                self.place(&end);
                let sc = self.scopes.pop().unwrap();
                for r in sc.owned {
                    self.busy[r] = None;
                }
            }
            StmtKind::MultiAssign { targets, value } => {
                if targets.len() != 2 {
                    return err(line, "a call returns at most two values: a, b = f(...);");
                }
                match &value.kind {
                    ExprKind::Call(n, _) => match self.fns.get(n) {
                        Some(f) if f.ret2.is_some() => {}
                        Some(_) => return err(line, format!("`{n}` returns one value; declare it `-> (T, U)` to return two")),
                        None => {}
                    },
                    ExprKind::CallPtr(..) => {}
                    _ => return err(line, "the right side of `a, b = ...` must be a call to a function returning two values"),
                }
                self.gen(value)?;
                let (acc, ret2) = (self.t.acc(), self.t.ret2_reg());
                self.push(ret2);
                let in_acc = Expr::new(ExprKind::InAcc, line);
                self.assign(&targets[0], &in_acc)?;
                self.pop(acc);
                self.assign(&targets[1], &in_acc)?;
            }
            StmtKind::Seq(stmts) => {
                for s in stmts {
                    self.stmt(s)?;
                }
            }
            StmtKind::Asm(lines) => {
                for l in lines {
                    let l = self.asm_subst(l, line)?;
                    ins(&mut self.out, l);
                }
            }
            StmtKind::Block(b) => {
                self.flags = incoming;
                self.want_flags = want_flags;
                self.block(b)?;
            }
        }
        Ok(())
    }

    /// The register to put on the left of cmp/test: a variable's own register
    /// when the right side can't disturb it, otherwise acc.
    fn lhs_reg(&mut self, a: &Expr, b: &Expr) -> R<String> {
        let rhs_simple = self.const_eval(b).is_some() || self.reg_of(b).is_some();
        Ok(match self.reg_of(a) {
            Some(r) if rhs_simple => r,
            _ => {
                self.gen(a)?;
                self.t.acc().to_string()
            }
        })
    }

    /// `x[lo..hi]` -> (lo, width), both constants
    fn bit_range(&self, lo: &Expr, hi: &Expr, line: usize) -> R<(u32, u32)> {
        let (Some(l), Some(h)) = (self.const_eval(lo), self.const_eval(hi)) else {
            return err(line, "bit ranges x[lo..hi] need constant bounds");
        };
        if !(0..64).contains(&l) || h <= l || h > 64 {
            return err(line, format!("bad bit range {l}..{h}: need 0 <= lo < hi <= 64"));
        }
        Ok((l as u32, (h - l) as u32))
    }

    /// `match`: a jump table when the cases are dense, a compare chain otherwise.
    fn gen_match(&mut self, scrut: &Expr, arms: &[Arm], line: usize) -> R<()> {
        let acc = self.t.acc();
        let signed = self.signed(scrut);
        let mut cases: Vec<(i64, usize)> = Vec::new();
        let mut ranges: Vec<(i64, i64, usize)> = Vec::new();
        let mut default = None;
        for (i, arm) in arms.iter().enumerate() {
            for p in &arm.pats {
                let konst = |e: &Expr| self.const_eval(e).map_or_else(|| err(arm.line, "match patterns must be constants"), Ok);
                match p {
                    Pat::Default => {
                        if default.is_some() {
                            return err(arm.line, "two `_` arms");
                        }
                        default = Some(i);
                    }
                    Pat::Value(e) => cases.push((konst(e)?, i)),
                    Pat::Range(a, b) => {
                        let (lo, hi) = (konst(a)?, konst(b)?);
                        if hi <= lo {
                            return err(arm.line, format!("empty range {lo}..{hi} (the end is exclusive)"));
                        }
                        if hi - lo <= 256 {
                            cases.extend((lo..hi).map(|v| (v, i)));
                        } else {
                            ranges.push((lo, hi, i));
                        }
                    }
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        for (v, i) in &cases {
            if !seen.insert(*v) {
                return err(arms[*i].line, format!("value {v} is matched twice"));
            }
        }
        let end = self.label("endmatch");
        let labels: Vec<String> = arms.iter().map(|_| self.label("arm")).collect();
        let fallback = default.map_or(end.clone(), |d| labels[d].clone());

        let r = match self.reg_of(scrut) {
            Some(r) => r,
            None => {
                self.gen(scrut)?;
                acc.to_string()
            }
        };
        let (min, max) = (cases.iter().map(|c| c.0).min().unwrap_or(0), cases.iter().map(|c| c.0).max().unwrap_or(0));
        let span = (max as i128 - min as i128 + 1) as u64;
        let dense = cases.len() >= 4 && ranges.is_empty() && span <= 3 * cases.len() as u64 && span <= 4096;
        if dense {
            self.comment(format!("jump table: {span} slots for values {min}..={max}"));
            self.t.mov(&mut self.out, acc, &r);
            if min != 0 {
                self.t.binop(&mut self.out, Op::Sub, acc, &Opnd::I(min), false);
            }
            self.t.cmp(&mut self.out, acc, &Opnd::I(span as i64 - 1));
            self.t.jcc(&mut self.out, Cc::Gt, false, &fallback); // unsigned: also catches values below min
            let table = self.label("table");
            self.t.jump_table(&mut self.out, &table);
            let c = self.t.comment();
            self.tables.push("    .balign 8".into());
            self.tables.push(format!("{table}:                        {c} match at {}", self.src.loc(line)));
            for v in min..=max {
                let target = cases.iter().find(|c| c.0 == v).map_or(fallback.clone(), |c| labels[c.1].clone());
                ins(&mut self.tables, format!(".quad {target}          {c} {v}"));
            }
        } else {
            self.comment("match: compare chain");
            for (v, i) in &cases {
                self.t.cmp(&mut self.out, &r, &Opnd::I(*v));
                self.t.jcc(&mut self.out, Cc::Eq, signed, &labels[*i]);
            }
            for (lo, hi, i) in &ranges {
                let skip = self.label("range");
                self.t.cmp(&mut self.out, &r, &Opnd::I(*lo));
                self.t.jcc(&mut self.out, Cc::Lt, signed, &skip);
                self.t.cmp(&mut self.out, &r, &Opnd::I(*hi));
                self.t.jcc(&mut self.out, Cc::Lt, signed, &labels[*i]);
                self.place(&skip);
            }
            self.t.jmp(&mut self.out, &fallback);
        }
        for (i, arm) in arms.iter().enumerate() {
            self.place(&labels[i]);
            self.block(&arm.body)?;
            if i + 1 < arms.len() {
                self.t.jmp(&mut self.out, &end);
            }
        }
        self.place(&end);
        Ok(())
    }

    /// `x += y;` right before `if carry` — use the flag-setting instruction.
    fn flag_assign(&mut self, target: &Expr, op: BinOp, value: &Expr, line: usize) -> R<()> {
        let Some(r) = self.reg_of(target) else {
            return err(line, "to test flags after `+=`/`-=`/`&=`, the left side must be a register variable");
        };
        let (o, src) = match op {
            BinOp::Add => (Op::Add, FlagSrc::Add),
            BinOp::Sub => (Op::Sub, FlagSrc::Sub),
            BinOp::And => (Op::And, FlagSrc::Logic),
            _ => return err(line, "only +=, -= and &= set flags you can test (or use cmp / test)"),
        };
        let rhs = if let Some(v) = self.const_eval(value) {
            Opnd::I(v)
        } else if let Some(reg) = self.reg_of(value) {
            Opnd::R(reg)
        } else {
            self.gen(value)?;
            Opnd::R(self.t.acc().into())
        };
        self.mark_write(&r);
        self.comment("flags are set by this instruction (64-bit operation)");
        self.t.binop_flags(&mut self.out, o, &r, &rhs);
        let ty = self.type_of(target).unwrap_or(Ty::U64);
        if ty.width().bytes < 8 {
            self.t.extend(&mut self.out, &r, ty.width()); // extension doesn't touch flags
        }
        self.flags = Some(src);
        Ok(())
    }

    /// Replace `{name}` in inline asm with the register (or constant / symbol)
    /// that `name` stands for. `{{` and `}}` are literal braces.
    fn asm_subst(&mut self, l: &str, line: usize) -> R<String> {
        let mut out = String::new();
        let mut rest = l;
        while let Some(i) = rest.find(['{', '}']) {
            out.push_str(&rest[..i]);
            let tail = &rest[i..];
            if tail.starts_with("{{") || tail.starts_with("}}") {
                out.push(tail.as_bytes()[0] as char);
                rest = &tail[2..];
                continue;
            }
            let close = tail.find('}');
            let name = close.map(|c| &tail[1..c]).filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
            let (Some(name), Some(close)) = (name, close) else {
                out.push(tail.as_bytes()[0] as char);
                rest = &tail[1..];
                continue;
            };
            let text = match self.lookup_opt(name).map(|v| v.loc) {
                Some(Loc::VReg(i)) => {
                    let r = self.t.vreg(i);
                    self.mark_write(r);
                    r.to_string()
                }
                Some(Loc::Phys(r)) => {
                    self.mark_write(&r);
                    r
                }
                Some(Loc::Const(v)) => v.to_string(),
                Some(Loc::Static(s) | Loc::Func(s)) => s,
                Some(Loc::Stack(_)) => {
                    return err(line, format!("`{name}` lives on the stack; asm operands must be in registers (declare it with `reg`)"))
                }
                None => tail[..=close].to_string(), // not ours, e.g. an ARM register list
            };
            out.push_str(&text);
            rest = &tail[close + 1..];
        }
        out.push_str(rest);
        Ok(out)
    }

    /// target = value
    fn assign(&mut self, target: &Expr, value: &Expr) -> R<()> {
        let line = target.line;
        let acc = self.t.acc();
        match &target.kind {
            ExprKind::Name(_) | ExprKind::Phys(_) => {
                let (loc, ty) = match &target.kind {
                    ExprKind::Name(n) => {
                        let v = self.lookup(n, line)?;
                        (v.loc, v.ty)
                    }
                    ExprKind::Phys(r) => (Loc::Phys(self.phys(r, line)?), Ty::U64),
                    _ => unreachable!(),
                };
                if !ty.is_scalar() && !matches!(loc, Loc::Const(_) | Loc::Func(_)) {
                    return err(line, format!("can't assign a whole {ty}; assign its elements or fields"));
                }
                match loc {
                    Loc::VReg(_) | Loc::Phys(_) => {
                        let r = match loc {
                            Loc::VReg(i) => self.t.vreg(i).to_string(),
                            Loc::Phys(r) => r,
                            _ => unreachable!(),
                        };
                        self.mark_write(&r);
                        // registers always hold values normalized to their type, so a
                        // value that already has the target's width needs no extension
                        let needs_ext = ty.width().bytes < 8
                            && self.type_of(value).map(|t| t.width()) != Some(ty.width());
                        if let Some(v) = self.const_eval(value) {
                            self.t.mov_imm(&mut self.out, &r, truncate(v, &ty));
                        } else if let Some(src) = self.reg_of(value) {
                            self.t.mov(&mut self.out, &r, &src);
                            if needs_ext {
                                self.t.extend(&mut self.out, &r, ty.width());
                            }
                        } else {
                            self.gen(value)?;
                            self.t.mov(&mut self.out, &r, acc);
                            if needs_ext {
                                self.t.extend(&mut self.out, &r, ty.width());
                            }
                        }
                    }
                    Loc::Stack(off) => {
                        self.gen(value)?;
                        let a = Addr::Base(self.t.sp().into(), off + self.depth);
                        self.t.store(&mut self.out, acc, &a, ty.width());
                    }
                    Loc::Static(s) => {
                        self.gen(value)?;
                        self.t.store(&mut self.out, acc, &Addr::Sym(s, 0), ty.width());
                    }
                    Loc::Const(_) => return err(line, "can't assign to a constant"),
                    Loc::Func(_) => return err(line, "can't assign to a function"),
                }
            }
            ExprKind::Mem(w, a) => {
                let w = self.mem_width(w, a, line)?;
                self.gen(value)?;
                let addr = self.mem_addr(a, true)?;
                self.t.store(&mut self.out, acc, &addr, w);
            }
            ExprKind::Bits(x, lo, hi) => {
                let (lo, w) = self.bit_range(lo, hi, line)?;
                let bits = self.type_of(x).map_or(64, |t| t.width().bytes as u32 * 8);
                if lo + w > bits {
                    return err(line, format!("bits {lo}..{} don't fit in a {bits}-bit value", lo + w));
                }
                if let Some(r) = self.reg_of(x) {
                    self.mark_write(&r);
                    self.gen(value)?;
                    self.t.bit_insert(&mut self.out, &r, lo, w);
                } else {
                    // x = (x & ~(mask << lo)) | ((v & mask) << lo)
                    let ones: u64 = if w >= 64 { u64::MAX } else { (1u64 << w) - 1 };
                    let int = |v: u64| Expr::new(ExprKind::Int(v), line);
                    let cleared = bin(BinOp::And, (**x).clone(), int(!(ones << lo)), line);
                    let field = bin(BinOp::Shl, bin(BinOp::And, value.clone(), int(ones), line), int(lo as u64), line);
                    self.assign(x, &bin(BinOp::Or, cleared, field, line))?;
                }
            }
            ExprKind::Field(..) => {
                let l = self.lower_field(target)?;
                if !matches!(l.kind, ExprKind::Mem(..)) {
                    return err(line, "can't assign a whole array/struct field; assign its elements or fields");
                }
                self.assign(&l, value)?;
            }
            _ => return err(line, "left side of `=` must be a variable, a register, memory [..] or a field"),
        }
        Ok(())
    }

    // ------------------------------------------------------ expressions

    /// An address for `e` that needs no code: a register, a static/stack
    /// object, plus or minus a constant.
    fn base_of(&self, e: &Expr) -> Option<Addr> {
        let sp = || self.t.sp().to_string();
        match &e.kind {
            ExprKind::Name(_) | ExprKind::Phys(_) if self.reg_of(e).is_some() => Some(Addr::Base(self.reg_of(e)?, 0)),
            ExprKind::Name(n) => match self.lookup_opt(n)? {
                Var { loc: Loc::Static(s), ty } if !ty.is_scalar() => Some(Addr::Sym(s, 0)),
                Var { loc: Loc::Stack(off), ty } if !ty.is_scalar() => Some(Addr::Base(sp(), off + self.depth)),
                _ => None,
            },
            ExprKind::AddrOf(x) => match &x.kind {
                ExprKind::Name(n) => match self.lookup_opt(n)?.loc {
                    Loc::Static(s) => Some(Addr::Sym(s, 0)),
                    Loc::Stack(off) => Some(Addr::Base(sp(), off + self.depth)),
                    _ => None,
                },
                _ => None,
            },
            ExprKind::Cast(x, _) => self.base_of(x),
            // an aggregate field (`r.max`) is an address: fold its offset in
            ExprKind::Field(..) => match self.lower_field(e).ok()?.kind {
                ExprKind::Cast(x, _) => self.base_of(&x),
                _ => None,
            },
            ExprKind::Binary(op @ (BinOp::Add | BinOp::Sub), x, k) => {
                let k = self.const_eval(k)?;
                let k = if *op == BinOp::Sub { -k } else { k };
                Some(match self.base_of(x)? {
                    Addr::Base(r, o) => Addr::Base(r, o + k),
                    Addr::Sym(s, o) => Addr::Sym(s, o + k),
                })
            }
            _ => None,
        }
    }

    /// Build an address for [a]. If `keep_acc`, acc holds a value that must
    /// survive (a store), so the address is computed into tmp instead.
    fn mem_addr(&mut self, a: &Expr, keep_acc: bool) -> R<Addr> {
        let (acc, tmp) = (self.t.acc(), self.t.tmp());
        if let Some(addr) = self.base_of(a) {
            let clash = keep_acc && matches!(&addr, Addr::Base(r, _) if r == acc);
            if !clash {
                return Ok(addr);
            }
        }
        let dst = if keep_acc { tmp } else { acc };
        if let Some(v) = self.const_eval(a) {
            self.t.mov_imm(&mut self.out, dst, v);
            return Ok(Addr::Base(dst.into(), 0));
        }
        // [expr + k]: compute expr, fold k into the addressing mode
        let (inner, k) = match &a.kind {
            ExprKind::Binary(BinOp::Add, x, k) => match self.const_eval(k) {
                Some(k) => (&**x, k),
                None => (a, 0),
            },
            _ => (a, 0),
        };
        if keep_acc {
            self.push(acc);
            self.gen(inner)?;
            self.t.mov(&mut self.out, tmp, acc);
            self.pop(acc);
        } else {
            self.gen(inner)?;
        }
        Ok(Addr::Base(dst.into(), k))
    }

    /// Right operand of a binary op, without disturbing acc.
    fn operand(&mut self, r: &Expr) -> R<Opnd> {
        if let Some(v) = self.const_eval(r) {
            return Ok(Opnd::I(v));
        }
        let (acc, tmp) = (self.t.acc(), self.t.tmp());
        if let Some(reg) = self.reg_of(r) {
            if reg != acc && reg != tmp {
                return Ok(Opnd::R(reg));
            }
        }
        // a variable or a memory operand whose address needs no computation
        // can be loaded straight into tmp: no push/pop of acc
        let lowered = match &r.kind {
            ExprKind::Field(..) => self.lower_field(r)?,
            _ => r.clone(),
        };
        match &lowered.kind {
            ExprKind::Mem(w, a) => {
                if let Some(addr) = self.base_of(a).filter(|ad| !matches!(ad, Addr::Base(b, _) if b == acc)) {
                    let w = self.mem_width(w, a, r.line)?;
                    self.t.load(&mut self.out, tmp, &addr, w);
                    return Ok(Opnd::R(tmp.into()));
                }
            }
            ExprKind::Name(n) => {
                let v = self.lookup(n, r.line)?;
                if matches!(v.loc, Loc::Stack(_) | Loc::Static(_) | Loc::Func(_)) && !matches!(v.ty, Ty::Struct(_)) {
                    self.load_var(&v, tmp, r.line)?;
                    return Ok(Opnd::R(tmp.into()));
                }
            }
            _ => {}
        }
        self.push(acc);
        self.gen(r)?;
        self.t.mov(&mut self.out, tmp, acc);
        self.pop(acc);
        Ok(Opnd::R(tmp.into()))
    }

    /// Load a variable's value into `dst`.
    fn load_var(&mut self, v: &Var, dst: &str, line: usize) -> R<()> {
        if matches!(v.ty, Ty::Struct(_)) && !matches!(v.loc, Loc::Const(_) | Loc::VReg(_) | Loc::Phys(_)) {
            return err(line, format!("a {} is not a single value; use its fields (x.field) or its address (&x)", v.ty));
        }
        match &v.loc {
            Loc::VReg(i) => {
                let r = self.t.vreg(*i);
                self.t.mov(&mut self.out, dst, r);
            }
            Loc::Phys(r) => self.t.mov(&mut self.out, dst, r),
            Loc::Stack(off) => {
                let d = off + self.depth;
                if matches!(v.ty, Ty::Array(..)) {
                    self.t.lea_sp(&mut self.out, dst, d);
                } else {
                    let a = Addr::Base(self.t.sp().into(), d);
                    self.t.load(&mut self.out, dst, &a, v.ty.width());
                }
            }
            Loc::Static(s) => {
                if matches!(v.ty, Ty::Array(..)) {
                    self.t.lea_sym(&mut self.out, dst, s);
                } else {
                    self.t.load(&mut self.out, dst, &Addr::Sym(s.clone(), 0), v.ty.width());
                }
            }
            Loc::Const(c) => self.t.mov_imm(&mut self.out, dst, *c),
            Loc::Func(f) => {
                if self.fns.get(f).is_some_and(|i| i.extern_) {
                    return err(line, format!("can't take the address of extern fn `{f}` (it lives in a shared library); wrap it in an Ore fn"));
                }
                self.t.lea_sym(&mut self.out, dst, f)
            }
        }
        Ok(())
    }

    /// Evaluate `e` into acc.
    fn gen(&mut self, e: &Expr) -> R<()> {
        let acc = self.t.acc();
        let line = e.line;
        if let Some(v) = self.const_eval(e) {
            self.t.mov_imm(&mut self.out, acc, v);
            return Ok(());
        }
        match &e.kind {
            ExprKind::Int(_) => unreachable!(),
            ExprKind::SizeOf(t) => {
                self.size_of(t, line)?;
                unreachable!()
            }
            ExprKind::Str(s) => {
                let l = self.string(s);
                self.t.lea_sym(&mut self.out, acc, &l);
            }
            ExprKind::Name(n) => {
                let v = self.lookup(n, line)?;
                self.load_var(&v, acc, line)?;
            }
            ExprKind::Phys(r) => {
                let r = self.phys(r, line)?;
                self.t.mov(&mut self.out, acc, &r);
            }
            ExprKind::Mem(w, a) => {
                let w = self.mem_width(w, a, line)?;
                let addr = self.mem_addr(a, false)?;
                self.t.load(&mut self.out, acc, &addr, w);
            }
            ExprKind::Field(..) => {
                let l = self.lower_field(e)?;
                self.gen(&l)?;
            }
            ExprKind::InAcc => {}
            ExprKind::Bits(x, lo, hi) => {
                let (lo, w) = self.bit_range(lo, hi, line)?;
                self.gen(x)?;
                self.t.bit_extract(&mut self.out, lo, w);
            }
            ExprKind::Unary(UnOp::Neg, x) => {
                self.gen(x)?;
                self.t.neg(&mut self.out, acc);
            }
            ExprKind::Unary(UnOp::Not, x) => {
                self.gen(x)?;
                self.t.not(&mut self.out, acc);
            }
            ExprKind::Unary(UnOp::LNot, _) => self.bool_value(e)?,
            ExprKind::Binary(op, _, _) if op.is_logic() => self.bool_value(e)?,
            ExprKind::Binary(op, a, b) if op.is_cmp() => {
                let signed = self.signed(a) || self.signed(b);
                self.gen(a)?;
                let rhs = self.operand(b)?;
                self.t.cmp(&mut self.out, acc, &rhs);
                self.t.setcc(&mut self.out, acc, cmp_cc(*op), signed);
            }
            ExprKind::Binary(op, a, b) => {
                let signed = match op {
                    BinOp::Shl | BinOp::Shr => self.signed(a),
                    _ => self.signed(a) || self.signed(b),
                };
                if let Some(addr) = self.base_of(e).filter(|_| *op == BinOp::Add || *op == BinOp::Sub) {
                    // address arithmetic on an object: `buf + 3`, `&s + 8`
                    match addr {
                        Addr::Sym(s, k) => {
                            self.t.lea_sym(&mut self.out, acc, &s);
                            if k != 0 {
                                self.t.binop(&mut self.out, Op::Add, acc, &Opnd::I(k), false);
                            }
                        }
                        Addr::Base(r, k) => {
                            if r == self.t.sp() {
                                self.t.lea_sp(&mut self.out, acc, k);
                            } else {
                                self.t.mov(&mut self.out, acc, &r);
                                self.t.binop(&mut self.out, Op::Add, acc, &Opnd::I(k), false);
                            }
                        }
                    }
                    return Ok(());
                }
                self.gen(a)?;
                let rhs = self.operand(b)?;
                self.t.binop(&mut self.out, arith(*op), acc, &rhs, signed);
            }
            ExprKind::Cast(x, t) => {
                self.gen(x)?;
                if t.is_scalar() && t.width().bytes < 8 {
                    self.t.extend(&mut self.out, acc, t.width());
                }
            }
            ExprKind::Call(name, args) => self.call(name, args, line)?,
            ExprKind::CallPtr(f, args) => {
                if let ExprKind::Name(n) = &f.kind {
                    if self.fns.contains_key(n) {
                        return self.call(n, args, line);
                    }
                }
                self.call_ptr(f, args, line)?;
            }
            ExprKind::AddrOf(x) => match &x.kind {
                ExprKind::Name(n) => {
                    let v = self.lookup(n, line)?;
                    match v.loc {
                        Loc::Static(s) | Loc::Func(s) => self.t.lea_sym(&mut self.out, acc, &s),
                        Loc::Stack(off) => {
                            let d = off + self.depth;
                            self.t.lea_sp(&mut self.out, acc, d);
                        }
                        Loc::VReg(_) | Loc::Phys(_) => {
                            return err(line, format!("`{n}` lives in a register, and registers have no address; use `let` to put it on the stack"))
                        }
                        Loc::Const(_) => return err(line, "constants have no address"),
                    }
                }
                ExprKind::Field(..) => match self.lower_field(x)?.kind {
                    ExprKind::Mem(_, a) => self.gen(&a)?,
                    ExprKind::Cast(a, _) => self.gen(&a)?,
                    _ => return err(line, "can't take this address"),
                },
                ExprKind::Mem(_, a) => self.gen(a)?,
                _ => return err(line, "`&` takes a variable, a field or a memory operand"),
            },
        }
        Ok(())
    }

    /// Materialize a boolean (0/1) for !x, a && b, a || b.
    fn bool_value(&mut self, e: &Expr) -> R<()> {
        let acc = self.t.acc();
        let f = self.label("false");
        let end = self.label("bool");
        self.branch(e, &f, false)?;
        self.t.mov_imm(&mut self.out, acc, 1);
        self.t.jmp(&mut self.out, &end);
        self.place(&f);
        self.t.mov_imm(&mut self.out, acc, 0);
        self.place(&end);
        Ok(())
    }

    /// Jump to `label` if `cond` is `jump_if` (true/false).
    fn branch(&mut self, cond: &Expr, label: &str, jump_if: bool) -> R<()> {
        let acc = self.t.acc();
        // CPU flag conditions read what the previous instruction left behind
        if let ExprKind::Name(n) = &cond.kind {
            if let Some(flag) = Flag::parse(n) {
                let Some(src) = self.flags else {
                    return err(cond.line, format!(
                        "`{n}` reads the CPU flags, but nothing set them just before: put `cmp a, b;`, `test a, b;`, \
                         `x += y;`, `x -= y;` or `x &= y;` directly before this `if`, and test flags before any other comparison"
                    ));
                };
                if !flag.valid_after(src) {
                    let what = match src {
                        FlagSrc::Logic => "test / &=",
                        FlagSrc::Add => "+=",
                        FlagSrc::Sub => "cmp / -=",
                    };
                    return err(cond.line, format!("`{n}` has no meaning after {what} (below/above/less/greater need cmp; carry/overflow need arithmetic)"));
                }
                self.t.jflag(&mut self.out, flag, src, jump_if, label);
                return Ok(());
            }
        }
        if let Some(v) = self.const_eval(cond) {
            if (v != 0) == jump_if {
                self.t.jmp(&mut self.out, label);
            }
            return Ok(());
        }
        match &cond.kind {
            ExprKind::Unary(UnOp::LNot, x) => self.branch(x, label, !jump_if),
            ExprKind::Binary(BinOp::LAnd, a, b) => {
                if jump_if {
                    let skip = self.label("and");
                    self.branch(a, &skip, false)?;
                    self.branch(b, label, true)?;
                    self.place(&skip);
                } else {
                    self.branch(a, label, false)?;
                    self.branch(b, label, false)?;
                }
                Ok(())
            }
            ExprKind::Binary(BinOp::LOr, a, b) => {
                if jump_if {
                    self.branch(a, label, true)?;
                    self.branch(b, label, true)?;
                } else {
                    let skip = self.label("or");
                    self.branch(a, &skip, true)?;
                    self.branch(b, label, false)?;
                    self.place(&skip);
                }
                Ok(())
            }
            ExprKind::Binary(op, a, b) if op.is_cmp() => {
                let signed = self.signed(a) || self.signed(b);
                let cc = if jump_if { cmp_cc(*op) } else { cmp_cc(*op).negate() };
                let lhs = self.lhs_reg(a, b)?;
                let rhs = self.operand(b)?;
                self.t.cmp(&mut self.out, &lhs, &rhs);
                self.t.jcc(&mut self.out, cc, signed, label);
                self.flags = None;
                Ok(())
            }
            _ => {
                let r = match self.reg_of(cond) {
                    Some(r) => r,
                    None => {
                        self.gen(cond)?;
                        acc.to_string()
                    }
                };
                self.t.cmp(&mut self.out, &r, &Opnd::I(0));
                self.t.jcc(&mut self.out, if jump_if { Cc::Ne } else { Cc::Eq }, false, label);
                self.flags = None;
                Ok(())
            }
        }
    }

    /// Can this argument be loaded straight into its argument register
    /// (it doesn't read r0..r5 and doesn't call anything)?
    fn is_simple_arg(&self, e: &Expr) -> bool {
        if self.const_eval(e).is_some() || matches!(e.kind, ExprKind::Str(_)) {
            return true;
        }
        match &e.kind {
            ExprKind::Name(n) => match self.lookup_opt(n).map(|v| (v.loc, v.ty)) {
                Some((Loc::VReg(i), _)) => i >= 6,
                Some((_, Ty::Struct(_))) => false,
                Some((Loc::Stack(_) | Loc::Static(_) | Loc::Func(_) | Loc::Const(_), _)) => true,
                _ => false,
            },
            _ => false,
        }
    }

    fn load_simple(&mut self, e: &Expr, dst: &str, line: usize) -> R<()> {
        if let Some(v) = self.const_eval(e) {
            self.t.mov_imm(&mut self.out, dst, v);
        } else if let ExprKind::Str(s) = &e.kind {
            let l = self.string(s);
            self.t.lea_sym(&mut self.out, dst, &l);
        } else if let ExprKind::Name(n) = &e.kind {
            let v = self.lookup(n, line)?;
            self.load_var(&v, dst, line)?;
        }
        Ok(())
    }

    /// Put `args` into r0..rN.
    fn place_args(&mut self, args: &[Expr], line: usize) -> R<()> {
        if args.len() > 6 {
            return err(line, "at most 6 arguments (they travel in r0..r5)");
        }
        if args.iter().all(|a| self.is_simple_arg(a)) {
            for (i, a) in args.iter().enumerate() {
                let dst = self.t.vreg(i);
                self.load_simple(a, dst, line)?;
            }
        } else {
            // evaluate all args first (they may read r0..r5), then pop into place
            let acc = self.t.acc();
            for a in args {
                self.gen(a)?;
                self.push(acc);
            }
            for i in (0..args.len()).rev() {
                let r = self.t.vreg(i);
                self.pop(r);
            }
        }
        Ok(())
    }

    fn intrinsic(&mut self, name: &str, args: &[Expr], line: usize) -> R<()> {
        let (acc, tmp) = (self.t.acc(), self.t.tmp());
        let want = |n: usize| -> R<()> {
            if args.len() == n {
                Ok(())
            } else {
                err(line, format!("{name}() takes {n} argument(s)"))
            }
        };
        let sysreg_name = |e: &Expr| -> R<String> {
            match &e.kind {
                ExprKind::Str(s) if !s.is_empty() && s.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_') => {
                    Ok(String::from_utf8_lossy(s).into_owned())
                }
                _ => err(line, "the system register name must be a string, e.g. mrs(\"cntfrq_el0\")"),
            }
        };
        if BARE_ONLY.contains(&name) && self.t.os() != Os::Bare {
            return err(line, format!("`{name}` needs bare metal: a user-mode process isn't allowed to do that (the CPU would trap)"));
        }
        let r: Result<(), String> = match name {
            "syscall" => {
                // syscall(number, a0, .., a5): args in r0..r5, number in x16 (macOS)
                let Some(n) = args.first().and_then(|a| self.const_eval(a)) else {
                    return err(line, "syscall(NUMBER, args...) needs a constant system call number");
                };
                if args.len() > 7 {
                    return err(line, "a system call takes at most 6 arguments");
                }
                self.place_args(&args[1..], line)?;
                self.t.syscall(&mut self.out, n)
            }
            "atomic_add" | "atomic_swap" | "atomic_store" => {
                want(2)?;
                self.gen(&args[1])?; // value
                self.push(acc);
                self.gen(&args[0])?; // pointer
                self.t.mov(&mut self.out, tmp, acc);
                self.pop(acc);
                let op = match name {
                    "atomic_add" => AtomicOp::Add,
                    "atomic_swap" => AtomicOp::Swap,
                    _ => AtomicOp::Store,
                };
                self.t.atomic(&mut self.out, op);
                Ok(())
            }
            "atomic_cas" => {
                // atomic_cas(p, expected, new) -> old  (succeeded if old == expected)
                want(3)?;
                self.gen(&args[2])?;
                self.push(acc);
                self.gen(&args[1])?;
                self.push(acc);
                self.gen(&args[0])?;
                self.t.mov(&mut self.out, tmp, acc);
                self.pop(acc);
                let n = self.t.cas_new_reg();
                self.pop(n);
                self.t.atomic(&mut self.out, AtomicOp::Cas);
                Ok(())
            }
            "atomic_load" => {
                want(1)?;
                self.gen(&args[0])?;
                self.t.mov(&mut self.out, tmp, acc);
                self.t.atomic(&mut self.out, AtomicOp::Load);
                Ok(())
            }
            "pause" => {
                want(0)?;
                self.t.pause(&mut self.out);
                Ok(())
            }
            "irq_on" | "irq_off" => {
                want(0)?;
                self.t.irq(&mut self.out, name == "irq_on");
                Ok(())
            }
            "wait" => {
                want(0)?;
                self.t.wait(&mut self.out);
                Ok(())
            }
            "barrier" => {
                want(0)?;
                self.t.barrier(&mut self.out);
                Ok(())
            }
            "cycles" => {
                want(0)?;
                self.t.cycles(&mut self.out);
                Ok(())
            }
            "clz" | "ctz" | "popcount" | "bswap16" | "bswap32" | "bswap64" => {
                want(1)?;
                self.gen(&args[0])?;
                let op = match name {
                    "clz" => BitOp::Clz,
                    "ctz" => BitOp::Ctz,
                    "popcount" => BitOp::Popcount,
                    "bswap16" => BitOp::Bswap16,
                    "bswap32" => BitOp::Bswap32,
                    _ => BitOp::Bswap64,
                };
                self.t.bitop(&mut self.out, op);
                Ok(())
            }
            "rotl" | "rotr" => {
                want(2)?;
                self.gen(&args[0])?;
                let rhs = self.operand(&args[1])?;
                self.t.rotate(&mut self.out, name == "rotl", &rhs);
                Ok(())
            }
            "mrs" => {
                want(1)?;
                let n = sysreg_name(&args[0])?;
                self.t.sysreg_read(&mut self.out, &n)
            }
            "msr" => {
                want(2)?;
                let n = sysreg_name(&args[0])?;
                self.gen(&args[1])?;
                self.t.sysreg_write(&mut self.out, &n)
            }
            _ => {
                // x86 port I/O
                let bytes = match name.as_bytes()[name.len() - 1] {
                    b'b' => 1,
                    b'w' => 2,
                    _ => 4,
                };
                if name.starts_with("out") {
                    want(2)?;
                    self.gen(&args[1])?;
                    let port = match self.const_eval(&args[0]) {
                        Some(p) => Opnd::I(p),
                        None => {
                            self.push(acc);
                            self.gen(&args[0])?;
                            self.t.mov(&mut self.out, tmp, acc);
                            self.pop(acc);
                            Opnd::R(tmp.into())
                        }
                    };
                    self.t.port_out(&mut self.out, bytes, &port)
                } else {
                    want(1)?;
                    let port = match self.const_eval(&args[0]) {
                        Some(p) => Opnd::I(p),
                        None => {
                            self.gen(&args[0])?;
                            self.t.mov(&mut self.out, tmp, acc);
                            Opnd::R(tmp.into())
                        }
                    };
                    self.t.port_in(&mut self.out, bytes, &port)
                }
            }
        };
        r.map_err(|m| CompileError { line, msg: m })
    }

    fn call(&mut self, name: &str, args: &[Expr], line: usize) -> R<()> {
        if INTRINSICS.contains(&name) {
            return self.intrinsic(name, args, line);
        }
        let acc = self.t.acc();
        let Some(info) = self.fns.get(name) else {
            // a variable holding a function address: call through it
            if self.lookup_opt(name).is_some() {
                let f = Expr::new(ExprKind::Name(name.to_string()), line);
                return self.call_ptr(&f, args, line);
            }
            return err(line, format!("unknown function `{name}` (if it is defined inside #[x86] or #[arm], it doesn't exist on {})", self.t.arch().short()));
        };
        if info.isr {
            return err(line, format!("`{name}` is an isr: the CPU calls it on an interrupt, code can't (it ends with iretq/eret)"));
        }
        if info.nparams != args.len() {
            return err(line, format!("`{name}` takes {} argument(s), got {}", info.nparams, args.len()));
        }
        let is_extern = info.extern_;
        let sym = if is_extern { self.t.extern_sym(name) } else { name.to_string() };
        self.place_args(args, line)?;
        if is_extern {
            self.t.call_extern(&mut self.out, &sym);
        } else {
            self.t.call(&mut self.out, &sym);
        }
        let ret = self.t.ret_reg();
        self.t.mov(&mut self.out, acc, ret);
        Ok(())
    }

    /// Call the address that `f` evaluates to.
    fn call_ptr(&mut self, f: &Expr, args: &[Expr], line: usize) -> R<()> {
        let (acc, tmp) = (self.t.acc(), self.t.tmp());
        self.comment("indirect call through a function pointer");
        if self.is_simple_arg(f) && args.iter().all(|a| self.is_simple_arg(a)) {
            self.place_args(args, line)?;
            self.load_simple(f, tmp, line)?;
        } else {
            self.gen(f)?;
            self.push(acc);
            self.place_args_pushed(args, line)?;
            self.pop(tmp);
        }
        self.t.call_reg(&mut self.out, tmp);
        let ret = self.t.ret_reg();
        self.t.mov(&mut self.out, acc, ret);
        Ok(())
    }

    /// Like place_args, but always through the stack (safe while other
    /// values are pushed).
    fn place_args_pushed(&mut self, args: &[Expr], line: usize) -> R<()> {
        if args.len() > 6 {
            return err(line, "at most 6 arguments (they travel in r0..r5)");
        }
        let acc = self.t.acc();
        for a in args {
            self.gen(a)?;
            self.push(acc);
        }
        for i in (0..args.len()).rev() {
            let r = self.t.vreg(i);
            self.pop(r);
        }
        Ok(())
    }
}

