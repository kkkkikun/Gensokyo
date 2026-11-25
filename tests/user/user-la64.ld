OUTPUT_ARCH(loongarch)
ENTRY(_start)
SECTIONS {
    /* LoongArch GNU ld defaults MAXPAGESIZE to 0x4000 (16 KiB); starting below
     * 0x4000 without overriding page size pulls the ELF header (vaddr 0) into
     * PT_LOAD and triggers SegmentOutsideUserWindow. */
    . = 0x4000;
    .text : { *(.text .text.*) }
    .rodata : { *(.rodata .rodata.*) }
    .data : { *(.data .data.*) }
    .bss : { *(.bss .bss.*) *(COMMON) }
}
