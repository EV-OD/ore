# Ore — one step above assembly

Ore is a small systems language that reads like a normal programming language
but maps almost 1:1 onto machine instructions. The same source compiles to
three targets:

| target | what you get | runs on |
|---|---|---|
| `x86` | bare-metal x86-64 kernel image | `qemu-system-x86_64` |
| `arm` | bare-metal AArch64 kernel image | `qemu-system-aarch64 -M virt` |
| `arm-macos` | a normal macOS arm64 program (Mach-O) | this Mac, natively: syscalls, threads, every core |

```
orec run examples/hello.ore --target x86
orec run examples/hello.ore --target arm
orec run examples/timer.ore --target arm     # a real timer interrupt, 10 Hz
orec run examples/threads.ore --target arm-macos   # 8 threads on 8 cores, atomics vs races
orec run examples/ui_demo.ore --target arm-macos   # interactive text UI (also x86/arm with --timeout 0)
orec run examples/gui_demo.ore --target arm-macos  # a native macOS window (AppKit), no C/Obj-C glue
orec run examples/oml/app.oml --target arm-macos   # QML-style markup + components + DOM, logic in Ore
orec asm examples/hello.ore --target arm     # see every line's instructions
orec expand examples/import_demo.ore         # see what import pasted where
```

Requirements (macOS): `brew install rust llvm lld qemu`. Build with `cargo build`, test with `cargo test`.

## Status: what's done, what's not

`cargo test` passes on all three targets: 11 shared programs (identical output
on QEMU x86, QEMU ARM and native macOS), 3 bare-metal-only programs
(interrupts, multicore, scheduler — x86 and ARM, 4 cores), 4 macOS-only
programs (syscalls, threads, GUI, OML), 41 compile-error checks, the warning test and
the import tests.

### Done ✅

**Compiler (Rust, no dependencies)**
- Hand-written lexer, recursive-descent parser, code generator, lint pass
- Emits readable GNU assembly with every Ore source line as a comment
- `orec expand` / `asm` / `build` / `run` commands
- Backends: x86-64 (Intel syntax) and AArch64. All CPU-specific code is in `src/target/`

**Targets**
- `x86`: bare-metal x86-64, Multiboot → long mode boot stub, runs in QEMU
- `arm`: bare-metal AArch64 (EL1), runs in QEMU `virt`
- `arm-macos`: native macOS arm64 executables (Mach-O, linked with libSystem)

**Language**
- Variables: `reg` (register), `reg x in r9` / `in @rbx` (pinned), `let` (stack), `static`, `const`
- Portable registers `r0`–`r11`, physical registers `@rax` / `@x19`, `sp`
- Types: `u8`…`u64`, `i8`…`i64`, pointers `*T`, arrays `[T; N]`, structs, enums
- Memory access with assembly brackets: `[p]`, `u32[addr]`, `[p + 8]`
- `if` / `else if` / `while` / `loop` / `for i in a..b` / `repeat n` / `break` / `continue`
- `&&` `||` `!` with short-circuit jumps
- Functions (up to 6 params), `naked fn`, two return values `-> (T, U)`
- Function pointers, jump tables of functions, indirect calls
- `match` (real jump table when cases are dense, compare chain otherwise), `_`, `a | b`, ranges
- `enum Name: u8 { A, B = 5 }`, `static_assert(cond, "msg")`
- Structs with C layout or explicit `@ offset` (hardware register maps), `sizeof`, `&x.field`
- Bit fields: `x[lo..hi]` read and write (ARM `ubfx` / `bfi`)
- CPU flags as conditions after `cmp` / `test` / `+=` / `-=` / `&=`: `zero carry overflow negative below above less greater`
- Inline `asm { }` with `{var}` register substitution, `asm x86 { }` / `asm arm { }`
- Target blocks: `#[x86]`, `#[arm]`, `#[bare]`, `#[macos]`, `#[hosted]`
- `import "file.ore";` pastes the file in place (anywhere, even inside a function), `import once`, `#once` self-guarding files
- `extern static NAME: T;` for symbols defined elsewhere (boot stub, linker script)
- Warning: reading a parameter after a call may have overwritten its register

**Intrinsics**
- `irq_on/off`, `wait`, `barrier`, `cycles`, `pause`
- `clz ctz popcount bswap16/32/64 rotl rotr`
- Port I/O `outb/inb…` (x86), `mrs/msr` system registers (ARM)
- Atomics: `atomic_add/swap/cas/load/store` (`lock xadd`/`cmpxchg` on x86, `ldaxr`/`stlxr` on ARM)
- `syscall(n, ...)` (macOS: `svc #0x80`, errors as `-errno`)

**Interrupts (bare metal)**
- `isr` handlers (save all registers, `iretq` / `eret`), x86 error-code handlers
- `vectors { }`: IDT on x86, VBAR_EL1 table on ARM, installed by the boot stub
- Working timer interrupt on both CPUs (PIT+PIC / generic timer+GIC), breakpoint exceptions

