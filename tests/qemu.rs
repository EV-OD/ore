//! End-to-end tests: compile every tests/programs/*.ore for every target —
//! bare-metal x86 and ARM in QEMU, and (on an Apple-silicon Mac) a native
//! macOS process — and compare the output with the matching .out file and
//! the exit code with the `// exit: N` comment.
//!
//! The point: one source file, three platforms, identical behaviour.
//! Files marked `// bare-only` (interrupts) skip macOS; tests/hosted/*.ore
//! (syscalls, threads) run only on macOS.

use std::path::{Path, PathBuf};
use std::process::Command;

fn orec() -> &'static str {
    env!("CARGO_BIN_EXE_orec")
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn expected_exit(src: &str) -> i32 {
    src.lines()
        .find_map(|l| l.trim().strip_prefix("// exit:"))
        .map(|v| v.trim().parse().expect("bad // exit: value"))
        .unwrap_or(0)
}

fn run(file: &Path, target: &str) -> (String, String, i32) {
    let out_dir = root().join("target/ore-tests").join(format!(
        "{}-{target}",
        file.file_stem().unwrap().to_string_lossy()
    ));
    let o = Command::new(orec())
        .arg("run")
        .arg(file)
        .args(["--target", target, "--timeout", "20", "-o"])
        .arg(&out_dir)
        .current_dir(root())
        .output()
        .expect("failed to start orec");
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code().unwrap_or(-1),
    )
}

fn on_apple_silicon() -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64"))
}

