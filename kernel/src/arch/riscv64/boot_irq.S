# Physical S-mode only. Hardware masks SIE. Kernel tp is trusted throughout
# the bounded probe; save interrupted sp, t0, t1 on its private 32-byte
# aligned frame. No Rust calls, user entry, FP access or nesting.
.section .text.boot_irq,"ax"
.balign 4
.globl cpu_irq_vector
cpu_irq_vector:
    sd sp, -8(tp)
    addi sp, tp, -32
    sd t0, 0(sp)
    sd t1, 8(sp)
    sd sp, {frame}(tp)
    csrr t0, scause
    bgez t0, 3f
    slli t0, t0, 1
    li t1, 10
    beq t0, t1, 1f
    li t1, 2
    bne t0, t1, 3f
    csrci sip, 2
    ld t0, {ipis}(tp)
    addi t0, t0, 1
    sd t0, {ipis}(tp)
    j 2f
1:
    # STIP stays pending until SBI TIME reprograms the comparator.
    li t0, 32
    csrc sie, t0
    ld t0, {ticks}(tp)
    addi t0, t0, 1
    sd t0, {ticks}(tp)
2:
    ld t0, 0(sp)
    ld t1, 8(sp)
    ld sp, 24(sp)
    sret
3:
    # Unexpected exceptions cannot safely resume on the temporary vector.
    csrw sie, zero
    wfi
    j 3b