**Multicore + threads (bare metal, QEMU `-smp 4`)**
- `cores_start(entry)` wakes cores 1–3: PSCI `CPU_ON` on ARM; on x86 a
  16→32→64-bit trampoline at 0x8000 woken with INIT + STARTUP IPIs; `core_id()`
- Preemptive round-robin scheduler (`std/sched.ore`): `sched_spawn(f, arg)`,
  `sched_start(hz)`; per-core timer interrupts (generic timer / local APIC
  timer) switch tasks, and tasks move between cores

**OS features (macOS)**
- Raw syscalls (`write`, `exit`, `getpid`, `thread_selfid`)
- `extern fn` calls into C libraries (C ABI = Ore ABI on arm64)
- Threads with `spawn` / `join` (pthreads), running in parallel on all cores
- `cpu_count()`, `sleep_ms()`, spinlock (`lock` / `unlock` / `try_lock`)

**Text UI (all targets)**: `std/ui.ore`
- Colors, cursor positioning, boxes, panels, progress bars, menus, full-screen mode
- Keyboard input that never blocks: arrows, Enter, Esc, Backspace, plain keys
- `ui_sleep_ms` (generic timer on ARM, PIT channel 2 on x86, `usleep` on macOS)

**Native GUI (macOS)**: `std/gui.ore`
- Real AppKit windows and controls: labels, headings, buttons, checkboxes,
  progress bars, text fields. Events: clicks, keys, window close
- Pure Ore: Objective-C runtime calls (`objc_msgSend`), a click-handler class
  registered at runtime whose method is an Ore function, `scvtf`/`fcvtzs` in
  inline asm for the few `double` arguments and results
- `gui_snapshot` writes the window as a PNG (no screen-recording permission needed)
- `link "-framework", "AppKit";` items for the linker

**OML: QML-style UI markup (macOS)**: `.oml` files + `std/dom.ore`
- Declarative elements (Window, Column, Row, Item, Rectangle, Text, Button,
  CheckBox, TextField, ProgressBar), ids, layout (padding, spacing, x/y, sizes),
  colors, fonts, corner radius
- Handlers call Ore directly (`onClicked: add_task()`); non-literal values are
  live bindings (`value: percent_done()`)
- Components: one file = one type, `property alias`, `new_X(parent)` from Ore
- File imports: `.oml` components and `.ore` logic
- A DOM manipulated from Ore: find, read and write properties, create, remove, walk children
- Compile-time translation to Ore: errors point at `.oml` lines; no runtime parser

**Standard library (written in Ore)**: `std/io.ore`, `os.ore`, `thread.ore`,
`sync.ore`, `timer.ore`, `multicore.ore`, `sched.ore`, `ui.ore`, `gui.ore`,
`dom.ore` (+ `serial.ore` / `qemu.ore` for older programs)

### Not done yet ❌

- **Scheduler limits**: tasks can't exit (12 task slots, never freed; `sched_spawn` returns 0 when full); no sleep/block/yield, no priorities; fixed 4 cores (`-smp 4`) and 64 KiB stacks
- **OML limits**: macOS only; no anchors, grids or scroll views (Column/Row/absolute only); no `property int`-style state inside components (keep state in Ore); no list models/repeaters (create rows from Ore); bindings re-run after every event rather than tracking dependencies; one window
- **GUI limits**: macOS only; one window; fixed pixel layout (no auto-layout or resizing of controls); no menus, lists/tables, images, mouse coordinates or custom drawing; keyboard events in the GUI are wired up but only tested by hand
- **UI limits**: the screen size is assumed (80×24, no resize detection); ASCII text only for width math; no mouse; 16 colors (no 256-color / true color)
- **Interactive todo demo** from `PLAN-misc.md` (step 6, `examples/todo.ore`): not started (the UI library it needs now exists as `std/ui.ore`)
- **Bare-metal syscalls**: no `svc` / `syscall` trap into your own kernel with a way to return a value
- **Linux and Windows targets**: not implemented (no ELF/PE user-mode output, no Linux syscall numbers, no Win64 calling convention)
- **x86-64 macOS**: not supported (this Mac has no Rosetta to run it)
- **RISC-V backend**
- **Language gaps**:
  - no `static` inside a function
  - no local `struct` / array initializers
  - no floating point
  - no structs passed by value
  - at most 6 arguments
  - atomics are 64-bit only
  - `match` patterns must be constants
- **Compiler**:
  - no optimizer beyond small peepholes
  - no register spilling: running out of `reg` registers is a compile error
  - `asm { }` blocks aren't analyzed, so registers they write aren't saved
  - no `uses(...)` declarations
  - errors stop at the first one
- **Exit codes on x86 QEMU** are limited to 0–127 (isa-debug-exit encoding)

## The one rule

Every Ore line becomes a short, predictable instruction sequence, and the
assembly output shows each source line as a comment above its instructions.
Nothing is hidden: no allocator, no runtime, no implicit stack frames.

