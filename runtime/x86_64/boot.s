# Ore x86-64 boot stub (AT&T syntax)
#
# QEMU loads us with `-kernel` using Multiboot v1. Multiboot drops us in
# 32-bit protected mode, so this stub:
#   1. builds identity-mapped page tables for the first 1 GiB (2 MiB pages)
#   2. turns on PAE + long mode + paging
#   3. far-jumps into 64-bit code
#   4. installs the IDT if the program declared `vectors { }`
#   5. calls the Ore `main` function
#   6. writes main's return value to the isa-debug-exit port (0xf4),
#      which makes QEMU exit with status (code << 1) | 1

    .set MB_MAGIC, 0x1BADB002
    .set MB_FLAGS, 0x00010003          # page-align | mem-info | address fields valid
    .set MB_CHECK, -(MB_MAGIC + MB_FLAGS)

    .section .multiboot, "a"
    .align 4
mb_header:
    .long MB_MAGIC
    .long MB_FLAGS
    .long MB_CHECK
    .long mb_header                    # header_addr
    .long _load_start                  # load_addr
    .long _load_end                    # load_end_addr
    .long _bss_end                     # bss_end_addr (loader zeroes the bss)
    .long _start32                     # entry_addr

    .section .text.boot, "ax"
    .code32
    .global _start32
    .weak __ore_vectors_init           # defined only when a program has `vectors`
_start32:
    cli
    movl $boot_stack_top, %esp

    # PML4[0] -> PDPT, PDPT[0] -> PD, PDPT[3] -> PD3
    movl $pdpt, %eax
    orl  $0x3, %eax                    # present | writable
    movl %eax, pml4
    movl $pd, %eax
    orl  $0x3, %eax
    movl %eax, pdpt
    movl $pd3, %eax
    orl  $0x3, %eax
    movl %eax, pdpt+24                 # PDPT[3]: the 3-4 GiB window, home of
                                       # the local APIC (0xFEE00000) and other
                                       # memory-mapped devices

    # PD[i] = i * 2MiB | present | writable | huge
    xorl %ecx, %ecx
1:  movl %ecx, %eax
    shll $21, %eax
    orl  $0x83, %eax
    movl %eax, pd(,%ecx,8)
    incl %ecx
    cmpl $512, %ecx
    jne  1b

    # PD3[i] = 3 GiB + i * 2MiB | present | writable | huge
    xorl %ecx, %ecx
2:  movl %ecx, %eax
    shll $21, %eax
    orl  $0xC0000000, %eax
    orl  $0x83, %eax
    movl %eax, pd3(,%ecx,8)
    incl %ecx
    cmpl $512, %ecx
    jne  2b

    movl $pml4, %eax
    movl %eax, %cr3

    movl %cr4, %eax
    orl  $(1 << 5), %eax               # CR4.PAE
    movl %eax, %cr4

    movl $0xC0000080, %ecx             # EFER MSR
    rdmsr
    orl  $(1 << 8), %eax               # EFER.LME
    wrmsr

    movl %cr0, %eax
    orl  $0x80000001, %eax             # CR0.PG | CR0.PE
    movl %eax, %cr0

    lgdt gdt64_ptr
    ljmp $0x08, $long_mode

    .code64
long_mode:
    movw $0x10, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movw %ax, %fs
    movw %ax, %gs
    movabsq $boot_stack_top, %rsp

    # if the program has a `vectors { }` block, install its IDT first
    movabsq $__ore_vectors_init, %rax
    testq %rax, %rax
    jz    3f
    call  *%rax
3:
    call main

    outb %al, $0xf4                    # isa-debug-exit: QEMU exits with (al << 1) | 1
2:  hlt
    jmp 2b

    .section .rodata
    .align 8
gdt64:
    .quad 0                            # null
    .quad 0x00AF9A000000FFFF           # 0x08: 64-bit code
    .quad 0x00CF92000000FFFF           # 0x10: data
gdt64_ptr:
    .word gdt64_ptr - gdt64 - 1
    .quad gdt64

    .section .bss
    .align 4096
pml4:   .skip 4096
pdpt:   .skip 4096
pd:     .skip 4096
pd3:    .skip 4096
boot_stack:
    .skip 65536
