//! The target layer: one small "instruction vocabulary" that both CPUs
//! implement. The code generator only ever speaks in these terms, so every
//! Ore construct becomes a short, predictable sequence on either machine.
//!
//! The abstract machine the code generator sees:
//!   acc   — accumulator: every expression leaves its value here
//!   tmp   — second operand for binary operations
//!   r0–r5 — argument registers (caller-saved, clobbered by calls)
//!   r6–r11— callee-saved registers, used for `reg` variables
//!   sp    — stack pointer; `let` variables live at [sp + offset]
//! Each backend also keeps one or two private scratch registers for things
//! one CPU can do in one instruction and the other can't (big immediates,
//! memory-relative addresses, division remainders).

pub mod aarch64;
pub mod x86_64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Arch {
    X86_64,
    Aarch64,
}

impl Arch {
    pub fn parse(s: &str) -> Option<Arch> {
        match s {
            "x86" | "x86_64" | "x64" | "amd64" => Some(Arch::X86_64),
            "arm" | "arm64" | "aarch64" => Some(Arch::Aarch64),
            _ => None,
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            Arch::X86_64 => "x86",
            Arch::Aarch64 => "arm",
        }
    }
    pub fn clang_target(self) -> &'static str {
        match self {
            Arch::X86_64 => "x86_64-unknown-none-elf",
            Arch::Aarch64 => "aarch64-unknown-none-elf",
        }
    }
}

/// Where the program runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Os {
    /// no OS: we boot the machine ourselves (QEMU)
    Bare,
    /// a normal macOS process (native arm64 Mach-O)
    MacOs,
    /// a normal Linux process (ELF, linked against libc)
    Linux,
}

/// A compile target: CPU + OS.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Platform {
    pub arch: Arch,
    pub os: Os,
}

