//! x86-64 backend (Intel syntax).
//!
//!   Ore   r0  r1  r2  r3  r4 r5 | r6  r7  r8  r9  r10 r11 | acc tmp | scratch
//!   x86   rdi rsi rdx rcx r8 r9 | rbx r12 r13 r14 r15 rbp | rax r11 | r10
//!
//! x86 quirks hidden behind the vocabulary:
//!   * 2-operand instructions: `dst = dst op rhs` maps 1:1
//!   * variable shifts need the count in `cl`  -> rcx is saved around them
//!   * div/idiv use rdx:rax                   -> rdx is saved around them
//!   * immediates are at most 32-bit (sign-extended) except in `movabs`

use super::*;

pub struct X86 {
    pub os: Os,
}

const VREGS: [&str; 12] = ["rdi", "rsi", "rdx", "rcx", "r8", "r9", "rbx", "r12", "r13", "r14", "r15", "rbp"];
const PHYS: [&str; 16] = [
    "rax", "rbx", "rcx", "rdx", "rsi", "rdi", "rbp", "rsp", "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15",
];
const SCRATCH: &str = "r10";
/// registers an interrupt handler must preserve beyond the callee-saved ones
const ISR_SAVE: [&str; 9] = ["rax", "rcx", "rdx", "rsi", "rdi", "r8", "r9", "r10", "r11"];

/// Sub-register name: sub("rax", 1) == "al"
fn sub(r: &str, bytes: u8) -> String {
    let idx = match bytes {
        1 => 0,
        2 => 1,
        4 => 2,
        _ => return r.to_string(),
    };
    let legacy: &[(&str, [&str; 3])] = &[
        ("rax", ["al", "ax", "eax"]),
        ("rbx", ["bl", "bx", "ebx"]),
        ("rcx", ["cl", "cx", "ecx"]),
        ("rdx", ["dl", "dx", "edx"]),
        ("rsi", ["sil", "si", "esi"]),
        ("rdi", ["dil", "di", "edi"]),
        ("rbp", ["bpl", "bp", "ebp"]),
        ("rsp", ["spl", "sp", "esp"]),
    ];
    if let Some((_, n)) = legacy.iter().find(|(n, _)| *n == r) {
        return n[idx].to_string();
    }
    format!("{r}{}", ["b", "w", "d"][idx])
}

fn kw(bytes: u8) -> &'static str {
    match bytes {
        1 => "byte",
        2 => "word",
        4 => "dword",
        _ => "qword",
    }
}

fn mem(a: &Addr) -> String {
    let off = |o: i64| match o {
        0 => String::new(),
        o if o > 0 => format!(" + {o}"),
        o => format!(" - {}", -(o as i128)),
    };
    match a {
        Addr::Base(b, o) => format!("[{b}{}]", off(*o)),
        Addr::Sym(s, o) => format!("[rip + {s}{}]", off(*o)),
    }
}

fn fits_i32(v: i64) -> bool {
    v >= i32::MIN as i64 && v <= i32::MAX as i64
}

fn cc(cc: Cc, signed: bool) -> &'static str {
    match (cc, signed) {
        (Cc::Eq, _) => "e",
        (Cc::Ne, _) => "ne",
        (Cc::Lt, true) => "l",
        (Cc::Le, true) => "le",
        (Cc::Gt, true) => "g",
        (Cc::Ge, true) => "ge",
        (Cc::Lt, false) => "b",
        (Cc::Le, false) => "be",
        (Cc::Gt, false) => "a",
        (Cc::Ge, false) => "ae",
    }
}