fn check_dir(dir: &str, targets: &[&str]) {
    let dir = root().join(dir);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "ore"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no test programs found");

    let mut failures = Vec::new();
    for f in &files {
        let src = std::fs::read_to_string(f).unwrap();
        let want_out = std::fs::read_to_string(f.with_extension("out")).unwrap_or_default();
        let want_code = expected_exit(&src);
        for &target in targets {
            if target == "arm-macos" && src.contains("// bare-only") {
                continue;
            }
            let (out, err, code) = run(f, target);
            let name = format!("{}/{target}", f.file_name().unwrap().to_string_lossy());
            if out != want_out || code != want_code {
                failures.push(format!(
                    "{name}: exit {code} (want {want_code})\n--- got stdout:\n{out}--- want:\n{want_out}--- stderr:\n{err}"
                ));
            } else {
                println!("ok  {name}");
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn programs_run_identically_everywhere() {
    let mut targets = vec!["x86", "arm"];
    if on_apple_silicon() {
        targets.push("arm-macos");
    }
    check_dir("tests/programs", &targets);
}

/// syscalls, threads, atomics: native macOS processes
#[test]
fn hosted_programs_on_macos() {
    if on_apple_silicon() {
        check_dir("tests/hosted", &["arm-macos"]);
    }
}

/// Errors that should be caught at compile time, with a helpful message.
#[test]
fn compile_errors() {
    let cases: &[(&str, &str, &str)] = &[
        ("no_width", "fn main() -> u64 { return [0x1000]; }", "can't tell how many bytes"),
        ("wrong_arch_reg", "fn main() -> u64 { @x0 = 1; return 0; }", "is not a x86 register"),
        ("port_on_arm", "fn main() -> u64 { outb(0x3F8, 65); return 0; }", "I/O ports exist only on x86"),
        ("dup", "fn f() {} fn f() {} fn main() -> u64 { return 0; }", "defined twice"),
        ("unknown", "fn main() -> u64 { return nope; }", "unknown name `nope`"),
        ("arity", "fn f(a: u64) {} fn main() -> u64 { f(1, 2); return 0; }", "takes 1 argument"),
        ("import_inline", "fn main() -> u64 { reg a = 1; import \"x.ore\"; return 0; }", "must be alone on its own line"),
        (
            "too_many_regs",
            "fn main() -> u64 { reg a=1; reg b=1; reg c=1; reg d=1; reg e=1; reg f=1; reg g=1; return 0; }",
            "no free callee-saved register",
        ),
        // flags
        ("flags_unset", "fn main() -> u64 { if carry { } return 0; }", "nothing set them just before"),
        ("flags_stale", "fn main() -> u64 { reg a = 1; a += 1; reg b = 2; if carry { } return 0; }", "nothing set them just before"),
        ("flags_meaning", "fn main() -> u64 { reg a = 1; a += 1; if below { } return 0; }", "has no meaning after +="),
        ("flags_test", "fn main() -> u64 { reg a = 1; test a, 1; if carry { } return 0; }", "has no meaning after test"),
        ("flags_value", "fn main() -> u64 { return carry; }", "is a CPU flag"),
        // structs
        ("no_field", "struct P { x: u64 } static p: P; fn main() -> u64 { return p.z; }", "has no field `z`"),
        ("whole_struct", "struct P { x: u64 } static p: P; fn main() -> u64 { return p; }", "is not a single value"),
        ("struct_order", "struct A { b: B } struct B { x: u64 } fn main() -> u64 { return 0; }", "unknown struct `B`"),
        // interrupts
        ("call_isr", "isr h() { } fn main() -> u64 { h(); return 0; }", "is an isr"),
        ("vector_fn", "fn h() { } vectors { 32 => h } fn main() -> u64 { return 0; }", "must be declared with `isr`"),
        ("arm_vector_num", "isr h() { } vectors { 32 => h } fn main() -> u64 { return 0; }", "ARM vectors are named"),
        ("arm_isr_err", "isr h(e: u64) { } fn main() -> u64 { return 0; }", "push no error code"),
        ("isr_value", "isr h() { return 1; } fn main() -> u64 { return 0; }", "can't return a value"),
        ("mrs_x86", "fn main() -> u64 { return mrs(\"cntfrq_el0\"); }", "doesn't exist on x86"),
        ("asm_stack", "fn main() -> u64 { let x = 1; asm { \"nop {x}\" } return 0; }", "lives on the stack"),
        // match / enum / static_assert
        ("match_dup", "fn main() -> u64 { reg x = 1; match x { 1 => {} 0..3 => {} } return 0; }", "value 1 is matched twice"),
        ("match_var", "fn main() -> u64 { reg x = 1; reg y = 2; match x { y => {} } return 0; }", "must be constants"),
        ("enum_variant", "enum E { A, B } fn main() -> u64 { return E.C; }", "has no variant `C`"),
        ("enum_fit", "enum E: u8 { A = 255, B } fn main() -> u64 { return 0; }", "doesn't fit in u8"),
        ("static_assert", "static_assert(1 + 1 == 3, \"math is broken\"); fn main() -> u64 { return 0; }", "static_assert failed: math is broken"),
        // bits
        ("bits_var", "fn main() -> u64 { reg x = 1; reg n = 2; return x[0..n]; }", "need constant bounds"),
        ("bits_range", "fn main() -> u64 { reg x = 1; return x[8..4]; }", "bad bit range"),
        ("bits_index", "fn main() -> u64 { reg x = 1; return x[3]; }", "selects bits"),
        ("bits_fit", "fn main() -> u64 { reg x: u8 = 1; x[4..12] = 1; return 0; }", "don't fit in a 8-bit value"),
        // two return values
        ("multi_one", "fn f() -> u64 { return 1; } fn main() -> u64 { reg a = 0; reg b = 0; a, b = f(); return 0; }", "returns one value"),
        ("return_two", "fn f() -> u64 { return 1, 2; } fn main() -> u64 { return 0; }", "declare `-> (T, U)`"),
        ("return_one", "fn f() -> (u64, u64) { return 1; } fn main() -> u64 { return 0; }", "returns two values"),
        // OS / threads
        ("syscall_bare", "fn main() -> u64 { return syscall(20); }", "syscall() needs an operating system"),
        ("mac_syscall_nonconst", "fn main() -> u64 { reg n = 20; return syscall(n); }", "constant system call number"),
        ("mac_isr", "isr h() { } fn main() -> u64 { return 0; }", "need bare metal"),
        ("mac_port", "fn main() -> u64 { outb(0x3F8, 1); return 0; }", "needs bare metal"),
        ("mac_vectors", "isr h() { } vectors { irq => h } fn main() -> u64 { return 0; }", "need bare metal"),
        ("link_bare", "link \"-lobjc\"; fn main() -> u64 { return 0; }", "`link` needs an OS target"),
        // OML markup (files named oml_* are written as .oml and run on macOS)
        ("oml_unknown_elem", "Window {\n    Buton { text: \"x\" }\n}\n", "oml_unknown_elem.oml:2: unknown element `Buton`"),
        ("oml_unknown_prop", "Window {\n    Text { txt: \"x\" }\n}\n", "oml_unknown_prop.oml:2: `Text` has no property `txt`"),
        ("oml_bad_color", "Window {\n    Text { text: \"a\"; color: \"rainbow\" }\n}\n", "oml_bad_color.oml:2: color:"),
        ("oml_component_not_imported", "Window {\n    Card { }\n}\n", "needs `import \"Card.oml\"`"),
        ("oml_unclosed", "Window {\n    Column {\n", "is never closed"),
        ("oml_root_not_window", "Column { }\n", "needs a `Window` root"),
        ("oml_ore_error", "Window {\n    Button { onClicked: no_such_fn() }\n}\n", "oml_ore_error.oml:2: unknown function `no_such_fn`"),
        ("mac_extern_addr", "extern fn usleep(u: u64) -> u64; fn main() -> u64 { reg f = usleep; return f; }", "can't take the address of extern fn"),
    ];
    let dir = root().join("target/ore-tests/errors");
    std::fs::create_dir_all(&dir).unwrap();
    let mut failures = Vec::new();
    for (name, src, want) in cases {
        let target = if name.starts_with("mac_") || name.starts_with("oml_") {
            "arm-macos"
        } else if *name == "port_on_arm" || name.starts_with("arm_") {
            "arm"
        } else {
            "x86"
        };
        let ext = if name.starts_with("oml_") { "oml" } else { "ore" };
        let p = dir.join(format!("{name}.{ext}"));
        std::fs::write(&p, src).unwrap();
        let o = Command::new(orec()).args(["asm"]).arg(&p).args(["--target", target]).output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        if o.status.success() || !err.contains(want) {
            failures.push(format!("{name}: expected error containing {want:?}, got:\n{err}"));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// import pastes text in place, detects cycles, and keeps file:line for errors.
#[test]
fn import_is_a_paste() {
    let dir = root().join("target/ore-tests/imports");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.ore"), "import \"b.ore\";\n").unwrap();
    std::fs::write(dir.join("b.ore"), "import \"a.ore\";\n").unwrap();
    let o = Command::new(orec()).arg("expand").arg(dir.join("a.ore")).output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success() && err.contains("import cycle"), "cycle not detected: {err}");

    // an error inside an imported file points at that file's own line
    std::fs::write(dir.join("bad.ore"), "// line 1\nfn broken() { return oops; }\n").unwrap();
    std::fs::write(dir.join("main.ore"), "import \"bad.ore\";\nfn main() -> u64 { return 0; }\n").unwrap();
    let o = Command::new(orec()).arg("asm").arg(dir.join("main.ore")).output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("bad.ore:2:") && err.contains("unknown name `oops`"), "bad location: {err}");

    // the paste happens where the import line is, even inside a function
    std::fs::write(dir.join("body.ore"), "x += 1;\n").unwrap();
    std::fs::write(
        dir.join("inner.ore"),
        "fn main() -> u64 {\n    reg x = 1;\n    import \"body.ore\";\n    return x;\n}\n",
    )
    .unwrap();
    let o = Command::new(orec()).arg("expand").arg(dir.join("inner.ore")).output().unwrap();
    let text = String::from_utf8_lossy(&o.stdout);
    let lines: Vec<&str> = text.lines().collect();
    let pos = lines.iter().position(|l| l.trim() == "x += 1;").expect("snippet not pasted");
    assert!(lines[pos - 2].contains("reg x = 1;") && lines[pos + 2].contains("return x;"), "{text}");
}

/// Reading a parameter after a call is flagged; copying it first is not.
#[test]
fn param_after_call_warning() {
    let dir = root().join("target/ore-tests/warnings");
    std::fs::create_dir_all(&dir).unwrap();
    let bad = "fn g() {}\nfn f(a: u64) -> u64 {\n    g();\n    return a;\n}\nfn main() -> u64 { return f(1); }\n";
    let good = "fn g() {}\nfn f(a: u64) -> u64 {\n    reg k = a;\n    g();\n    return k;\n}\nfn main() -> u64 { return f(1); }\n";
    // a call at the bottom of a loop clobbers the param for the next iteration
    let looped = "fn g() {}\nfn f(a: u64) {\n    loop {\n        if a == 0 { break; }\n        g();\n    }\n}\nfn main() -> u64 { f(1); return 0; }\n";
    for (name, src, want_warning) in [("bad", bad, true), ("good", good, false), ("looped", looped, true)] {
        let p = dir.join(format!("{name}.ore"));
        std::fs::write(&p, src).unwrap();
        let o = Command::new(orec()).arg("asm").arg(&p).output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "{name}: should compile: {err}");
        assert_eq!(err.contains("may have overwritten"), want_warning, "{name}: {err}");
    }
}