impl Platform {
    pub fn parse(s: &str) -> Option<Platform> {
        Some(match s {
            "arm-macos" | "arm64-macos" | "macos" | "mac" => Platform { arch: Arch::Aarch64, os: Os::MacOs },
            "x86-linux" | "x86_64-linux" | "amd64-linux" | "linux" => Platform { arch: Arch::X86_64, os: Os::Linux },
            "arm-linux" | "arm64-linux" | "aarch64-linux" => Platform { arch: Arch::Aarch64, os: Os::Linux },
            _ => Platform { arch: Arch::parse(s)?, os: Os::Bare },
        })
    }
    pub fn short(self) -> &'static str {
        match (self.arch, self.os) {
            (Arch::X86_64, Os::Bare) => "x86",
            (Arch::Aarch64, Os::Bare) => "arm",
            (Arch::Aarch64, Os::MacOs) => "arm-macos",
            (Arch::X86_64, Os::MacOs) => "x86-macos",
            (Arch::X86_64, Os::Linux) => "x86-linux",
            (Arch::Aarch64, Os::Linux) => "arm-linux",
        }
    }
    /// Does `#[name]` select this platform? None if `name` is unknown.
    pub fn matches_attr(self, name: &str) -> Option<bool> {
        if let Some(a) = Arch::parse(name) {
            return Some(a == self.arch);
        }
        match name {
            "bare" => Some(self.os == Os::Bare),
            "macos" => Some(self.os == Os::MacOs),
            "linux" => Some(self.os == Os::Linux),
            "hosted" => Some(self.os != Os::Bare),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Section {
    Data,
    Bss,
    /// read-only bytes (strings)
    Rodata,
    /// read-only data holding addresses (jump tables) — must be relocatable
    Tables,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AtomicOp {
    /// acc = old [tmp]; [tmp] += acc
    Add,
    /// acc = old [tmp]; [tmp] = acc
    Swap,
    /// acc(expected) — if [tmp] == acc then [tmp] = cas_new_reg; acc = old
    Cas,
    /// acc = [tmp] (acquire)
    Load,
    /// [tmp] = acc (release / seq-cst)
    Store,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Width {
    pub bytes: u8,
    pub signed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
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
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cc {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Cc {
    pub fn negate(self) -> Cc {
        match self {
            Cc::Eq => Cc::Ne,
            Cc::Ne => Cc::Eq,
            Cc::Lt => Cc::Ge,
            Cc::Ge => Cc::Lt,
            Cc::Gt => Cc::Le,
            Cc::Le => Cc::Gt,
        }
    }
}

/// What kind of instruction last set the CPU flags. It matters because
/// the *meaning* of the carry flag differs: x86 sets CF on borrow after a
/// subtraction, ARM clears C on borrow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FlagSrc {
    Add,   // x += y
    Sub,   // x -= y, cmp a, b
    Logic, // x &= y, test a, b
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Flag {
    Zero,
    Carry,
    Overflow,
    Negative,
    Below,   // unsigned <   (after cmp)
    Above,   // unsigned >
    Less,    // signed <
    Greater, // signed >
}

impl Flag {
    pub fn parse(s: &str) -> Option<Flag> {
        Some(match s {
            "zero" => Flag::Zero,
            "carry" => Flag::Carry,
            "overflow" => Flag::Overflow,
            "negative" => Flag::Negative,
            "below" => Flag::Below,
            "above" => Flag::Above,
            "less" => Flag::Less,
            "greater" => Flag::Greater,
            _ => return None,
        })
    }
    /// Is this flag meaningful after `src`?
    pub fn valid_after(self, src: FlagSrc) -> bool {
        match self {
            Flag::Zero | Flag::Negative => true,
            Flag::Carry | Flag::Overflow => src != FlagSrc::Logic,
            _ => src == FlagSrc::Sub,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BitOp {
    Clz,
    Ctz,
    Popcount,
    Bswap16,
    Bswap32,
    Bswap64,
}

/// Right-hand operand: a register or an immediate.
#[derive(Clone, Debug)]
pub enum Opnd {
    R(String),
    I(i64),
}

/// A memory address.
#[derive(Clone, Debug)]
pub enum Addr {
    /// [base + off]
    Base(String, i64),
    /// a global symbol + off
    Sym(String, i64),
}

pub type Out = Vec<String>;

pub fn ins(o: &mut Out, s: impl AsRef<str>) {
    o.push(format!("    {}", s.as_ref()));
}

pub fn imm(v: i64) -> String {
    if (0..256).contains(&v) {
        format!("{v}")
    } else if v < 0 && v > -256 {
        format!("{v}")
    } else {
        format!("0x{:x}", v as u64)
    }
}

pub trait Target {
    fn arch(&self) -> Arch;
    fn os(&self) -> Os {
        Os::Bare
    }
    /// the linker name of a C function (`extern fn`)
    fn extern_sym(&self, name: &str) -> String {
        name.to_string()
    }
    fn section(&self, s: Section) -> &'static str {
        match s {
            Section::Data => ".data",
            Section::Bss => ".bss",
            Section::Rodata | Section::Tables => ".section .rodata",
        }
    }
    /// raw system call number `n`, arguments already in r0..r5 -> result in acc
    fn syscall(&self, _o: &mut Out, _n: i64) -> Result<(), String> {
        Err(NO_OS.into())
    }
    /// call a C function (`extern fn`); args already in r0..r5
    fn call_extern(&self, o: &mut Out, sym: &str) {
        self.call(o, sym);
    }
    fn atomic(&self, o: &mut Out, op: AtomicOp);
    /// register holding the new value for AtomicOp::Cas
    fn cas_new_reg(&self) -> &'static str;
    /// spin-wait hint
    fn pause(&self, o: &mut Out);
    /// assembler comment marker
    fn comment(&self) -> &'static str;
    fn header(&self) -> &'static str;

    /// Ore virtual register r0..r11 -> physical register name
    fn vreg(&self, i: usize) -> &'static str;
    fn acc(&self) -> &'static str;
    fn tmp(&self) -> &'static str;
    fn sp(&self) -> &'static str;
    fn ret_reg(&self) -> &'static str;
    /// second return value (`return q, r;`)
    fn ret2_reg(&self) -> &'static str;
    /// bytes one `push` moves the stack pointer by
    fn push_size(&self) -> i64;
    fn is_phys(&self, r: &str) -> bool;

    fn mov(&self, o: &mut Out, dst: &str, src: &str);
    fn mov_imm(&self, o: &mut Out, dst: &str, v: i64);
    fn lea_sym(&self, o: &mut Out, dst: &str, sym: &str);
    /// dst = sp + off
    fn lea_sp(&self, o: &mut Out, dst: &str, off: i64);
    fn load(&self, o: &mut Out, dst: &str, a: &Addr, w: Width);
    fn store(&self, o: &mut Out, src: &str, a: &Addr, w: Width);
    /// dst = dst <op> rhs
    fn binop(&self, o: &mut Out, op: Op, dst: &str, rhs: &Opnd, signed: bool);
    fn neg(&self, o: &mut Out, r: &str);
    fn not(&self, o: &mut Out, r: &str);
    /// Zero/sign-extend the low `w.bytes` of r to 64 bits.
    fn extend(&self, o: &mut Out, r: &str, w: Width);
    fn cmp(&self, o: &mut Out, a: &str, b: &Opnd);
    fn jcc(&self, o: &mut Out, cc: Cc, signed: bool, label: &str);
    fn setcc(&self, o: &mut Out, dst: &str, cc: Cc, signed: bool);
    fn jmp(&self, o: &mut Out, label: &str);
    fn call(&self, o: &mut Out, name: &str);
    fn push(&self, o: &mut Out, r: &str);
    fn pop(&self, o: &mut Out, r: &str);
    fn prologue(&self, o: &mut Out, saved: &[&str], frame: i64);
    /// undo the prologue (without returning)
    fn epilogue(&self, o: &mut Out, saved: &[&str], frame: i64);
    fn ret(&self, o: &mut Out);
    /// call the address held in a register
    fn call_reg(&self, o: &mut Out, r: &str);

    // ---- flags
    /// dst = dst op rhs, and set the CPU flags (op is Add, Sub or And)
    fn binop_flags(&self, o: &mut Out, op: Op, dst: &str, rhs: &Opnd);
    /// flags from a & b
    fn test(&self, o: &mut Out, a: &str, b: &Opnd);
    /// jump to label if `flag` is `when` (true/false)
    fn jflag(&self, o: &mut Out, flag: Flag, src: FlagSrc, when: bool, label: &str);

    // ---- interrupts
    /// save every register Ore code may clobber; if `err`, load the
    /// CPU-pushed error code into r0
    fn isr_entry(&self, o: &mut Out, err: bool) -> Result<(), String>;
    /// restore and return from the interrupt
    fn isr_exit(&self, o: &mut Out, err: bool);
    /// Emit the vector table + `__ore_vectors_init`, which the boot stub calls
    /// before main. Entries are (key, isr symbol).
    fn vectors(&self, text: &mut Out, data: &mut Out, entries: &[(crate::ast::VecKey, String)]) -> Result<(), String>;

    // ---- match / bits
    /// jump to the address in table[acc] (acc already range-checked)
    fn jump_table(&self, o: &mut Out, table: &str);
    /// acc = bits lo..lo+w of acc
    fn bit_extract(&self, o: &mut Out, lo: u32, w: u32);
    /// bits lo..lo+w of dst = low w bits of acc
    fn bit_insert(&self, o: &mut Out, dst: &str, lo: u32, w: u32);
    fn bitop(&self, o: &mut Out, op: BitOp);
    /// acc = rotate acc left/right by rhs
    fn rotate(&self, o: &mut Out, left: bool, rhs: &Opnd);

    // ---- intrinsics
    fn irq(&self, o: &mut Out, enable: bool);
    /// sleep until the next interrupt
    fn wait(&self, o: &mut Out);
    fn barrier(&self, o: &mut Out);
    /// cycle/tick counter -> acc
    fn cycles(&self, o: &mut Out);
    fn sysreg_read(&self, _o: &mut Out, _name: &str) -> Result<(), String> {
        Err("mrs() reads ARM system registers; it doesn't exist on x86".into())
    }
    fn sysreg_write(&self, _o: &mut Out, _name: &str) -> Result<(), String> {
        Err("msr() writes ARM system registers; it doesn't exist on x86".into())
    }

    /// x86 `out`: value is in acc
    fn port_out(&self, _o: &mut Out, _bytes: u8, _port: &Opnd) -> Result<(), String> {
        Err("I/O ports exist only on x86; on ARM devices are memory-mapped (write u32[ADDR] = value)".into())
    }
    /// x86 `in`: result goes to acc
    fn port_in(&self, _o: &mut Out, _bytes: u8, _port: &Opnd) -> Result<(), String> {
        Err("I/O ports exist only on x86; on ARM devices are memory-mapped (read u32[ADDR])".into())
    }
}

pub const NO_OS: &str =
    "syscall() needs an operating system: build with --target arm-macos, x86-linux or arm-linux (on bare metal, *you* are the OS: use isr + vectors)";

pub fn for_arch(a: Arch) -> Box<dyn Target> {
    for_platform(Platform { arch: a, os: Os::Bare })
}

pub fn for_platform(p: Platform) -> Box<dyn Target> {
    match p.arch {
        Arch::X86_64 => Box::new(x86_64::X86 { os: p.os }),
        Arch::Aarch64 => Box::new(aarch64::Arm { os: p.os }),
    }
}
