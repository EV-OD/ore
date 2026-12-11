// Ore AArch64 boot stub
//
// QEMU `-M virt -kernel prog.elf` jumps straight to _start at EL1 with the
// MMU off. This stub:
//   1. sets up the stack
//   2. zeroes .bss
//   3. installs the vector table if the program declared `vectors { }`
//   4. calls the Ore `main` function
//   5. exits QEMU via semihosting SYS_EXIT_EXTENDED with main's return value

    .section .text.boot, "ax"
    .global _start
_start:
    // core 0 boots; the others park until `cores_start()` releases them
    mrs   x4, mpidr_el1
    and   x4, x4, #0xff
    cbnz  x4, park

    adrp  x0, boot_stack_top
    add   x0, x0, :lo12:boot_stack_top
    mov   sp, x0

    adrp  x0, __bss_start
    add   x0, x0, :lo12:__bss_start
    adrp  x1, __bss_end
    add   x1, x1, :lo12:__bss_end
1:  cmp   x0, x1
    b.hs  2f
    str   xzr, [x0], #8
    b     1b
2:
    // if the program has a `vectors { }` block, install VBAR_EL1 first
    ldr   x0, vectors_init_addr
    cbz   x0, 3f
    blr   x0
3:
    bl    main

    // semihosting: x0 = SYS_EXIT_EXTENDED (0x20), x1 -> { reason, code }
    adrp  x1, exit_block
    add   x1, x1, :lo12:exit_block
    movz  x2, #0x2, lsl #16
    movk  x2, #0x0026                  // ADP_Stopped_ApplicationExit = 0x20026
    str   x2, [x1]
    str   x0, [x1, #8]
    mov   x0, #0x20
    hlt   #0xf000

// Secondary cores wait here from reset. std/multicore.ore's cores_start()
// writes __ore_ap_entry (the function they should run), then sets __ore_ap_go
// with a barrier in between and fires `sev` to wake everyone.
park:
    mrs   x4, mpidr_el1
    and   x4, x4, #0xff               // our core number: 1, 2, 3 ...
park_wait:
    wfe
    adrp  x0, __ore_ap_go
    add   x0, x0, :lo12:__ore_ap_go
    ldr   x0, [x0]
    cbz   x0, park_wait
    dmb   ish                         // go=1 seen: entry is valid now
    adrp  x2, __ore_ap_entry
    add   x2, x2, :lo12:__ore_ap_entry
    ldr   x2, [x2]                    // the function to run
    adrp  x3, __ore_ap_stacks
    add   x3, x3, :lo12:__ore_ap_stacks
    lsl   x1, x4, #16                 // core * 65536
    add   x3, x3, x1                  // this core's stack top
    mov   sp, x3
    ldr   x5, vectors_init_addr       // same vector table as core 0
    cbz   x5, 1f
    blr   x5
1:
    mov   x0, x4                      // ap_main(core)
    blr   x2
    b     park_wait                   // never returns (ap_main loops forever)

// PSCI CPU_ON (QEMU's `virt` board holds the secondary cores in reset until
// core 0 turns them on with an SMC/HVC call; the `wfe` park loop above is
// for machines that really do start every core at reset). The call passes
// the core number as the context id, which PSCI delivers in x0 here.
    .global __ore_psci_entry
__ore_psci_entry:
    mov   x4, x0                      // core number (from the context id)
    adrp  x1, __ore_ap_stacks
    add   x1, x1, :lo12:__ore_ap_stacks
    lsl   x2, x4, #16
    add   x1, x1, x2                  // this core's stack top
    mov   sp, x1
    ldr   x5, vectors_init_addr       // install the vector table like core 0
    cbz   x5, 1f
    blr   x5
1:
    mov   x0, x4
    adrp  x2, __ore_ap_entry
    add   x2, x2, :lo12:__ore_ap_entry
    ldr   x2, [x2]                    // the function to run
    blr   x2                          // ap_main(core)
2:  wfe
    b     2b

    .balign 8
vectors_init_addr:
    .quad __ore_vectors_init           // 0 when the program has no `vectors`
    .weak __ore_vectors_init

    .section .bss
    .align 4
    .global __ore_ap_go                // 0 = wait, 1 = go (written by core 0)
__ore_ap_go:
    .skip 8
    .global __ore_ap_entry             // the AP entry function (written by core 0)
__ore_ap_entry:
    .skip 8
    .global __ore_ap_stacks            // 64 KiB per secondary core, tops spaced 64 KiB
__ore_ap_stacks:
    .skip 196608
exit_block:
    .skip 16
    .align 12
boot_stack:
    .skip 65536
boot_stack_top:
