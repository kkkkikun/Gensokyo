# Original directed FP dirtying probe (fault or watchdog timeout).
.option norelax
.section .text
.globl _start
_start:
    li t0, 0xdeadbeef00000000
    .irp idx, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    addi t1, t0, \idx
    fmv.d.x f\idx, t1
    .endr
    li t0, 0x7f
    fscsr t0
#ifdef MODE_TIMEOUT
    li t0, 0x3ff0000000000000
    fmv.d.x f0, t0
    fmv.d.x f1, t0
1:
    fadd.d f0, f0, f1
    j 1b
#else
    # Fault with dirty FP state: unmapped address outside image/heap/stack.
    li t0, 0x20000000
    sd zero, 0(t0)
    li a0, 99
    li a7, 93
    ecall
#endif
