.section .text.entry
.globl _start
.type _start, @function
_start:
    # PLV0, interrupts off, direct addressing (DA=1, PG=0).
    li.w $t0, 8
    csrwr $t0, 0x0
    # LP64S kernel: keep FPU/LSX/LASX disabled until user context management exists.
    csrwr $zero, 0x2
    la.local $sp, boot_stack_top
    # Preserve QEMU direct-boot a0=argc, a1=cmdline, a2=EFI system table.
    bl rust_main
1:
    idle 0
    b 1b