## Registers: the portable part

| Ore        | x86-64                      | AArch64     | role |
|------------|-----------------------------|-------------|------|
| `r0`–`r5`  | rdi rsi rdx rcx r8 r9       | x0–x5       | arguments, **clobbered by calls** |
| `r6`–`r11` | rbx r12 r13 r14 r15 rbp     | x19–x24     | callee-saved, used for `reg` variables |
| `sp`       | rsp                         | sp          | stack pointer |
| acc / tmp  | rax / r11 (+ r10 scratch)   | x9 / x10 (+ x11, x12) | compiler scratch |
| return     | rax                         | x0          | return value |

`r6` always means the same *role* on both CPUs. `@rbx` / `@x19` names a real
register and is only valid on its own CPU (wrap it in `#[x86]` / `#[arm]`).
Note `r8` is Ore's virtual r8 (= x86 r13); the x86 register r8 is `@r8`.

## Variables

```rust
reg  i = 0;                 // a callee-saved register (r6..r11), freed at end of block
reg  c: u8 = 65;            // narrow types truncate on assignment, like hardware
reg  k in r9 = 1;           // you choose the register
reg  t in @r15 = 2;         // a physical register (x86 only, obviously)
let  x: u32 = 5;            // 8-byte stack slot: [sp + offset]
static ticks: u64 = 0;      // .data
static buf: [u8; 64];       // .bss; `buf` evaluates to its address (*u8)
static tbl: [u32; 3] = [1, 2, 3];
const UART = 0x0900_0000;   // compile-time constant, folded into instructions
```

The compiler errors instead of spilling when you run out of `reg` registers.
Use `{ }` blocks to free them, or use `let`.

Types: `u8 u16 u32 u64 i8 i16 i32 i64 *T [T; N]`. Arithmetic is always done
on 64-bit registers; values get narrowed when you store them into a narrower
variable or memory, or cast with `as`. Signed types select signed instructions
(`idiv`/`sdiv`, `sar`/`asr`, `jl`/`b.lt`).

## Memory: assembly brackets

```rust
u32[UART] = c;          // explicit width: u8[] u16[] u32[] u64[] (or i8[] ...)
reg b: u8 = [p];        // p: *u8, so the width comes from the pointer type
[p + 8] = 0;            // pointer math is in BYTES, like assembly
x = [table + i * 4];    // table: [u32; N] -> 4-byte load
```

If the width can't be known, the compiler errors. It never guesses.

## Structs: named offsets

```rust
struct Point { x: i32, y: i32 }                 // C layout: natural alignment
struct Node  { value: u64, next: *Node, name: [u8; 8] }
struct Pl011 { dr: u32 @ 0x00, fr: u32 @ 0x18 } // explicit offsets: a register map

static origin: Point;
let r: Rect;                         // on the stack
reg p: *Node = nodes;

origin.x = 3;                        // u32[origin + 0]
p = p.next;                          // u64[p + 8]   (pointers auto-deref)
r.max.x - r.min.x                    // nested offsets fold: [x0, #8]
[p.name] = 'A';                      // array/struct fields evaluate to their address
&origin.y                            // address of a field
sizeof(Node)                         // 24
Rect.color                           // a type + field is just the byte offset: 16

const UART0: *Pl011 = 0x0900_0000;
UART0.dr = c;                        // MMIO: str w9, [0x0900_0000]
```

A field access is a memory access at `base + offset`. Nothing more happens.

## Enums, `match` and `static_assert`

```rust
enum Op: u8 { Nop, Push, Pop, Add, Halt = 9 }    // Op.Pop == 2, values count up
static_assert(sizeof(Regs) == 4, "register block size");

match op {
    Op.Nop => { }
    Op.Push => { [top] = [pc]; top += 8; }
    Op.Halt => break,                 // one-line arm ends with `,`
    _ => return 1,
}
match c {
    '0'..':' => return 1,             // ranges are half-open, like 0..10 in `for`
    ' ' | '\t' | '\n' => return 3,    // alternatives
    _ => return 0,
}
```

The compiler picks the dispatch based on the case values, and the asm output
says which one it used:

* **jump table** when there are at least 4 cases and they're dense: `sub` the
  minimum, one unsigned bounds check, then `jmp [table + i*8]` (x86) or
  `ldr x10, [x10, x9, lsl #3]; br x10` (ARM). The table goes in `.rodata`.
* **compare chain** otherwise. A big range costs two compares.

Patterns must be constants, and a value matched twice is a compile error.
`break`/`continue` inside a `match` apply to the enclosing loop.

## Bit fields

```rust
v[4..8]              // bits 4..7: x86 shr+and, ARM ubfx x9, x9, #4, #4
r[8..16] = 0xFF;     // x86 and/or masking, ARM bfi x19, x9, #8, #8
dev.ctrl[4..12] = 0; // memory: load, mask, merge, store
```

