# OpenSBI HSM enters S-mode in physical addressing with a0=hart,
# a1=opaque logical index. Never touch the boot stack or clear BSS.
.section .text.secondary,"ax"
.balign 4
.globl secondary_entry
secondary_entry:
    csrci sstatus, 2
    csrw sie, zero
    li t0, 0x6000
    csrc sstatus, t0
    csrw satp, zero
    sfence.vma
    .option push
    .option norelax
    la gp, __global_pointer$
    .option pop
    beqz a1, 1f
    li t0, {limit}
    bgeu a1, t0, 1f
    # Stack i spans [(i-1)*stride,i*stride), top aligned to 16.
    la sp, SECONDARY_STACKS
    slli t0, a1, {shift}
    add sp, sp, t0
    fence rw,rw
    # The checked logical index selects a disjoint trap stack and header.
    la tp, CPU_TRAPS
    li t0, {stack}
    add tp, tp, t0
    li t0, {stride}
    mul t0, t0, a1
    add tp, tp, t0
    sd a1, 0(tp)
    tail secondary_main
1:
    wfi
    j 1b