impl X86 {
    /// keep the low `w` bits of r
    fn mask_low(&self, o: &mut Out, r: &str, w: u32) {
        match w {
            64.. => {}
            32 => ins(o, format!("mov {0}, {0}", sub(r, 4))),
            0..=31 => ins(o, format!("and {r}, {}", imm((1i64 << w) - 1))),
            _ => {
                ins(o, format!("movabs {SCRATCH}, {}", imm(((1u64 << w) - 1) as i64)));
                ins(o, format!("and {r}, {SCRATCH}"));
            }
        }
    }
    /// Materialize an operand x86 can't encode inline (imm > 32 bits).
    fn opnd(&self, o: &mut Out, rhs: &Opnd) -> String {
        match rhs {
            Opnd::R(r) => r.clone(),
            Opnd::I(v) if fits_i32(*v) => imm(*v),
            Opnd::I(v) => {
                ins(o, format!("movabs {SCRATCH}, {}", imm(*v)));
                SCRATCH.to_string()
            }
        }
    }
    fn reg_opnd(&self, o: &mut Out, rhs: &Opnd) -> String {
        match rhs {
            Opnd::R(r) => r.clone(),
            Opnd::I(v) => {
                self.mov_imm_noflags(o, SCRATCH, *v);
                SCRATCH.to_string()
            }
        }
    }
    fn mov_imm_noflags(&self, o: &mut Out, dst: &str, v: i64) {
        if v >= 0 && v <= u32::MAX as i64 {
            ins(o, format!("mov {}, {}", sub(dst, 4), imm(v)));
        } else if fits_i32(v) {
            ins(o, format!("mov {dst}, {}", imm(v)));
        } else {
            ins(o, format!("movabs {dst}, {}", imm(v)));
        }
    }
}

impl Target for X86 {
    fn arch(&self) -> Arch {
        Arch::X86_64
    }
    fn os(&self) -> Os {
        self.os
    }
    fn syscall(&self, o: &mut Out, n: i64) -> Result<(), String> {
        match self.os {
            Os::Linux => {
                // Linux x86-64: number in rax, args in rdi rsi rdx r10 r8 r9;
                // Ore's r3 is rcx, which `syscall` overwrites (it holds the return rip)
                ins(o, "mov r10, rcx                  # 4th argument goes in r10 for syscalls");
                self.mov_imm(o, "rax", n);
                ins(o, "syscall                       # trap into the Linux kernel; -errno on failure");
                Ok(())
            }
            _ => Err(NO_OS.into()),
        }
    }
    fn call_extern(&self, o: &mut Out, sym: &str) {
        // C code expects rsp 16-byte aligned at the call; Ore keeps only 8.
        // rbx is callee-saved in C, so it holds the old rsp across the call.
        ins(o, "push rbx");
        ins(o, "mov rbx, rsp");
        ins(o, "and rsp, -16                  # align the stack for C");
        ins(o, "xor eax, eax                  # no vector registers used (varargs)");
        ins(o, format!("call {sym}"));
        ins(o, "mov rsp, rbx");
        ins(o, "pop rbx");
    }
    fn comment(&self) -> &'static str {
        "#"
    }
    fn header(&self) -> &'static str {
        ".intel_syntax noprefix"
    }
    fn vreg(&self, i: usize) -> &'static str {
        VREGS[i]
    }
    fn acc(&self) -> &'static str {
        "rax"
    }
    fn tmp(&self) -> &'static str {
        "r11"
    }
    fn sp(&self) -> &'static str {
        "rsp"
    }
    fn ret_reg(&self) -> &'static str {
        "rax"
    }
    fn ret2_reg(&self) -> &'static str {
        "rdx" // like div: quotient in rax, remainder in rdx
    }
    fn push_size(&self) -> i64 {
        8
    }
    fn is_phys(&self, r: &str) -> bool {
        PHYS.contains(&r)
    }

    fn mov(&self, o: &mut Out, dst: &str, src: &str) {
        if dst != src {
            ins(o, format!("mov {dst}, {src}"));
        }
    }
    fn mov_imm(&self, o: &mut Out, dst: &str, v: i64) {
        if v == 0 {
            let d = sub(dst, 4);
            ins(o, format!("xor {d}, {d}"));
        } else {
            self.mov_imm_noflags(o, dst, v);
        }
    }
    fn lea_sym(&self, o: &mut Out, dst: &str, sym: &str) {
        ins(o, format!("lea {dst}, [rip + {sym}]"));
    }
    fn lea_sp(&self, o: &mut Out, dst: &str, off: i64) {
        ins(o, format!("lea {dst}, {}", mem(&Addr::Base("rsp".into(), off))));
    }
    fn load(&self, o: &mut Out, dst: &str, a: &Addr, w: Width) {
        let m = mem(a);
        let k = kw(w.bytes);
        let s = match (w.bytes, w.signed) {
            (8, _) => format!("mov {dst}, qword ptr {m}"),
            (4, false) => format!("mov {}, dword ptr {m}", sub(dst, 4)),
            (4, true) => format!("movsxd {dst}, dword ptr {m}"),
            (_, false) => format!("movzx {dst}, {k} ptr {m}"),
            (_, true) => format!("movsx {dst}, {k} ptr {m}"),
        };
        ins(o, s);
    }
    fn store(&self, o: &mut Out, src: &str, a: &Addr, w: Width) {
        ins(o, format!("mov {} ptr {}, {}", kw(w.bytes), mem(a), sub(src, w.bytes)));
    }
    fn binop(&self, o: &mut Out, op: Op, dst: &str, rhs: &Opnd, signed: bool) {
        match op {
            Op::Add | Op::Sub | Op::And | Op::Or | Op::Xor => {
                let m = match op {
                    Op::Add => "add",
                    Op::Sub => "sub",
                    Op::And => "and",
                    Op::Or => "or",
                    _ => "xor",
                };
                let r = self.opnd(o, rhs);
                ins(o, format!("{m} {dst}, {r}"));
            }
            Op::Mul => match rhs {
                Opnd::I(v) if fits_i32(*v) => ins(o, format!("imul {dst}, {dst}, {}", imm(*v))),
                _ => {
                    let r = self.opnd(o, rhs);
                    ins(o, format!("imul {dst}, {r}"));
                }
            },
            Op::Shl | Op::Shr => {
                let m = match (op, signed) {
                    (Op::Shl, _) => "shl",
                    (_, true) => "sar",
                    _ => "shr",
                };
                match rhs {
                    Opnd::I(v) => ins(o, format!("{m} {dst}, {}", v & 63)),
                    Opnd::R(r) if r == "rcx" => ins(o, format!("{m} {dst}, cl")),
                    Opnd::R(r) => {
                        // shift count must live in cl
                        ins(o, "push rcx");
                        ins(o, format!("mov rcx, {r}"));
                        ins(o, format!("{m} {dst}, cl"));
                        ins(o, "pop rcx");
                    }
                }
            }
            Op::Div | Op::Rem => {
                // dividend must be rdx:rax; codegen guarantees dst == rax
                assert_eq!(dst, "rax", "x86 division needs the dividend in rax");
                let mut r = self.reg_opnd(o, rhs);
                if r == "rdx" {
                    ins(o, format!("mov {SCRATCH}, rdx"));
                    r = SCRATCH.to_string();
                }
                ins(o, "push rdx");
                if signed {
                    ins(o, "cqo");
                    ins(o, format!("idiv {r}"));
                } else {
                    ins(o, "xor edx, edx");
                    ins(o, format!("div {r}"));
                }
                if op == Op::Rem {
                    ins(o, "mov rax, rdx");
                }
                ins(o, "pop rdx");
            }
        }
    }
    fn neg(&self, o: &mut Out, r: &str) {
        ins(o, format!("neg {r}"));
    }
    fn not(&self, o: &mut Out, r: &str) {
        ins(o, format!("not {r}"));
    }
    fn extend(&self, o: &mut Out, r: &str, w: Width) {
        let s = match (w.bytes, w.signed) {
            (8, _) => return,
            (4, false) => format!("mov {0}, {0}", sub(r, 4)),
            (4, true) => format!("movsxd {r}, {}", sub(r, 4)),
            (b, false) => format!("movzx {}, {}", sub(r, 4), sub(r, b)),
            (b, true) => format!("movsx {r}, {}", sub(r, b)),
        };
        ins(o, s);
    }
    fn cmp(&self, o: &mut Out, a: &str, b: &Opnd) {
        let r = self.opnd(o, b);
        ins(o, format!("cmp {a}, {r}"));
    }
    fn jcc(&self, o: &mut Out, c: Cc, signed: bool, label: &str) {
        ins(o, format!("j{} {label}", cc(c, signed)));
    }
    fn setcc(&self, o: &mut Out, dst: &str, c: Cc, signed: bool) {
        ins(o, format!("set{} {}", cc(c, signed), sub(dst, 1)));
        ins(o, format!("movzx {}, {}", sub(dst, 4), sub(dst, 1)));
    }
    fn jmp(&self, o: &mut Out, label: &str) {
        ins(o, format!("jmp {label}"));
    }
    fn call(&self, o: &mut Out, name: &str) {
        ins(o, format!("call {name}"));
    }
    fn push(&self, o: &mut Out, r: &str) {
        ins(o, format!("push {r}"));
    }
    fn pop(&self, o: &mut Out, r: &str) {
        ins(o, format!("pop {r}"));
    }
    fn prologue(&self, o: &mut Out, saved: &[&str], frame: i64) {
        for r in saved {
            ins(o, format!("push {r}"));
        }
        if frame > 0 {
            ins(o, format!("sub rsp, {frame}"));
        }
    }
    fn epilogue(&self, o: &mut Out, saved: &[&str], frame: i64) {
        if frame > 0 {
            ins(o, format!("add rsp, {frame}"));
        }
        for r in saved.iter().rev() {
            ins(o, format!("pop {r}"));
        }
    }
    fn ret(&self, o: &mut Out) {
        ins(o, "ret");
    }
    fn call_reg(&self, o: &mut Out, r: &str) {
        ins(o, format!("call {r}"));
    }

    // x86 add/sub/and always set the flags, so these are the plain ops
    fn binop_flags(&self, o: &mut Out, op: Op, dst: &str, rhs: &Opnd) {
        self.binop(o, op, dst, rhs, false);
    }
    fn test(&self, o: &mut Out, a: &str, b: &Opnd) {
        let r = self.opnd(o, b);
        ins(o, format!("test {a}, {r}"));
    }
    fn jflag(&self, o: &mut Out, flag: Flag, _src: FlagSrc, when: bool, label: &str) {
        // x86 CF means "carry out" after add AND "borrow" after sub: one mnemonic each
        let (t, f) = match flag {
            Flag::Zero => ("e", "ne"),
            Flag::Negative => ("s", "ns"),
            Flag::Carry => ("c", "nc"),
            Flag::Overflow => ("o", "no"),
            Flag::Below => ("b", "ae"),
            Flag::Above => ("a", "be"),
            Flag::Less => ("l", "ge"),
            Flag::Greater => ("g", "le"),
        };
        ins(o, format!("j{} {label}", if when { t } else { f }));
    }

    fn isr_entry(&self, o: &mut Out, err: bool) -> Result<(), String> {
        // the CPU already pushed SS, RSP, RFLAGS, CS, RIP (+ error code)
        for r in ISR_SAVE {
            ins(o, format!("push {r}"));
        }
        if err {
            ins(o, format!("mov rdi, [rsp + {}]          # CPU-pushed error code -> r0", ISR_SAVE.len() * 8));
        }
        Ok(())
    }
    fn isr_exit(&self, o: &mut Out, err: bool) {
        for r in ISR_SAVE.iter().rev() {
            ins(o, format!("pop {r}"));
        }
        if err {
            ins(o, "add rsp, 8                    # drop the error code");
        }
        ins(o, "iretq");
    }
    fn vectors(&self, t: &mut Out, d: &mut Out, entries: &[(crate::ast::VecKey, String)]) -> Result<(), String> {
        t.push(String::new());
        t.push("# ---- interrupt vectors: fill IDT gates, then lidt (boot stub calls this before main) ----".into());
        t.push("    .global __ore_vectors_init".into());
        t.push("    .balign 4".into());
        t.push("__ore_vectors_init:".into());
        for (k, h) in entries {
            let v = match k {
                crate::ast::VecKey::Num(v) if *v < 256 => *v,
                crate::ast::VecKey::Num(v) => return Err(format!("x86 has 256 vectors (0..255), not {v}")),
                crate::ast::VecKey::Name(n) => return Err(format!("x86 vectors are numbers (e.g. 32 => {h}), not `{n}`")),
            };
            t.push(format!("    # vector {v} -> {h}"));
            ins(t, format!("lea rax, [rip + {h}]"));
            ins(t, format!("lea rdx, [rip + __ore_idt + {}]", v * 16));
            ins(t, "mov word ptr [rdx], ax           # handler address bits 0..15");
            ins(t, "mov word ptr [rdx + 2], 0x08     # code segment selector");
            ins(t, "mov word ptr [rdx + 4], 0x8E00   # present | ring 0 | interrupt gate");
            ins(t, "shr rax, 16");
            ins(t, "mov word ptr [rdx + 6], ax       # bits 16..31");
            ins(t, "shr rax, 16");
            ins(t, "mov dword ptr [rdx + 8], eax     # bits 32..63");
            ins(t, "mov dword ptr [rdx + 12], 0");
        }
        ins(t, "lidt [rip + __ore_idtr]");
        ins(t, "ret");
        d.push("    .balign 16".into());
        d.push("__ore_idtr:".into());
        ins(d, ".short 4095");
        ins(d, ".quad __ore_idt");
        d.push("    .balign 16".into());
        d.push("__ore_idt:                          # 256 gates x 16 bytes".into());
        ins(d, ".zero 4096");
        Ok(())
    }

    fn jump_table(&self, o: &mut Out, table: &str) {
        ins(o, format!("lea r11, [rip + {table}]"));
        ins(o, "jmp qword ptr [r11 + rax*8]");
    }
    fn bit_extract(&self, o: &mut Out, lo: u32, w: u32) {
        if lo > 0 {
            ins(o, format!("shr rax, {lo}"));
        }
        self.mask_low(o, "rax", w);
    }
    fn bit_insert(&self, o: &mut Out, dst: &str, lo: u32, w: u32) {
        let ones: u64 = if w >= 64 { u64::MAX } else { (1u64 << w) - 1 };
        let hole = !(ones << lo) as i64;
        self.mov_imm_noflags(o, SCRATCH, hole);
        ins(o, format!("and {dst}, {SCRATCH}            # clear bits {lo}..{}", lo + w));
        self.mask_low(o, "rax", w);
        if lo > 0 {
            ins(o, format!("shl rax, {lo}"));
        }
        ins(o, format!("or {dst}, rax"));
    }
    fn bitop(&self, o: &mut Out, op: BitOp) {
        match op {
            BitOp::Clz => {
                ins(o, format!("mov {SCRATCH}, -1"));
                ins(o, "bsr rax, rax                  # index of highest set bit; ZF=1 if input was 0");
                ins(o, format!("cmovz rax, {SCRATCH}"));
                ins(o, "neg rax");
                ins(o, "add rax, 63                   # clz = 63 - index (64 for 0)");
            }
            BitOp::Ctz => {
                ins(o, format!("mov {}, 64", sub(SCRATCH, 4)));
                ins(o, "bsf rax, rax                  # index of lowest set bit; ZF=1 if input was 0");
                ins(o, format!("cmovz rax, {SCRATCH}"));
            }
            BitOp::Popcount => ins(o, "popcnt rax, rax"),
            BitOp::Bswap64 => ins(o, "bswap rax"),
            BitOp::Bswap32 => ins(o, "bswap eax"),
            BitOp::Bswap16 => {
                ins(o, "rol ax, 8");
                ins(o, "movzx eax, ax");
            }
        }
    }
    fn rotate(&self, o: &mut Out, left: bool, rhs: &Opnd) {
        let m = if left { "rol" } else { "ror" };
        match rhs {
            Opnd::I(v) => ins(o, format!("{m} rax, {}", v & 63)),
            Opnd::R(r) if r == "rcx" => ins(o, format!("{m} rax, cl")),
            Opnd::R(r) => {
                ins(o, "push rcx");
                ins(o, format!("mov rcx, {r}"));
                ins(o, format!("{m} rax, cl"));
                ins(o, "pop rcx");
            }
        }
    }

    fn atomic(&self, o: &mut Out, op: AtomicOp) {
        // value/expected in rax, pointer in r11
        match op {
            AtomicOp::Add => ins(o, "lock xadd qword ptr [r11], rax   # rax = old value"),
            AtomicOp::Swap => ins(o, "xchg qword ptr [r11], rax        # xchg with memory is always locked"),
            AtomicOp::Cas => ins(o, "lock cmpxchg qword ptr [r11], r10   # if [r11] == rax: [r11] = r10; rax = old"),
            AtomicOp::Load => ins(o, "mov rax, qword ptr [r11]         # x86 loads are already acquire"),
            AtomicOp::Store => ins(o, "xchg qword ptr [r11], rax        # seq-cst store"),
        }
    }
    fn cas_new_reg(&self) -> &'static str {
        "r10"
    }
    fn pause(&self, o: &mut Out) {
        ins(o, "pause");
    }

    fn irq(&self, o: &mut Out, enable: bool) {
        ins(o, if enable { "sti" } else { "cli" });
    }
    fn wait(&self, o: &mut Out) {
        ins(o, "hlt");
    }
    fn barrier(&self, o: &mut Out) {
        ins(o, "mfence");
    }
    fn cycles(&self, o: &mut Out) {
        ins(o, "push rdx");
        ins(o, "rdtsc                         # edx:eax = time-stamp counter");
        ins(o, "shl rdx, 32");
        ins(o, "or rax, rdx");
        ins(o, "pop rdx");
    }

    fn port_out(&self, o: &mut Out, bytes: u8, port: &Opnd) -> Result<(), String> {
        let v = sub("rax", bytes);
        match port {
            Opnd::I(p) if (0..256).contains(p) => ins(o, format!("out {}, {v}", imm(*p))),
            _ => {
                ins(o, "push rdx");
                match port {
                    Opnd::I(p) => ins(o, format!("mov edx, {}", imm(*p))),
                    Opnd::R(r) => self.mov(o, "rdx", r),
                }
                ins(o, format!("out dx, {v}"));
                ins(o, "pop rdx");
            }
        }
        Ok(())
    }
    fn port_in(&self, o: &mut Out, bytes: u8, port: &Opnd) -> Result<(), String> {
        let v = sub("rax", bytes);
        match port {
            Opnd::I(p) if (0..256).contains(p) => ins(o, format!("in {v}, {}", imm(*p))),
            _ => {
                ins(o, "push rdx");
                match port {
                    Opnd::I(p) => ins(o, format!("mov edx, {}", imm(*p))),
                    Opnd::R(r) => self.mov(o, "rdx", r),
                }
                ins(o, format!("in {v}, dx"));
                ins(o, "pop rdx");
            }
        }
        if bytes < 4 {
            ins(o, format!("movzx eax, {v}"));
        }
        Ok(())
    }
}
