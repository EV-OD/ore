//! Syntax tree. Every node carries `line`: an index into the expanded source,
//! which `Source::loc` turns back into the original `file:line`.

use crate::target::Width;
use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    I64,
    Ptr(Box<Ty>),
    Array(Box<Ty>, u64),
    /// a named struct; its layout lives in the code generator
    Struct(String),
}

impl Ty {
    pub fn from_name(s: &str) -> Option<Ty> {
        Some(match s {
            "u8" => Ty::U8,
            "u16" => Ty::U16,
            "u32" => Ty::U32,
            "u64" => Ty::U64,
            "i8" => Ty::I8,
            "i16" => Ty::I16,
            "i32" => Ty::I32,
            "i64" => Ty::I64,
            _ => return None,
        })
    }

    /// How a value of this type is loaded/stored in memory.
    pub fn width(&self) -> Width {
        let (bytes, signed) = match self {
            Ty::U8 => (1, false),
            Ty::U16 => (2, false),
            Ty::U32 => (4, false),
            Ty::U64 => (8, false),
            Ty::I8 => (1, true),
            Ty::I16 => (2, true),
            Ty::I32 => (4, true),
            Ty::I64 => (8, true),
            Ty::Ptr(_) | Ty::Array(..) | Ty::Struct(_) => (8, false),
        };
        Width { bytes, signed }
    }

    /// scalar = fits in a register (ints and pointers)
    pub fn is_scalar(&self) -> bool {
        !matches!(self, Ty::Array(..) | Ty::Struct(_))
    }

    pub fn is_signed(&self) -> bool {
        self.width().signed
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Ty::U8 => write!(f, "u8"),
            Ty::U16 => write!(f, "u16"),
            Ty::U32 => write!(f, "u32"),
            Ty::U64 => write!(f, "u64"),
            Ty::I8 => write!(f, "i8"),
            Ty::I16 => write!(f, "i16"),
            Ty::I32 => write!(f, "i32"),
            Ty::I64 => write!(f, "i64"),
            Ty::Ptr(t) => write!(f, "*{t}"),
            Ty::Array(t, n) => write!(f, "[{t}; {n}]"),
            Ty::Struct(n) => write!(f, "{n}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    LAnd,
    LOr,
}

impl BinOp {
    pub fn is_cmp(self) -> bool {
        matches!(self, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
    }
    pub fn is_logic(self) -> bool {
        matches!(self, BinOp::LAnd | BinOp::LOr)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UnOp {
    Neg,  // -x
    Not,  // ~x  (bitwise)
    LNot, // !x  (logical)
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub line: usize,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Int(u64),
    Str(Vec<u8>),
    Name(String),
    /// `@rax`, `@x19` — a physical register of the current target
    Phys(String),
    /// `[addr]` or `u32[addr]`
    Mem(Option<Ty>, Box<Expr>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Cast(Box<Expr>, Ty),
    Call(String, Vec<Expr>),
    /// `&x`, `&s.field`, `&[addr]`
    AddrOf(Box<Expr>),
    /// `s.field` / `p.field` (p: *Struct) / `Struct.field` (= offset)
    Field(Box<Expr>, String),
    /// `(expr)(args)` — call through a function pointer
    CallPtr(Box<Expr>, Vec<Expr>),
    /// `sizeof(T)`
    SizeOf(Ty),
    /// `x[lo..hi]` — bits lo..hi-1 of x (ARM ubfx / bfi)
    Bits(Box<Expr>, Box<Expr>, Box<Expr>),
    /// compiler-internal: "the value already sitting in acc"
    InAcc,
}

impl Expr {
    pub fn new(kind: ExprKind, line: usize) -> Expr {
        Expr { kind, line }
    }
}

#[derive(Clone, Debug)]
pub enum Pin {
    V(usize),     // in r6
    P(String),    // in @rbx
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub line: usize,
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    Reg { name: String, ty: Option<Ty>, pin: Option<Pin>, init: Option<Expr> },
    Let { name: String, ty: Option<Ty>, init: Option<Expr> },
    Assign { target: Expr, op: Option<BinOp>, value: Expr },
    Expr(Expr),
    If { cond: Expr, then: Vec<Stmt>, els: Option<Vec<Stmt>> },
    While { cond: Expr, body: Vec<Stmt> },
    Loop(Vec<Stmt>),
    For { var: String, start: Expr, end: Expr, body: Vec<Stmt> },
    Break,
    Continue,
    /// `return;`, `return x;` or `return q, r;` (second value in rdx / x1)
    Return(Vec<Expr>),
    Asm(Vec<String>),
    Block(Vec<Stmt>),
    /// `cmp a, b;` — set CPU flags from a - b
    Cmp(Expr, Expr),
    /// `test a, b;` — set CPU flags from a & b
    Test(Expr, Expr),
    /// `match x { 1 | 2 => ..., 3..8 => ..., _ => ... }`
    Match { scrut: Expr, arms: Vec<Arm> },
    /// `repeat n { }` — counted loop: dec + jnz
    Repeat { count: Expr, body: Vec<Stmt> },
    /// `q, r = divmod(a, b);`
    MultiAssign { targets: Vec<Expr>, value: Expr },
    /// several statements in the *current* scope (from `reg a, b = ...`)
    Seq(Vec<Stmt>),
}

#[derive(Clone, Debug)]
pub enum Pat {
    Value(Expr),
    /// lo..hi (hi exclusive)
    Range(Expr, Expr),
    Default,
}

#[derive(Clone, Debug)]
pub struct Arm {
    pub pats: Vec<Pat>,
    pub body: Vec<Stmt>,
    pub line: usize,
}

#[derive(Clone, Debug)]
pub enum Init {
    Expr(Expr),
    List(Vec<Expr>),
}

#[derive(Clone, Debug)]
pub struct FnDef {
    pub name: String,
    pub params: Vec<(String, Ty)>,
    pub ret: Option<Ty>,
    /// second return value: `-> (u64, u64)`
    pub ret2: Option<Ty>,
    pub naked: bool,
    /// interrupt service routine: saves every register, returns with iretq / eret
    pub isr: bool,
    /// `extern fn`: implemented elsewhere (a C library), called with the C ABI
    pub extern_: bool,
    pub body: Vec<Stmt>,
    pub line: usize,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub ty: Ty,
    /// explicit `@ 0x18` offset (hardware register maps)
    pub at: Option<u64>,
}

#[derive(Clone, Debug)]
pub enum VecKey {
    Num(u64),     // x86 IDT vector: 32 => timer
    Name(String), // ARM exception kind: irq => timer
}

#[derive(Clone, Debug)]
pub enum Item {
    Struct { name: String, fields: Vec<Field>, line: usize },
    Vectors { entries: Vec<(VecKey, String, usize)> },
    /// `enum Color: u8 { Red, Green = 5, Blue }` -> Color.Red == 0, Color.Blue == 6
    Enum { name: String, ty: Option<Ty>, variants: Vec<(String, Option<Expr>)>, line: usize },
    /// `link "-framework", "AppKit";` — tell the linker what to link with
    Link { args: Vec<String>, line: usize },
    /// `static_assert(cond, "message");` — checked at compile time
    StaticAssert { cond: Expr, msg: String, line: usize },
    Const { name: String, ty: Option<Ty>, value: Expr, line: usize },
    /// `extern static`: the symbol comes from elsewhere (boot stub, linker script)
    Static { name: String, ty: Ty, init: Option<Init>, extern_: bool, line: usize },
    Fn(FnDef),
}