Bounds are constants, and the upper end is exclusive. `x[3]` is an error:
memory is `[x + 3]`.

## Two return values

```rust
fn divmod(a: u64, b: u64) -> (u64, u64) { return a / b, a % b; }

reg q, r = divmod(47, 5);         // new registers
saved_q, rem = divmod(1000, 7);   // or any existing places
```

The second value comes back in `rdx` (x86) or `x1` (ARM), the same pair
`div` produces. In a one-line match arm, write `{ return a, b; }`.

## `repeat`

```rust
repeat 10 { sum += 3; }   // counter in a callee-saved register: sub + jnz / subs + b.ne
repeat n { }              // n == 0: skipped by one compare up front
```

## CPU flags

After `cmp a, b;`, `test a, b;`, or `x += y;` / `x -= y;` / `x &= y;`, the
very next `if` can test the flags the instruction left behind:

```rust
lo += 0x20;
if carry { hi += 1; }               // 128-bit add

cmp x, y;
if below { } else if zero { } else { }   // else-if reuses the same flags

test status, 0x80;
if !zero { }

n -= 1;
if zero { break; }                   // exactly `sub` + `jz`
```

| flag | after | x86 | ARM |
|---|---|---|---|
| `zero`, `negative` | anything | `je`/`js` | `b.eq`/`b.mi` |
| `carry` | `+=` | `jc` | `b.cs` |
| `carry` (= borrow) | `-=`, `cmp` | `jc` | **`b.cc`**: ARM's C flag is inverted after a subtraction, and the compiler flips it for you |
| `overflow` | `+=`, `-=`, `cmp` | `jo` | `b.vs` |
| `below` `above` (unsigned), `less` `greater` (signed) | `cmp`, `-=` | `jb ja jl jg` | `b.lo b.hi b.lt b.gt` |

On ARM, flag-setting uses `adds`/`subs`/`ands`, because plain `add` leaves the
flags alone. Reading a flag that something else may have overwritten, or one
with no meaning (`below` after `test`), is a compile error.

## Function pointers

```rust
static ops: [u64; 3] = [twice, square, plus1];   // the linker fills in addresses
reg f = [ops + i * 8];
f(7);                                // call rbx / blr x19
([ops + 8])(5);                      // call straight through memory
fn apply(f: u64, v: u64) -> u64 { return f(v); }
```

## Control flow

```rust
if a < b { } else if a == b { } else { }
while u32[FR] & TXFF != 0 { }       // Rust precedence: (x & M) != 0
loop { if done { break; } }
for i in 0..n { continue; }          // i in a register; n re-evaluated each pass
if x > 3 && x < 8 || x == 15 { }     // short-circuit, compiles to jumps
```

## Functions

```rust
fn add(a: u64, b: u64) -> u64 { return a + b; }   // params arrive in r0, r1, ...
naked fn entry() { asm { "..." } }                // no prologue, no epilogue
```

* Up to 6 params, in `r0`..`r5`. Calls clobber `r0`..`r5`, so **copy a param
  into a `reg` if you need it after a call** (see `puts` in `std/serial.ore`).
* The prologue saves exactly the callee-saved registers the body writes. The
  asm output lists them: `callee-saved regs written (saved/restored): rbx r12`.
* `main() -> u64` is called by the boot stub; its return value is the QEMU
  exit code.

## Warnings

Parameters arrive in `r0`..`r5`, and every call may overwrite those, so
reading a parameter after a call is almost always a bug. The compiler warns:

```
warning: f.ore:4: `a` lives in r0, which the call to `g` may have overwritten
         (r0..r5 are caller-saved); copy it into a `reg` before the call
    | return a;
    = note: the call is at f.ore:3
```

It follows branches, and walks loops twice so that a call at the bottom of a
loop is caught by a read at the top.

## macOS: syscalls, threads, multicore

`--target arm-macos` produces a native arm64 executable. Under the hood that means:
- Ore symbols stay as they are; C symbols get Mach-O's `_` prefix.
- Globals are reached with `adrp x, sym@PAGE` + `add x, x, sym@PAGEOFF`.
- Jump tables go in `__DATA,__const` so dyld can relocate them under ASLR.
- A tiny `_main` trampoline gives the C runtime its entry point.
- It's linked with `xcrun clang` against libSystem.

### System calls

```rust
syscall(SYS_WRITE, STDOUT, "hi\n", 3);   // mov x16, #4; svc #0x80
reg e: i64 = write(99, "x", 1);          // -9: failures come back as -errno
```

The number goes in `x16`, arguments in `x0`..`x5`. The kernel sets the carry
flag on error, and Ore turns that into a negative errno (`b.cc 1f; neg x0, x0`),
the Linux convention. `std/os.ore` wraps `exit`, `write`, `getpid` and
`thread_id` (XNU numbers from `bsd/kern/syscalls.master`).

### Calling C: `extern fn`

```rust
extern fn pthread_create(t: *u64, attr: u64, start: u64, arg: u64) -> u64;
```

On arm64 Ore's calling convention *is* the C one: args in x0..x5, result in
x0, x19..x28 callee-saved, sp 16-byte aligned. So an extern call is just
`bl _pthread_create`, and an Ore function can be handed to C as a callback.

### Threads (= multicore)

```rust
import "std/thread.ore";
reg t = spawn(worker, 42);      // pthread_create: worker(42) on a new thread
reg result = join(t);           // pthread_join: worker's return value
cpu_count()                     // sysctlbyname("hw.ncpu")
```

The kernel spreads threads over every core. `tests/hosted/threads.ore`
runs 8 threads: user time is about 7× wall time.

### Atomics and locks (all targets)

| Ore | x86 | ARM |
|---|---|---|
| `atomic_add(p, v)` → old | `lock xadd` | `ldaxr` / `add` / `stlxr` / `cbnz` retry loop |
| `atomic_swap(p, v)` → old | `xchg` | `ldaxr` / `stlxr` loop |
| `atomic_cas(p, expect, new)` → old | `lock cmpxchg` | `ldaxr` / `cmp` / `stlxr` loop |
| `atomic_load(p)` / `atomic_store(p, v)` | `mov` / `xchg` | `ldar` / `stlr` |
| `pause()` | `pause` | `yield` |

`std/sync.ore` builds `lock`, `unlock` and `try_lock` (a test-and-test-and-set
spinlock) from these. Run `examples/threads.ore` to see a plain `x += 1` from 8
cores lose updates while `atomic_add` gets the exact count.

### What a process can't do

Interrupt handlers, `vectors`, `irq_on`, `wait`, port I/O and `msr` are
compile errors on macOS: the CPU would trap them in user mode. Wrap that kind
of code in `#[bare] { }`.

## Text UI: `std/ui.ore`

One library, three targets: it speaks ANSI escape codes. On bare metal they
go out of the UART (QEMU shows them in your terminal, and sends your keys
back into the UART). On macOS they go to stdout, and keys come from stdin.

```rust
import "std/ui.ore";

ui_begin();                                   // alternate screen, no cursor, raw keys
ui_panel(0, 2, 24, 8, "Services", Color.Cyan);
ui_list(2, 4, 20, names, 4, selected);        // names: array of string addresses
ui_bar(36, 4, 24, load, 100, Color.BrightGreen);
ui_text(2, 12, "frame "); ui_num(frame);
ui_flush();                                   // one write for the whole frame
reg k = ui_key();                             // KEY_NONE if nothing was pressed
if k == KEY_UP { ... }
ui_end();                                     // the terminal is back to normal
```

| | x86 bare | ARM bare | macOS |
|---|---|---|---|
| output | 16550 UART, `out` | PL011 UART, MMIO | `write` syscall (retries partial writes) |
| keys | UART line-status bit 0, `in` | PL011 `FR.RXFE` | raw terminal (termios, VMIN 0), or `O_NONBLOCK` for pipes |
| `ui_sleep_ms` | PIT channel 2 one-shot | `cntvct` / `cntfrq` | `usleep` |

Drawing goes into a 16 KiB buffer, and `ui_flush()` sends a frame in one go.
Arrow keys arrive as `ESC [ A..D`, and `ui_key()` decodes them into
`KEY_UP`/`DOWN`/`LEFT`/`RIGHT`. `examples/ui_demo.ore` is a small
interactive dashboard: a menu, live bars and a status line.

Run it in QEMU with `--timeout 0`, so it doesn't stop after 10 s. Your
keystrokes go through QEMU's serial console, so type `q` to quit
(Ctrl-C reaches QEMU itself).

## Native GUI on macOS: `std/gui.ore`

```rust
import "std/gui.ore";

gui_init();
gui_window(440, 300, "Ore GUI demo");
gui_heading(20, 16, 400, 30, "Native macOS, from Ore");
reg input = gui_input(20, 90, 290, 24, "type a task...");
gui_button(320, 88, 100, 30, "Add", 1);          // 1 = the event id
reg bar = gui_progress(20, 192, 400, 20);
loop {
    reg kind, value = gui_wait(30);               // up to 30 ms
    if kind == EV_CLOSE { break; }
    if kind == EV_BUTTON && value == 1 { ... }
    if kind == EV_KEY && value == KEY_UP { ... }  // same key codes as std/ui.ore
}
```

There's no C or Objective-C anywhere. The library calls the Objective-C
runtime like any other C library:

| Objective-C | Ore |
|---|---|
| `[NSApplication sharedApplication]` | `msg(objc_getClass("NSApplication"), "sharedApplication")` |
| `[window setTitle: s]` | `msg1(gui_win, "setTitle:", nsstring(t))` |
| `[NSWindow initWithContentRect: NSMakeRect(...) ...]` | `msg_rect(...)`: inline asm `scvtf d0..d3` builds the four `double`s |
| a target/action button handler | `objc_allocateClassPair` + `class_addMethod(cls, sel, gui_on_click, "v@:@")`, where `gui_on_click` is a plain Ore fn |
| `NSRect r = [view bounds]` | the call, then `fcvtzs` reads `d2`/`d3` back into integer registers |

