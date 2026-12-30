# LoongArch 64 physical entry point (`_start`) loaded directly by QEMU at 0x80200000.
#
# Entry convention: `a0` = argc, `a1` = cmdline, `a2` = physical EFI system table.
# Sets PLV0 with interrupts off and direct physical addressing (`CRMD = 0x8`),
# keeps kernel FPU/LSX/LASX disabled (`EUEN = 0`; user FP is enabled lazily at
# PLV3 boundaries), initializes `boot_stack_top`, and calls `rust_main`.
.section .text.entry
.globl _start
.type _start, @function
_start:
    # PLV0, interrupts off, direct addressing (DA=1, PG=0).
    li.w $t0, 8
    csrwr $t0, 0x0
    # LP64S soft-float kernel: keep FPU/LSX/LASX disabled in PLV0.
    csrwr $zero, 0x2
    la.local $sp, boot_stack_top
    # Preserve QEMU direct-boot a0=argc, a1=cmdline, a2=EFI system table.
    # CPU zero owns the first privileged stack. Its index is zeroed by BSS.
    .if {per_cpu}
    la.local $tp, CPU_TRAPS
    li.d $t0, {stack}
    add.d $tp, $tp, $t0
    .endif
    bl rust_main
1:
    idle 0
    b 1b
