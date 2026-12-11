# Ore roadmap item 8: multicore + scheduler + display lib + demo

## 1. extern static (compiler)
- parser: `extern static NAME: Ty;` at top level (like extern fn)
- codegen: register as global Var { loc: Loc::Static(name) } without emitting
- lets std libs reach boot-stub symbols (mailbox, trampoline)

## 2. ARM boot.s: mailbox park
- non-core0 cores park waiting on `__ore_ap_go` (wfe + poll)
- core0 release: write `__ore_ap_entry` (fn addr), dsb, go=1, sev
- per-AP stacks in boot.s .bss (3 x 64K), stack for core i
- main.rs run: add `-smp 4` for both archs

## 3. std/multicore.ore
- extern statics: __ore_ap_go, __ore_ap_entry (arm); __ore_ap_trampoline/_end (x86)
- core_id(): mrs mpidr & 0xff / LAPIC id
- cores_start(entry): arm = mailbox+sev; x86 = copy trampoline to 0x8000,
  fill cr3/entry/stacks at tramp+offset, INIT + SIPI x2 via LAPIC ICR
- x86 trampoline in boot.s: .code16 (ds=cs, cs-relative data labels), values
  passed to 32-bit in edi=cr3 ebp=entry esi=stacks; LAPIC id picks stack;
  data at fixed literal addresses 0x8300.. (code first, .org 0x300 data)

## 4. std/sched.ore: preemptive scheduler (timer isr)
- Task { ctx: [u64;34], idx, state(free/ready/running), runs, last_core, name }
- per-core current[4]; global tasks[16] scan, runq spinlock
- tick isr: save ctx (frame from stack + callee-saved from regs), timer_ack(),
  bl sched_pick (Ore fn), rewrite frame + callee regs, eret/iretq
- sched_pick: core_id(), find next READY after old.idx, states, current[core]
- spawn(f, arg): allocate stack slot (atomic bump), fabricate initial ctx
  arm: frame order [x16..x0] x0=arg at ctx[19], sp=top-160, elr=f, spsr=5
  x86: regs push order, rip=f, rflags=0x202, rsp=top-160, rdi=arg
- sched_start(hz): slot for boot ctx (RUNNING), timer_start (core0) /
  lapic_timer_start (APs), irq_on, loop { wait() }
- arm ap: GICC init per core (banked) via timer_start; x86 AP: LAPIC timer
  (empirically calibrated count), EOI both PIC+LAPIC in timer_ack
- vectors blocks live in the lib (merge): x86 32 => tick, arm irq => tick

## 5. std/term.ore: display control (ANSI over serial)
- clear, goto(x,y), fg/bg colors, attr reset, box/panel drawing, banner
- input: serial rx poll (x86 COM1 LSR bit0 inb, arm PL011 FR bit4)

## 6. examples/todo.ore: interactive bare-metal todo dashboard
- shared todo list (spinlock), workers on all cores pulling NEW items,
  per-core stats (switches, runs), atomic vs race counters
- commands: help add done undo del list cores stress quit
- full-screen ANSI redraw ~4Hz, prompt line editing

## 7. Tests
- sched/multicore demo non-interactive check (piped stdin, timeout run)
- cargo test all green