boot_stack_top:

# ---------------------------------------------------------------- AP trampoline
#
# Secondary cores sit in "wait for STARTUP" after the INIT IPI. cores_start()
# (in std/multicore.ore) copies this page to physical 0x8000, fills in the
# mailbox words (fixed offsets, below), and sends a STARTUP IPI with vector 8,
# which jumps every AP to 0x8000 in 16-bit real mode (CS = 0x0800, IP = 0).
#
#   0x8300: cr3        (core 0's page tables; everything below 4 GiB is mapped)
#   0x8308: entry      (Ore ap_main, called with the APIC id in rdi)
#   0x8310: stacks     (base of the per-AP 64 KiB stacks, one per APIC id)
#   0x8320: gdtr       + the trampoline's own tiny GDT at 0x8328
#
# Values travel through registers across the mode switches (everything the
# kernel needs is below 4 GiB, so 32-bit registers carry them fine):
#   edi = cr3, ebp = entry, esi = stacks base, r8 = our APIC id
#
# The code is position-dependent by design: it always runs at 0x8000, so all
# jumps and data references are literals like 0x8100 / 0x8300.

    .section .aptramp, "ax"
    .global __ore_ap_trampoline
__ore_ap_trampoline:
    .code16
    cli
    movl %cs:0x300, %edi               # cr3 (written by core 0)
    movl %cs:0x308, %ebp               # entry
    movl %cs:0x310, %esi               # stacks base
    lgdtl %cs:0x320                    # our own GDT: 32-bit code, data, 64-bit code
    movl %cr0, %eax
    orl  $1, %eax                      # CR0.PE
    movl %eax, %cr0
    ljmp $0x18, $0x8100                # protected mode, 32-bit (selector 0x18 here)

    .org 0x100
    .code32
prot:
    movw $0x10, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movl %cr4, %eax
    orl  $(1 << 5), %eax               # CR4.PAE
    movl %eax, %cr4
    movl $0xC0000080, %ecx             # EFER
    rdmsr
    orl  $(1 << 8), %eax               # EFER.LME
    wrmsr
    movl %edi, %cr3                    # same page tables as core 0
    movl %cr0, %eax
    orl  $0x80000000, %eax             # CR0.PG
    movl %eax, %cr0
    ljmp $0x08, $0x8200                # long mode, 64-bit: 0x08, the same selector
                                       # core 0 uses, so IDT gates and saved CS
                                       # values mean the same thing on every core

    .org 0x200
    .code64
long64:
    # which core are we? the local APIC id (0 = BSP, 1..3 here)
    movl $0xFEE00020, %eax             # LAPIC id register
    movl (%eax), %eax
    shrl $24, %eax
    movq %rax, %r8
    # every AP gets its own 64 KiB stack: stacks + id * 65536
    shlq $16, %rax
    addq %rsi, %rax
    movq %rax, %rsp
    # load the same IDT the boot stub installed on core 0 (if the program
    # has `vectors { }` at all: the weak symbol is 0 otherwise)
    movabsq $__ore_vectors_init, %rax
    testq %rax, %rax
    jz    3f
    call *%rax
3:
    # jump into Ore: ap_main(core) — it never returns
    movq %r8, %rdi
    movl %ebp, %eax
    jmp *%rax
2:  hlt
    jmp 2b

    .org 0x300                         # mailbox words, written by core 0
ap_t_cr3:   .quad 0
ap_t_entry: .quad 0
ap_t_stk:   .quad 0
    .org 0x320
ap_t_gdtr:  .word 0x1F                 # limit: 4 descriptors
            .long 0x8328               # base: the table below
    .org 0x328                         # (gdtr is only 6 bytes: pad up to 0x328)
ap_t_gdt:   .quad 0
            .quad 0x00AF9A000000FFFF   # 0x08: 64-bit code  — same layout as core 0's
            .quad 0x00CF92000000FFFF   # 0x10: data            GDT, so selectors agree
            .quad 0x00CF9A000000FFFF   # 0x18: 32-bit code  (only while climbing)
    .global __ore_ap_trampoline_end
__ore_ap_trampoline_end:
