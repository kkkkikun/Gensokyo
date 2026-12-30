# RISC-V 64 physical entry point (`_start`) after OpenSBI jumps to 0x80200000.
#
# Entry convention: `a0` = boot hart ID, `a1` = physical DTB address.
# Disables S-mode interrupts and FPU (`sstatus.FS = Off`), ensures Sv39 paging
# is off, initializes `gp` and the 16-byte aligned 256 KiB `boot_stack_top`,
# and transfers control to `rust_main(a0, a1, a2)`.
.section .text.entry
.globl _start
.type _start, @function
_start:
    csrci sstatus, 2
    csrw sie, zero
    # Integer-only kernel target: leave floating-point state inaccessible.
    li t0, 0x6000
    csrc sstatus, t0
    csrw satp, zero
    sfence.vma
    .option push
    .option norelax
    la gp, __global_pointer$
    .option pop
    la sp, boot_stack_top
    # Preserve OpenSBI a0=hart ID and a1=DTB; no third boot argument on RV.
    li a2, 0
    # CPU zero owns the first privileged stack. Its index is zeroed by BSS.
    .if {per_cpu}
    la tp, CPU_TRAPS
    li t0, {stack}
    add tp, tp, t0
    .endif
    call rust_main
1:
    wfi
    j 1b