This works because on arm64 the Objective-C calling convention is the C one,
and Ore's register use matches it.

Linking: `link "-framework", "AppKit";` emits `.linker_option` into the
object file, and `orec` also passes it to the linker command line. AppKit is
only reached through `objc_getClass`, so the linker would otherwise drop it
as unused.

## OML: QML-style markup for native macOS UIs

Design the UI in `.oml` files, write the behaviour in Ore, and let either
side call the other.

```qml
// app.oml
import "logic.ore"                 // Ore code: handlers call it directly
import "TaskItem.oml"              // a component: file name = type name

Window {
    title: "Ore Tasks"; width: 480; height: 440
    Column {
        padding: 20; spacing: 12
        Text { text: "My tasks"; font: "heading" }
        Text { id: summary; text: summary_text(); color: "secondary" }   // live binding
        Row {
            spacing: 8
            TextField { id: input; width: 330; placeholder: "What needs doing?"; onAccepted: add_task() }
            Button { text: "Add"; onClicked: add_task() }
        }
        Rectangle {
            color: "quaternaryLabelColor"; radius: 8; padding: 10; width: 440; height: 190
            Column { id: list; spacing: 6; onCreated: { add_named_task(this, "Ship it"); } }
        }
        ProgressBar { width: 440; value: percent_done() }                 // live binding
    }
}
```

```qml
// TaskItem.oml — a reusable component
Row {
    spacing: 8
    property alias title: label.text      // TaskItem_set_title(item, s) / TaskItem_title(item)
    property alias done: box.checked      // TaskItem_set_done(item, 1) / TaskItem_done(item)
    CheckBox { id: box; onToggled: task_toggled(dom_parent(this)) }
    Text { id: label; width: 300 }
    Button { text: "Remove"; onClicked: remove_task(dom_parent(this)) }
}
```

```rust
// logic.ore — the behaviour, working on the DOM
fn add_task() {
    reg title: *u8 = dom_text(dom_find("input"));
    reg item = new_TaskItem(dom_find("list"));     // create a component
    TaskItem_set_title(item, title);
    dom_set_text(dom_find("input"), "");
}
fn remove_done() {                                  // walk and edit the tree
    reg c = dom_first_child(dom_find("list"));
    while c != 0 {
        reg next = dom_next_sibling(c);
        if TaskItem_done(c) != 0 { dom_remove(c); }
        c = next;
    }
}
```

Run the markup directly: `orec run examples/oml/app.oml --target arm-macos`
(the root `.oml` gets a generated `main`). Or import it from your own Ore
`main` and call `dom_run(new_app(0))`.

**How it works.** There's no markup interpreter. When the preprocessor meets
`import "X.oml"`, it translates the markup into Ore source and pastes that,
the same way any import is pasted. `orec expand app.oml` shows the result:

| markup | generated Ore |
|---|---|
| `Text { id: label; width: 300 }` | `let n4: u64 = dom_new(DOM_TEXT, n1); dom_set_id(n4, "label"); dom_set_width(n4, 300);` |
| `onClicked: add_task()` | `fn __oml_app_h7(this_: u64, key_: u64) { ... add_task(); }` + `dom_on_click(n, __oml_app_h7);` |
| `value: percent_done()` | `fn __oml_app_b9(this_: u64) { dom_set_value(this, percent_done()); }` + `dom_bind(n, __oml_app_b9);` |
| file `TaskItem.oml` | `fn new_TaskItem(parent: u64) -> u64 { ... }` |
| `property alias title: label.text` | `TaskItem_set_title(node, v)` and `TaskItem_title(node)` |

Every generated line keeps its `.oml` line number, so a typo inside a handler
(`onClicked: no_such_fn()`) is reported as `app.oml:12: unknown function`.

