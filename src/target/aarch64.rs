//! AArch64 backend.
//!
//!   Ore   r0 r1 r2 r3 r4 r5 | r6  r7  r8  r9  r10 r11 | acc tmp | scratch
//!   arm   x0 x1 x2 x3 x4 x5 | x19 x20 x21 x22 x23 x24 | x9  x10 | x11 x12
//!
//! ARM quirks hidden behind the vocabulary:
//!   * 3-operand instructions: `dst = dst op rhs` becomes `op dst, dst, rhs`
//!   * immediates are small (add/sub/cmp: 12 bits), big ones are built with
//!     movz/movk/movn into a scratch register
//!   * no memory operands in arithmetic — only ldr/str touch memory
//!   * globals are reached with adrp + :lo12: (PC-relative pages)
//!   * the stack pointer must stay 16-byte aligned, so `push` moves sp by 16
//!   * calls (`bl`) overwrite x30, so every non-naked function saves x29/x30

use super::*;

pub struct Arm {
    pub os: Os,
}

const VREGS: [&str; 12] = ["x0", "x1", "x2", "x3", "x4", "x5", "x19", "x20", "x21", "x22", "x23", "x24"];
const S1: &str = "x11";
const S2: &str = "x12";
/// caller-saved registers (+ x18, x30) an exception handler must preserve
const ISR_SAVE: [&str; 20] = [
    "x0", "x1", "x2", "x3", "x4", "x5", "x6", "x7", "x8", "x9", "x10", "x11", "x12", "x13", "x14", "x15", "x16",
    "x17", "x18", "x30",
];

fn w(r: &str) -> String {
    match r {
        "sp" => "wsp".into(),
        "xzr" => "wzr".into(),
        _ => format!("w{}", &r[1..]),
    }
}

fn cc(c: Cc, signed: bool) -> &'static str {
    match (c, signed) {
        (Cc::Eq, _) => "eq",
        (Cc::Ne, _) => "ne",
        (Cc::Lt, true) => "lt",
        (Cc::Le, true) => "le",
        (Cc::Gt, true) => "gt",
        (Cc::Ge, true) => "ge",
        (Cc::Lt, false) => "lo",
        (Cc::Le, false) => "ls",
        (Cc::Gt, false) => "hi",
        (Cc::Ge, false) => "hs",
    }
}

impl Arm {
    /// Return a register holding `rhs` (materializing immediates into `scratch`).
    fn reg(&self, o: &mut Out, rhs: &Opnd, scratch: &str) -> String {
        match rhs {
            Opnd::R(r) => r.clone(),
            Opnd::I(v) => {
                self.mov_imm(o, scratch, *v);
                scratch.to_string()
            }
        }
    }

    /// Turn an Addr into an operand string. Returns (operand, unscaled?).
    fn mem(&self, o: &mut Out, a: &Addr, size: u8) -> (String, bool) {
        let (base, off) = match a {
            Addr::Sym(s, off) => {
                self.lea_sym(o, S2, s);
                (S2.to_string(), *off)
            }
            Addr::Base(b, off) => (b.clone(), *off),
        };
        let size = size as i64;
        if off == 0 {
            (format!("[{base}]"), false)
        } else if off > 0 && off % size == 0 && off / size < 4096 {
            (format!("[{base}, #{off}]"), false)
        } else if (-256..256).contains(&off) {
            (format!("[{base}, #{off}]"), true)
        } else {
            self.mov_imm(o, S1, off);
            ins(o, format!("add {S2}, {base}, {S1}"));
            (format!("[{S2}]"), false)
        }
    }
}

