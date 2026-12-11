//! orec — the Ore compiler driver.

mod ast;
mod codegen;
mod lexer;
mod lint;
mod oml;
mod parser;
mod preprocess;
mod target;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use target::{Arch, Os, Platform};

const USAGE: &str = "\
orec — compiler for Ore, a language one step above assembly

USAGE:
    orec expand <file.ore>                     show the source after imports are pasted in
    orec asm    <file.ore> --target T          print the generated assembly
    orec build  <file.ore> --target T          build a bootable QEMU image / a macOS program
    orec run    <file.ore> --target T          build, then boot it in QEMU / run it natively

TARGETS:
    x86         bare-metal x86-64, boots in qemu-system-x86_64   (default)
    arm         bare-metal AArch64, boots in qemu-system-aarch64
    arm-macos   a native macOS arm64 program (syscalls, threads)
    x86-linux   a native Linux x86-64 program (syscalls, threads, libc)
    arm-linux   a native Linux AArch64 program

OPTIONS:
    -t, --target <T>         target (see above)
    -I <dir>                 extra directory to search for imports
    -o <dir>                 output directory for build/run (default: ore-out/<name>-<target>)
    --timeout <secs>         run: stop the program after this long (0 = never;
                             default: 10 for QEMU targets, none for macOS/Linux)

The program's `fn main() -> u64` return value becomes the process exit code.
";

struct Opts {
    cmd: String,
    file: PathBuf,
    plat: Platform,
    includes: Vec<PathBuf>,
    out: Option<PathBuf>,
    timeout: u64,
}

fn main() {
    match real_main() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}

/// The Ore installation: the folder holding std/ (and runtime/, lib/).
/// 1. $ORE_HOME
/// 2. next to the orec binary, or one level up (a release archive keeps
///    orec in bin/ beside std/)
/// 3. the source tree orec was built from (cargo run / cargo install)
pub fn ore_home() -> PathBuf {
    if let Some(h) = std::env::var_os("ORE_HOME") {
        return PathBuf::from(h);
    }
    if let Ok(exe) = std::env::current_exe().and_then(|p| p.canonicalize()) {
        for dir in exe.ancestors().skip(1).take(2) {
            if dir.join("std").is_dir() {
                return dir.to_path_buf();
            }
        }
    }
    source_home()
}

/// Release archives are built with `--features dist`, which leaves the
/// build machine's path out of the binary.
#[cfg(not(feature = "dist"))]
fn source_home() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}
#[cfg(feature = "dist")]
fn source_home() -> PathBuf {
    PathBuf::from(".")
}

fn parse_args() -> Result<Opts, String> {
    let mut args = std::env::args().skip(1);
    let mut cmd = None;
    let mut file = None;
    let mut plat = Platform { arch: Arch::X86_64, os: Os::Bare };
    let mut includes = vec![ore_home()];
    let mut out = None;
    let mut timeout: Option<u64> = None;
    while let Some(a) = args.next() {
        let mut val = |name: &str| args.next().ok_or(format!("{name} needs a value"));
        match a.as_str() {
            "-h" | "--help" => return Err(String::new()),
            "-t" | "--target" => {
                let v = val("--target")?;
                plat = Platform::parse(&v).ok_or(format!("unknown target `{v}` (use x86, arm, arm-macos, x86-linux or arm-linux)"))?;
            }
            "-I" => includes.push(PathBuf::from(val("-I")?)),
            "-o" => out = Some(PathBuf::from(val("-o")?)),
            "--timeout" => timeout = Some(val("--timeout")?.parse().map_err(|_| "bad --timeout")?), // the last one wins
            _ if cmd.is_none() => cmd = Some(a),
            _ if file.is_none() => file = Some(PathBuf::from(a)),
            _ => return Err(format!("unexpected argument `{a}`")),
        }
    }
    let cmd = cmd.ok_or("")?;
    let file = file.ok_or("missing input file")?;
    // QEMU guests can hang forever, so they get a safety net; a native macOS
    // program (often an interactive window) runs until it exits
    let timeout = timeout.unwrap_or(if plat.os != Os::Bare { 0 } else { 10 });
    Ok(Opts { cmd, file, plat, includes, out, timeout })
}

fn real_main() -> Result<i32, String> {
    let o = match parse_args() {
        Ok(o) => o,
        Err(e) if e.is_empty() => {
            print!("{USAGE}");
            return Ok(0);
        }
        Err(e) => return Err(format!("{e}\n\n{USAGE}")),
    };
    match o.cmd.as_str() {
        "expand" => {
            let src = preprocess::expand(&o.file, &o.includes)?;
            print!("{}", src.text());
            Ok(0)
        }
        "asm" => {
            print!("{}", compile(&o)?);
            Ok(0)
        }
        "build" => {
            let img = build(&o)?;
            println!("built {}", img.display());
            Ok(0)
        }
        "run" => {
            let img = build(&o)?;
            run(&o, &img)
        }
        other => Err(format!("unknown command `{other}`\n\n{USAGE}")),
    }
}