**The DOM** (`std/dom.ore`) is a tree of nodes over AppKit views. Layout runs
in Ore: sizes are measured bottom-up (leaves use AppKit's `fittingSize`),
then positions are set top-down. After each event, every binding is
re-evaluated and the tree is laid out again if a size changed.

| | |
|---|---|
| find | `dom_find("id")`, `dom_find_in(node, "id")` (ids inside a component instance are local to it) |
| walk | `dom_parent`, `dom_first_child`, `dom_next_sibling`, `dom_child_count`, `dom_kind` |
| read / write | `dom_text`/`dom_set_text`, `dom_set_num`, `dom_value`/`dom_set_value`, `dom_checked`/`dom_set_checked`, `dom_visible`/`dom_set_visible`, `dom_set_enabled`, `dom_set_color`, `dom_set_font`, `dom_set_x/_y/_width/_height/_spacing/_padding` |
| create / delete | `dom_new(DOM_TEXT, parent)`, `new_<Component>(parent)`, `dom_remove(node)`, `dom_clear(node)` |
| events | `dom_on_click(node, f)`, `dom_on_accept(node, f)`, `dom_bind(node, f)`, `dom_run(root)`, `dom_step(ms)`, `dom_quit()` |

Element properties: everything has `id x y width height visible onCreated`;
Window `title interval onTimer onKey padding`; Column/Row `spacing padding`;
Rectangle `color radius padding`; Text `text number color font`; Button
`text enabled color font onClicked`; CheckBox `text checked enabled
onClicked/onToggled`; TextField `text placeholder enabled font onAccepted`;
ProgressBar `value` (0–100). Handlers can use `this` (the node) and `key`.

## Live PostgreSQL tables: `std/pgmirror.ore` (oredb)

`oredb/` is a Rust library that keeps live copies of PostgreSQL tables
by following a **standby's physical WAL**. It uses no logical decoding,
`wal_level` stays `replica`, and nothing changes on the primary. Ore uses
it as a built-in library:

```rust
import "std/pgmirror.ore";

reg m = oredb_open("host=127.0.0.1 port=54322 user=oredb password=oredb dbname=oredb", "public.orders");
loop {
    reg op: i64 = oredb_next(m, 1000);            // PG_NONE after 1 s of quiet
    if op == PG_UPDATE {
        puts(oredb_key(m));                       // the primary key
        puts(oredb_value(m, PG_NEW, 2));          // column 2 of the new row (0 = NULL)
    }
}
```

```
INSERT public.orders [10] id=10 item=from psql qty=3 note=via physical WAL
UPDATE public.orders [6] id=6 item=new item qty=42 note=hello
DELETE public.orders [2] id=2 item=item 2 qty=102 note=NULL
```

Build it once with `cd oredb && cargo build --release`. The binding links
`liboredb.a` through `link "-L{ore}/oredb/target/release", "-loredb";`,
where `{ore}` in a `link` argument is the Ore installation folder.
`oredb/README.md` explains how it works and how it is tested.

## Ore Hub

`hub/` is a web app around `orec` and `oredb` for teams: organizations and
roles, PostgreSQL connections with a SQL IDE and a psql-style console, live
change capture into a searchable log store, agents that reach databases on
private networks, and an Ore IDE that builds and runs programs in a sandbox.
It is one Go binary, `orehub`, with its data in SQLite. `hub/README.md` says
how to run it; its docs (also served at `/docs` in the Hub) are in
`web/content/docs/hub/`.

## Target-specific code

```rust
#[x86] { fn putc(c: u8) { outb(0x3F8, c); } }       // port I/O: outb/outw/outl, inb/inw/inl
#[arm] { fn putc(c: u8) { u32[0x0900_0000] = c; } } // memory-mapped I/O
#[bare]   { }      // QEMU kernels (x86 and arm)
#[macos]  { }      // the macOS target
#[hosted] { }      // any OS target
asm { "hlt #0xf000" }        // raw lines, emitted verbatim
asm x86 { "rdtsc" }          // only on one target
asm { "add {c}, {a}, {b}" }  // {name} -> that variable's register (x21, x19, x20)
```

`{name}` works for `reg` variables, params, constants (their value) and
statics/functions (their symbol). `{{` writes a literal brace.

## Intrinsics

| Ore | x86 | ARM |
|---|---|---|
| `irq_on()` / `irq_off()` | `sti` / `cli` | `msr daifclr, #2` / `msr daifset, #2` |
| `wait()` | `hlt` | `wfi` |
| `barrier()` | `mfence` | `dsb sy` |
| `cycles()` | `rdtsc` | `mrs cntvct_el0` |
| `clz(x)` / `ctz(x)` | `bsr`/`bsf` + `cmovz` (64 for 0) | `clz` / `rbit`+`clz` |
| `popcount(x)` | `popcnt` | bit-trick sequence (base AArch64 has no scalar popcount) |
| `bswap16/32/64(x)` | `rol ax, 8` / `bswap` | `rev16` / `rev` |
| `rotl(x, n)` / `rotr(x, n)` | `rol` / `ror` | `ror` (rotl n = ror 64-n) |
| `outb/outw/outl(port, v)`, `inb/inw/inl(port)` | `out` / `in` | error: ARM uses MMIO |
| `mrs("reg")`, `msr("reg", v)` | error | system registers |

## Interrupts

```rust
isr on_tick() {                      // saves every register, ends with iretq / eret
    ticks += 1;
    timer_ack();
}
isr page_fault(err: u64) { }         // x86: the CPU-pushed error code arrives in r0

#[x86] { vectors { 3 => on_break, 32 => on_tick } }     // IDT entries
#[arm] { vectors { sync => on_break, irq => on_tick } } // VBAR_EL1 slots
```

* x86: the compiler emits `__ore_vectors_init`, which fills 16-byte IDT gates
  and runs `lidt`. ARM: it emits a 2 KiB-aligned vector table (16 slots × 128
  bytes) and sets `vbar_el1`. The boot stub calls it before `main`.
* `vectors` blocks are merged, so each imported driver can add its own entries.
* `std/timer.ore` provides `timer_start(hz)` / `timer_ack()`: 8259 PIC + 8254 PIT
  on x86, GICv2 + generic timer on ARM. Its hardware registers are declared as
  `struct`s with `@` offsets.
* An isr can't be called from code, can't return a value, and must be listed
  in `vectors`. Each of these is a compile error.

Both branches are always *parsed*, so a typo in the ARM branch is caught on x86 too.

## import = paste

```rust
import "std/serial.ore";     // anywhere: top level, between items, inside a function body
```

The line is replaced by the file's contents, right where it stands, like a
macro or C's `#include`. Rules:

* it must be alone on its line
* a file with a `#once` line guards itself: after the first paste, every
  import of it is skipped (all std files do this, so `import "std/io.ore";`
  and `import "std/os.ore";` together just work)
* `import once "file.ore";` skips the paste if that file was already pasted
  earlier, which works as an include guard. The std files use it to share
  `os.ore`
* the path is searched next to the importing file, then in `-I` dirs, then the
  compiler's folder (so `std/...` always works)
* import cycles are an error; importing a file twice pastes it twice
* errors and asm comments still point at the original `file:line`
* `orec expand` shows the pasted result with `>>> import` / `<<< end import` markers

## How it boots

| | x86-64 | AArch64 |
|-|--------|---------|
| QEMU | `qemu-system-x86_64 -kernel prog.bin` | `qemu-system-aarch64 -M virt -kernel prog.elf` |
| boot stub | Multiboot → page tables → long mode → `main` | stack + zero .bss → `main` (EL1) |
| console | 16550 UART, port 0x3F8 | PL011 UART, MMIO 0x0900_0000 |
| exit code | `isa-debug-exit` port 0xF4 | semihosting `SYS_EXIT_EXTENDED` |

Stubs: `runtime/<arch>/boot.s`, linker scripts `runtime/<arch>/link.ld`.

## Layout

```
src/preprocess.rs   import pasting + file:line map
src/lexer.rs        tokens
src/parser.rs       AST; resolves #[x86]/#[arm]
src/codegen.rs      AST -> target vocabulary (acc/tmp machine)
src/lint.rs         warnings (parameter read after a call)
src/target/         x86_64.rs, aarch64.rs: the only CPU-specific code
std/io.ore          puts/putc/put_dec on every target (UART or write syscall)
std/os.ore          exit + macOS syscall wrappers
std/thread.ore      spawn / join / cpu_count (macOS, pthreads)
std/sync.ore        spinlock on atomics (all targets)
std/timer.ore       timer interrupts (bare metal; + per-core local APIC timer on x86)
std/multicore.ore   cores_start / core_id (bare metal)
std/sched.ore       preemptive multicore scheduler (bare metal)
std/ui.ore          text UI: colors, panels, bars, menus, keys (all targets)
std/gui.ore         native macOS GUI: windows, buttons, fields, progress bars (AppKit)
std/dom.ore         the DOM behind .oml: nodes, layout, bindings, events
std/pgmirror.ore    live PostgreSQL tables via oredb (macOS)
oredb/              Rust: physical-WAL table mirror for PostgreSQL 16
hub/                Ore Hub: Go server (orehub) + Preact UI in hub/ui
web/content/docs/   the docs for Ore, oredb, Assay and the Hub (shown at /docs)
web/                the old Next.js Hub, replaced by hub/
src/oml.rs          OML markup -> Ore translator (runs inside the preprocessor)
examples/oml/       app.oml + TaskItem.oml + logic.ore
tests/hosted/       macOS-only programs: syscalls, threads
tests/programs/     each .ore runs on x86, arm and macOS and must match its .out
```

## Roadmap

1. ~~lexer, parser, x86 + ARM backends, QEMU boot, import~~ ✅
2. ~~CPU flags as conditions (`cmp`, `test`, `carry`, `overflow`, ...)~~ ✅
3. ~~`isr` + `vectors`, timer interrupts on both CPUs~~ ✅
4. ~~structs with layout + `@` MMIO offsets, `sizeof`, local arrays, `&field`~~ ✅
5. ~~function pointers, jump tables, asm `{var}` operands, CPU intrinsics~~ ✅
6. ~~enums, `match` with jump tables, bit fields, two return values, `repeat`, bit intrinsics, param-after-call warning~~ ✅
7. ~~macOS target: `syscall`, `extern fn`, threads, atomics, spinlocks, `import once`~~ ✅
8. ~~bare-metal multicore (PSCI / APIC SIPI) + a preemptive thread scheduler on the timer interrupt~~ ✅
9. Linux / Windows targets
10. RISC-V backend (one more file in `src/target/`)

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT](LICENSE-MIT), at your option.
