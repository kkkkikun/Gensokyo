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
    call rust_main
1:
    wfi
    j 1b