fn compile(o: &Opts) -> Result<String, String> {
    let src = preprocess::expand(&o.file, &o.includes)?;
    let fmt = |line: usize, msg: String| {
        format!("{}: {msg}\n    | {}", src.loc(line), src.line_text(line))
    };
    let toks = lexer::lex(&src.text()).map_err(|e| fmt(e.line, e.msg))?;
    let items = parser::Parser::new(toks, o.plat).program().map_err(|e| fmt(e.line, e.msg))?;
    let asm = codegen::generate(&items, &src, o.plat).map_err(|e| fmt(e.line, e.msg))?;
    for w in lint::check(&items, codegen::INTRINSICS) {
        eprintln!(
            "warning: {}: {}
    | {}
    = note: the call is at {}",
            src.loc(w.line),
            w.msg,
            src.line_text(w.line),
            src.loc(w.call_line)
        );
    }
    Ok(asm)
}

// ---------------------------------------------------------------- toolchain

fn find_tool(env: &str, names: &[&str]) -> Result<PathBuf, String> {
    if let Ok(p) = std::env::var(env) {
        return Ok(PathBuf::from(p));
    }
    let dirs = ["/opt/homebrew/opt/llvm/bin", "/opt/homebrew/opt/lld/bin", "/opt/homebrew/bin", "/usr/local/opt/llvm/bin", "/usr/local/bin", "/usr/bin"];
    for n in names {
        for d in dirs {
            let p = Path::new(d).join(n);
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    Err(format!("cannot find {} (install with `brew install llvm lld`, or set {env})", names[0]))
}

fn sh(cmd: &mut Command) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("failed to run {:?}: {e}", cmd.get_program()))?;
    if !out.status.success() {
        return Err(format!(
            "{:?} failed:\n{}{}",
            cmd.get_program(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

fn build(o: &Opts) -> Result<PathBuf, String> {
    let asm = compile(o)?;
    let stem = o.file.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let dir = o.out.clone().unwrap_or_else(|| PathBuf::from("ore-out").join(format!("{stem}-{}", o.plat.short())));
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;

    if o.plat.os == Os::MacOs {
        // a normal macOS program: assemble, then link against libSystem with Apple's toolchain
        let prog_s = dir.join(format!("{stem}.s"));
        std::fs::write(&prog_s, &asm).map_err(|e| format!("cannot write {}: {e}", prog_s.display()))?;
        let obj = dir.join(format!("{stem}.o"));
        let exe = dir.join(&stem);
        sh(Command::new("xcrun").args(["clang", "-arch", "arm64", "-c"]).arg(&prog_s).arg("-o").arg(&obj))?;
        // `link` items: they are also in the object file as LC_LINKER_OPTION,
        // but the linker drops an auto-linked library when no symbol from it
        // is referenced — and Ore reaches AppKit only through runtime lookups
        // like objc_getClass("NSWindow"). On the command line they always count.
        let mut link_args: Vec<String> = Vec::new();
        for line in asm.lines() {
            if let Some(rest) = line.trim().strip_prefix(".linker_option ") {
                link_args.extend(rest.split(',').map(|a| a.trim().trim_matches('"').to_string()));
            }
        }
        sh(Command::new("xcrun").args(["clang", "-arch", "arm64"]).arg(&obj).args(&link_args).arg("-o").arg(&exe))?;
        return Ok(exe);
    }

    if o.plat.os == Os::Linux {
        // a normal Linux program: assemble and link with the system C compiler
        // (gcc or clang), against libc and pthreads. Not position-independent:
        // jump tables hold absolute addresses.
        let host = match std::env::consts::ARCH {
            "x86_64" => Some(Arch::X86_64),
            "aarch64" => Some(Arch::Aarch64),
            _ => None,
        };
        let cc = match std::env::var("ORE_CC") {
            Ok(c) => c,
            Err(_) if std::env::consts::OS != "linux" || host != Some(o.plat.arch) => {
                return Err(format!(
                    "building for {} needs a Linux {} machine (or set ORE_CC to a cross compiler, e.g. \
                     ORE_CC=\"zig cc -target {}-linux-gnu\"); `orec asm` works anywhere",
                    o.plat.short(),
                    if o.plat.arch == Arch::X86_64 { "x86-64" } else { "AArch64" },
                    if o.plat.arch == Arch::X86_64 { "x86_64" } else { "aarch64" },
                ))
            }
            Err(_) => find_tool("ORE_CC", &["cc", "gcc", "clang"])?.to_string_lossy().to_string(),
        };
        let mut words = cc.split_whitespace();
        let prog = words.next().ok_or("ORE_CC is empty")?.to_string();
        let pre: Vec<String> = words.map(String::from).collect();
        let prog_s = dir.join(format!("{stem}.s"));
        std::fs::write(&prog_s, &asm).map_err(|e| format!("cannot write {}: {e}", prog_s.display()))?;
        let obj = dir.join(format!("{stem}.o"));
        let exe = dir.join(&stem);
        sh(Command::new(&prog).args(&pre).arg("-c").arg(&prog_s).arg("-o").arg(&obj))?;
        let mut link_args: Vec<String> = Vec::new();
        for line in asm.lines() {
            if let Some(rest) = line.trim().strip_prefix("# link: ").or(line.trim().strip_prefix("// link: ")) {
                link_args.extend(rest.split('\x1f').map(String::from));
            }
        }
        sh(Command::new(&prog).args(&pre).arg("-no-pie").arg(&obj).args(&link_args).arg("-lpthread").arg("-o").arg(&exe))?;
        return Ok(exe);
    }

    let (boot, link) = match o.plat.arch {
        Arch::X86_64 => (include_str!("../runtime/x86_64/boot.s"), include_str!("../runtime/x86_64/link.ld")),
        Arch::Aarch64 => (include_str!("../runtime/aarch64/boot.s"), include_str!("../runtime/aarch64/link.ld")),
    };
    let w = |name: &str, text: &str| -> Result<PathBuf, String> {
        let p = dir.join(name);
        std::fs::write(&p, text).map_err(|e| format!("cannot write {}: {e}", p.display()))?;
        Ok(p)
    };
    let prog_s = w(&format!("{stem}.s"), &asm)?;
    let boot_s = w("boot.s", boot)?;
    let link_ld = w("link.ld", link)?;

    let clang = find_tool("ORE_CLANG", &["clang"])?;
    let lld = find_tool("ORE_LLD", &["ld.lld"])?;
    let tgt = o.plat.arch.clang_target();
    for (s, obj) in [(&prog_s, dir.join(format!("{stem}.o"))), (&boot_s, dir.join("boot.o"))] {
        sh(Command::new(&clang).arg(format!("--target={tgt}")).arg("-c").arg(s).arg("-o").arg(obj))?;
    }
    let elf = dir.join(format!("{stem}.elf"));
    sh(Command::new(&lld)
        .arg("-T")
        .arg(&link_ld)
        .arg(dir.join("boot.o"))
        .arg(dir.join(format!("{stem}.o")))
        .arg("-o")
        .arg(&elf))?;

    match o.plat.arch {
        Arch::Aarch64 => Ok(elf),
        Arch::X86_64 => {
            // QEMU's Multiboot loader wants a flat image for 64-bit kernels
            let objcopy = find_tool("ORE_OBJCOPY", &["llvm-objcopy"])?;
            let bin = dir.join(format!("{stem}.bin"));
            sh(Command::new(objcopy).args(["-O", "binary"]).arg(&elf).arg(&bin))?;
            Ok(bin)
        }
    }
}

/// Ask QEMU to quit with SIGTERM first: it then shuts down normally and puts
/// the terminal back the way it was (with `-serial stdio` on a terminal it
/// switches the tty to raw mode). SIGKILL only if it ignores us.
fn stop_gracefully(child: &mut std::process::Child) {
    let _ = Command::new("kill").args(["-TERM", &child.id().to_string()]).status();
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn run(o: &Opts, img: &Path) -> Result<i32, String> {
    let mut cmd = match o.plat.arch {
        _ if o.plat.os != Os::Bare => Command::new(img),
        Arch::X86_64 => {
            let mut c = Command::new("qemu-system-x86_64");
            c.arg("-kernel").arg(img).args([
                "-cpu", "max", "-m", "128M", "-smp", "4", "-display", "none", "-serial", "stdio", "-monitor", "none",
                "-no-reboot",
                "-device", "isa-debug-exit,iobase=0xf4,iosize=0x01",
            ]);
            c
        }
        Arch::Aarch64 => {
            let mut c = Command::new("qemu-system-aarch64");
            c.args(["-M", "virt", "-cpu", "cortex-a72", "-m", "128M", "-smp", "4", "-kernel"]).arg(img).args([
                "-display", "none", "-serial", "stdio", "-monitor", "none", "-semihosting",
            ]);
            c
        }
    };
    let mut child = cmd
        .stdin(Stdio::inherit()) // serial input comes from our stdin
        .spawn()
        .map_err(|e| format!("cannot start QEMU ({e}); install it with `brew install qemu`"))?;
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if o.timeout > 0 && start.elapsed() > Duration::from_secs(o.timeout) {
            stop_gracefully(&mut child);
            eprintln!("orec: timed out after {}s (program never returned from main?)", o.timeout);
            return Ok(124);
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let raw = status.code().unwrap_or(-1);
    Ok(match o.plat.arch {
        _ if o.plat.os != Os::Bare => match status.code() {
            Some(c) => c,
            None => {
                use std::os::unix::process::ExitStatusExt;
                let sig = status.signal().unwrap_or(0);
                eprintln!("orec: program killed by signal {sig}");
                128 + sig
            }
        },
        // isa-debug-exit: QEMU exits with (code << 1) | 1
        Arch::X86_64 if raw % 2 == 1 => (raw - 1) / 2,
        Arch::X86_64 => {
            eprintln!("orec: machine reset or QEMU error (status {raw}) — triple fault?");
            125
        }
        Arch::Aarch64 => raw,
    })
}
