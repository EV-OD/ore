/* Ore x86-64 kernel layout: flat image loaded at 1 MiB by Multiboot */
ENTRY(_start32)

SECTIONS
{
    . = 0x100000;
    _load_start = .;

    .text : {
        KEEP(*(.multiboot))
        *(.text.boot)
        *(.aptramp)
        *(.text*)
    }
    .rodata : { *(.rodata*) }
    .data   : { *(.data*) }
    _load_end = .;

    .bss : {
        *(.bss*)
        *(COMMON)
    }
    _bss_end = .;

    /DISCARD/ : { *(.comment) *(.note*) *(.eh_frame*) }
}