impl Target for Arm {
    fn arch(&self) -> Arch {
        Arch::Aarch64
    }
    fn os(&self) -> Os {
        self.os
    }
    fn extern_sym(&self, name: &str) -> String {
        match self.os {
            Os::MacOs => format!("_{name}"), // Mach-O C symbols start with `_`
            Os::Bare | Os::Linux => name.to_string(),
        }
    }
    fn section(&self, s: Section) -> &'static str {
        match (self.os, s) {
            (Os::Bare | Os::Linux, Section::Data) => ".data",
            (Os::Bare | Os::Linux, Section::Bss) => ".bss",
            (Os::Bare | Os::Linux, _) => ".section .rodata",
            (Os::MacOs, Section::Data | Section::Bss) => ".data",
            (Os::MacOs, Section::Rodata) => ".section __TEXT,__const",
            // addresses need rebasing when the program loads (ASLR): keep them in __DATA
            (Os::MacOs, Section::Tables) => ".section __DATA,__const",
        }
    }
    fn syscall(&self, o: &mut Out, n: i64) -> Result<(), String> {
        match self.os {
            Os::Bare => Err(NO_OS.into()),
            Os::MacOs => {
                self.mov_imm(o, "x16", n);
                ins(o, "svc #0x80                     // trap into the XNU kernel");
                ins(o, "b.cc 1f                       // carry clear = success");
                ins(o, "neg x0, x0                    // error: return -errno");
                o.push("1:".into());
                ins(o, "mov x9, x0");
                Ok(())
            }
            Os::Linux => {
                self.mov_imm(o, "x8", n);
                ins(o, "svc #0                        // trap into the Linux kernel; -errno on failure");
                ins(o, "mov x9, x0");
                Ok(())
            }
        }
    }
    fn atomic(&self, o: &mut Out, op: AtomicOp) {
        // value/expected in x9, pointer in x10; load-exclusive / store-exclusive retry loops
        match op {
            AtomicOp::Add | AtomicOp::Swap => {
                o.push("1:".into());
                ins(o, "ldaxr x11, [x10]              // load-acquire exclusive: old value");
                let src = if op == AtomicOp::Add {
                    ins(o, "add x12, x11, x9");
                    "x12"
                } else {
                    "x9"
                };
                ins(o, format!("stlxr w13, {src}, [x10]          // store-release exclusive: w13 = 1 if we lost the race"));
                ins(o, "cbnz w13, 1b                  // ... then retry");
                ins(o, "mov x9, x11");
            }
            AtomicOp::Cas => {
                o.push("1:".into());
                ins(o, "ldaxr x11, [x10]");
                ins(o, "cmp x11, x9");
                ins(o, "b.ne 2f                       // not the expected value: give up");
                ins(o, "stlxr w13, x12, [x10]");
                ins(o, "cbnz w13, 1b");
                o.push("2:".into());
                ins(o, "mov x9, x11");
            }
            AtomicOp::Load => ins(o, "ldar x9, [x10]                // load-acquire"),
            AtomicOp::Store => ins(o, "stlr x9, [x10]                // store-release"),
        }
    }
    fn cas_new_reg(&self) -> &'static str {
        "x12"
    }
    fn pause(&self, o: &mut Out) {
        ins(o, "yield");
    }
    fn comment(&self) -> &'static str {
        "//"
    }
    fn header(&self) -> &'static str {
        ""
    }
    fn vreg(&self, i: usize) -> &'static str {
        VREGS[i]
    }
    fn acc(&self) -> &'static str {
        "x9"
    }
    fn tmp(&self) -> &'static str {
        "x10"
    }
    fn sp(&self) -> &'static str {
        "sp"
    }
    fn ret_reg(&self) -> &'static str {
        "x0"
    }
    fn ret2_reg(&self) -> &'static str {
        "x1"
    }
    fn push_size(&self) -> i64 {
        16
    }
    fn is_phys(&self, r: &str) -> bool {
        if r == "sp" || r == "xzr" {
            return true;
        }
        matches!(r.strip_prefix('x').and_then(|n| n.parse::<u32>().ok()), Some(n) if n <= 30 && r == format!("x{n}"))
    }

    fn mov(&self, o: &mut Out, dst: &str, src: &str) {
        if dst != src {
            ins(o, format!("mov {dst}, {src}"));
        }
    }
    fn mov_imm(&self, o: &mut Out, dst: &str, v: i64) {
        let u = v as u64;
        let chunks: Vec<u64> = (0..4).map(|i| (u >> (16 * i)) & 0xffff).collect();
        let nonzero = chunks.iter().filter(|&&c| c != 0).count();
        let nonffff = chunks.iter().filter(|&&c| c != 0xffff).count();
        if nonzero == 0 {
            ins(o, format!("mov {dst}, #0"));
        } else if nonffff < nonzero {
            // mostly ones (negative numbers): movn + movk
            let mut first = true;
            for (i, &c) in chunks.iter().enumerate() {
                if c == 0xffff && !(first && i == 3) {
                    continue;
                }
                if first {
                    ins(o, format!("movn {dst}, #0x{:x}, lsl #{}", !c & 0xffff, 16 * i));
                    first = false;
                } else {
                    ins(o, format!("movk {dst}, #0x{c:x}, lsl #{}", 16 * i));
                }
            }
            if first {
                ins(o, format!("movn {dst}, #0")); // all ones (-1)
            }
        } else {
            let mut first = true;
            for (i, &c) in chunks.iter().enumerate() {
                if c == 0 {
                    continue;
                }
                let op = if first { "movz" } else { "movk" };
                first = false;
                if i == 0 {
                    ins(o, format!("{op} {dst}, #{}", imm(c as i64)));
                } else {
                    ins(o, format!("{op} {dst}, #0x{c:x}, lsl #{}", 16 * i));
                }
            }
        }
    }
    fn lea_sym(&self, o: &mut Out, dst: &str, sym: &str) {
        match self.os {
            Os::Bare | Os::Linux => {
                ins(o, format!("adrp {dst}, {sym}"));
                ins(o, format!("add {dst}, {dst}, :lo12:{sym}"));
            }
            Os::MacOs => {
                ins(o, format!("adrp {dst}, {sym}@PAGE"));
                ins(o, format!("add {dst}, {dst}, {sym}@PAGEOFF"));
            }
        }
    }
    fn lea_sp(&self, o: &mut Out, dst: &str, off: i64) {
        if (0..4096).contains(&off) {
            ins(o, format!("add {dst}, sp, #{off}"));
        } else {
            self.mov_imm(o, S1, off);
            ins(o, format!("add {dst}, sp, {S1}"));
        }
    }
    fn load(&self, o: &mut Out, dst: &str, a: &Addr, wd: Width) {
        let (m, unscaled) = self.mem(o, a, wd.bytes);
        let u = if unscaled { "ldur" } else { "ldr" };
        let s = match (wd.bytes, wd.signed) {
            (8, _) => format!("{u} {dst}, {m}"),
            (4, false) => format!("{u} {}, {m}", w(dst)),
            (4, true) => format!("{u}sw {dst}, {m}"),
            (2, false) => format!("{u}h {}, {m}", w(dst)),
            (2, true) => format!("{u}sh {dst}, {m}"),
            (_, false) => format!("{u}b {}, {m}", w(dst)),
            (_, true) => format!("{u}sb {dst}, {m}"),
        };
        ins(o, s);
    }
    fn store(&self, o: &mut Out, src: &str, a: &Addr, wd: Width) {
        let (m, unscaled) = self.mem(o, a, wd.bytes);
        let u = if unscaled { "stur" } else { "str" };
        let s = match wd.bytes {
            8 => format!("{u} {src}, {m}"),
            4 => format!("{u} {}, {m}", w(src)),
            2 => format!("{u}h {}, {m}", w(src)),
            _ => format!("{u}b {}, {m}", w(src)),
        };
        ins(o, s);
    }
    fn binop(&self, o: &mut Out, op: Op, dst: &str, rhs: &Opnd, signed: bool) {
        // immediate forms ARM can encode directly
        if let Opnd::I(v) = *rhs {
            match op {
                Op::Add | Op::Sub if (-4095..4096).contains(&v) => {
                    let (m, v) = match (op, v < 0) {
                        (Op::Add, false) | (Op::Sub, true) => ("add", v.abs()),
                        _ => ("sub", v.abs()),
                    };
                    ins(o, format!("{m} {dst}, {dst}, #{}", imm(v)));
                    return;
                }
                Op::Shl | Op::Shr => {
                    let m = match (op, signed) {
                        (Op::Shl, _) => "lsl",
                        (_, true) => "asr",
                        _ => "lsr",
                    };
                    ins(o, format!("{m} {dst}, {dst}, #{}", v & 63));
                    return;
                }
                _ => {}
            }
        }
        let r = self.reg(o, rhs, S1);
        match op {
            Op::Rem => {
                let d = if signed { "sdiv" } else { "udiv" };
                ins(o, format!("{d} {S2}, {dst}, {r}"));
                ins(o, format!("msub {dst}, {S2}, {r}, {dst}"));
            }
            _ => {
                let m = match (op, signed) {
                    (Op::Add, _) => "add",
                    (Op::Sub, _) => "sub",
                    (Op::Mul, _) => "mul",
                    (Op::Div, true) => "sdiv",
                    (Op::Div, false) => "udiv",
                    (Op::And, _) => "and",
                    (Op::Or, _) => "orr",
                    (Op::Xor, _) => "eor",
                    (Op::Shl, _) => "lsl",
                    (Op::Shr, true) => "asr",
                    (Op::Shr, false) => "lsr",
                    (Op::Rem, _) => unreachable!(),
                };
                ins(o, format!("{m} {dst}, {dst}, {r}"));
            }
        }
    }
    fn neg(&self, o: &mut Out, r: &str) {
        ins(o, format!("neg {r}, {r}"));
    }
    fn not(&self, o: &mut Out, r: &str) {
        ins(o, format!("mvn {r}, {r}"));
    }
    fn extend(&self, o: &mut Out, r: &str, wd: Width) {
        let s = match (wd.bytes, wd.signed) {
            (8, _) => return,
            (4, false) => format!("mov {0}, {0}", w(r)),
            (2, false) => format!("and {r}, {r}, #0xffff"),
            (_, false) => format!("and {r}, {r}, #0xff"),
            (4, true) => format!("sxtw {r}, {}", w(r)),
            (2, true) => format!("sxth {r}, {}", w(r)),
            (_, true) => format!("sxtb {r}, {}", w(r)),
        };
        ins(o, s);
    }
    fn cmp(&self, o: &mut Out, a: &str, b: &Opnd) {
        match *b {
            Opnd::I(v) if (0..4096).contains(&v) => ins(o, format!("cmp {a}, #{}", imm(v))),
            Opnd::I(v) if (-4095..0).contains(&v) => ins(o, format!("cmn {a}, #{}", imm(-v))),
            _ => {
                let r = self.reg(o, b, S1);
                ins(o, format!("cmp {a}, {r}"));
            }
        }
    }
    fn jcc(&self, o: &mut Out, c: Cc, signed: bool, label: &str) {
        ins(o, format!("b.{} {label}", cc(c, signed)));
    }
    fn setcc(&self, o: &mut Out, dst: &str, c: Cc, signed: bool) {
        ins(o, format!("cset {dst}, {}", cc(c, signed)));
    }
    fn jmp(&self, o: &mut Out, label: &str) {
        ins(o, format!("b {label}"));
    }
    fn call(&self, o: &mut Out, name: &str) {
        ins(o, format!("bl {name}"));
    }
    fn push(&self, o: &mut Out, r: &str) {
        ins(o, format!("str {r}, [sp, #-16]!"));
    }
    fn pop(&self, o: &mut Out, r: &str) {
        ins(o, format!("ldr {r}, [sp], #16"));
    }
    fn prologue(&self, o: &mut Out, saved: &[&str], frame: i64) {
        ins(o, "stp x29, x30, [sp, #-16]!");
        ins(o, "mov x29, sp");
        for pair in saved.chunks(2) {
            match pair {
                [a, b] => ins(o, format!("stp {a}, {b}, [sp, #-16]!")),
                [a] => ins(o, format!("str {a}, [sp, #-16]!")),
                _ => unreachable!(),
            }
        }
        if frame > 0 {
            ins(o, format!("sub sp, sp, #{frame}"));
        }
    }
    fn epilogue(&self, o: &mut Out, saved: &[&str], frame: i64) {
        if frame > 0 {
            ins(o, format!("add sp, sp, #{frame}"));
        }
        for pair in saved.chunks(2).rev() {
            match pair {
                [a, b] => ins(o, format!("ldp {a}, {b}, [sp], #16")),
                [a] => ins(o, format!("ldr {a}, [sp], #16")),
                _ => unreachable!(),
            }
        }
        ins(o, "ldp x29, x30, [sp], #16");
    }
    fn ret(&self, o: &mut Out) {
        ins(o, "ret");
    }
    fn call_reg(&self, o: &mut Out, r: &str) {
        ins(o, format!("blr {r}"));
    }

    // ARM only sets flags with the `s` variants: adds, subs, ands
    fn binop_flags(&self, o: &mut Out, op: Op, dst: &str, rhs: &Opnd) {
        match (op, rhs) {
            (Op::Add | Op::Sub, Opnd::I(v)) if (-4095..4096).contains(v) => {
                let m = match (op, *v < 0) {
                    (Op::Add, false) | (Op::Sub, true) => "adds",
                    _ => "subs",
                };
                ins(o, format!("{m} {dst}, {dst}, #{}", imm(v.abs())));
            }
            _ => {
                let r = self.reg(o, rhs, S1);
                let m = match op {
                    Op::Add => "adds",
                    Op::Sub => "subs",
                    _ => "ands",
                };
                ins(o, format!("{m} {dst}, {dst}, {r}"));
            }
        }
    }
    fn test(&self, o: &mut Out, a: &str, b: &Opnd) {
        let r = self.reg(o, b, S1);
        ins(o, format!("tst {a}, {r}"));
    }
    fn jflag(&self, o: &mut Out, flag: Flag, src: FlagSrc, when: bool, label: &str) {
        let (t, f) = match flag {
            Flag::Zero => ("eq", "ne"),
            Flag::Negative => ("mi", "pl"),
            // ARM's C flag after a subtraction means "NO borrow" — the opposite
            // of x86. Ore's `carry` always means carry-out / borrow, so flip it.
            Flag::Carry if src == FlagSrc::Sub => ("cc", "cs"),
            Flag::Carry => ("cs", "cc"),
            Flag::Overflow => ("vs", "vc"),
            Flag::Below => ("lo", "hs"),
            Flag::Above => ("hi", "ls"),
            Flag::Less => ("lt", "ge"),
            Flag::Greater => ("gt", "le"),
        };
        let note = if flag == Flag::Carry && src == FlagSrc::Sub { "          // borrow = C clear on ARM" } else { "" };
        ins(o, format!("b.{} {label}{note}", if when { t } else { f }));
    }

    fn isr_entry(&self, o: &mut Out, err: bool) -> Result<(), String> {
        if err {
            return Err("ARM exceptions push no error code; read the syndrome with mrs(\"esr_el1\")".into());
        }
        for pair in ISR_SAVE.chunks(2) {
            ins(o, format!("stp {}, {}, [sp, #-16]!", pair[0], pair[1]));
        }
        Ok(())
    }
    fn isr_exit(&self, o: &mut Out, _err: bool) {
        for pair in ISR_SAVE.chunks(2).rev() {
            ins(o, format!("ldp {}, {}, [sp], #16", pair[0], pair[1]));
        }
        ins(o, "eret");
    }
    fn vectors(&self, t: &mut Out, _d: &mut Out, entries: &[(crate::ast::VecKey, String)]) -> Result<(), String> {
        const KINDS: [&str; 4] = ["sync", "irq", "fiq", "serror"];
        const GROUPS: [&str; 4] = ["current EL, SP0", "current EL, SPx", "lower EL, AArch64", "lower EL, AArch32"];
        let mut slot: [Option<String>; 4] = Default::default();
        for (k, h) in entries {
            let i = match k {
                crate::ast::VecKey::Name(n) => KINDS
                    .iter()
                    .position(|x| x == n)
                    .ok_or(format!("ARM exception kinds are sync, irq, fiq, serror — not `{n}`"))?,
                crate::ast::VecKey::Num(v) => {
                    return Err(format!("ARM vectors are named (irq => {h}, sync => ...), not numbered ({v})"))
                }
            };
            slot[i] = Some(h.clone());
        }
        t.push(String::new());
        t.push("// ---- exception vector table for VBAR_EL1: 4 groups x 4 kinds, 128 bytes per slot ----".into());
        t.push("    .balign 2048".into());
        t.push("__ore_vectors:".into());
        for (g, gname) in GROUPS.iter().enumerate() {
            for (k, kname) in KINDS.iter().enumerate() {
                let target = match (&slot[k], g) {
                    (Some(h), 0 | 1) => h.clone(),
                    _ => "__ore_unhandled".to_string(),
                };
                ins(t, ".balign 128");
                ins(t, format!("b {target}                  // {gname}: {kname}"));
            }
        }
        t.push("__ore_unhandled:".into());
        ins(t, "wfe");
        ins(t, "b __ore_unhandled");
        t.push("    .global __ore_vectors_init".into());
        t.push("    .balign 4".into());
        t.push("__ore_vectors_init:                 // boot stub calls this before main".into());
        self.lea_sym(t, "x9", "__ore_vectors");
        ins(t, "msr vbar_el1, x9");
        ins(t, "isb");
        ins(t, "ret");
        Ok(())
    }

    fn jump_table(&self, o: &mut Out, table: &str) {
        self.lea_sym(o, "x10", table);
        ins(o, "ldr x10, [x10, x9, lsl #3]");
        ins(o, "br x10");
    }
    fn bit_extract(&self, o: &mut Out, lo: u32, w: u32) {
        if w >= 64 {
            return;
        }
        ins(o, format!("ubfx x9, x9, #{lo}, #{w}        // unsigned bit-field extract"));
    }
    fn bit_insert(&self, o: &mut Out, dst: &str, lo: u32, w: u32) {
        if w >= 64 {
            self.mov(o, dst, "x9");
        } else {
            ins(o, format!("bfi {dst}, x9, #{lo}, #{w}      // bit-field insert"));
        }
    }
    fn bitop(&self, o: &mut Out, op: BitOp) {
        match op {
            BitOp::Clz => ins(o, "clz x9, x9"),
            BitOp::Ctz => {
                ins(o, "rbit x9, x9                   // reverse the bits, then count leading zeros");
                ins(o, "clz x9, x9");
            }
            BitOp::Popcount => {
                // no scalar popcount instruction in base AArch64: the classic bit trick
                ins(o, "lsr x11, x9, #1               // popcount: pairs");
                ins(o, "and x11, x11, #0x5555555555555555");
                ins(o, "sub x9, x9, x11");
                ins(o, "and x11, x9, #0x3333333333333333   // nibbles");
                ins(o, "lsr x9, x9, #2");
                ins(o, "and x9, x9, #0x3333333333333333");
                ins(o, "add x9, x9, x11");
                ins(o, "add x9, x9, x9, lsr #4        // bytes");
                ins(o, "and x9, x9, #0x0f0f0f0f0f0f0f0f");
                ins(o, "mov x11, #0x0101010101010101  // sum the bytes with one multiply");
                ins(o, "mul x9, x9, x11");
                ins(o, "lsr x9, x9, #56");
            }
            BitOp::Bswap64 => ins(o, "rev x9, x9"),
            BitOp::Bswap32 => ins(o, "rev w9, w9"),
            BitOp::Bswap16 => {
                ins(o, "rev16 w9, w9");
                ins(o, "and x9, x9, #0xffff");
            }
        }
    }
    fn rotate(&self, o: &mut Out, left: bool, rhs: &Opnd) {
        // ARM only rotates right; rotate-left by n == rotate-right by 64-n
        match (rhs, left) {
            (Opnd::I(v), false) => ins(o, format!("ror x9, x9, #{}", v & 63)),
            (Opnd::I(v), true) => ins(o, format!("ror x9, x9, #{}       // rotl {} = ror {}", (64 - (v & 63)) & 63, v & 63, (64 - (v & 63)) & 63)),
            (Opnd::R(r), false) => ins(o, format!("ror x9, x9, {r}")),
            (Opnd::R(r), true) => {
                ins(o, format!("neg {S1}, {r}"));
                ins(o, format!("ror x9, x9, {S1}"));
            }
        }
    }

    fn irq(&self, o: &mut Out, enable: bool) {
        // DAIF bit 1 (I) masks IRQs
        ins(o, if enable { "msr daifclr, #2" } else { "msr daifset, #2" });
    }
    fn wait(&self, o: &mut Out) {
        ins(o, "wfi");
    }
    fn barrier(&self, o: &mut Out) {
        ins(o, "dsb sy");
    }
    fn cycles(&self, o: &mut Out) {
        ins(o, "isb");
        ins(o, "mrs x9, cntvct_el0");
    }
    fn sysreg_read(&self, o: &mut Out, name: &str) -> Result<(), String> {
        ins(o, format!("mrs x9, {name}"));
        Ok(())
    }
    fn sysreg_write(&self, o: &mut Out, name: &str) -> Result<(), String> {
        ins(o, format!("msr {name}, x9"));
        Ok(())
    }
}
