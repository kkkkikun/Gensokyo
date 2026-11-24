# Verify fresh entry still starts with f0..f31=0 and fcsr=0 after fork/fault probe.
.option norelax
.section .rodata
ok_msg: .ascii "FP POST-FORK FRESH ENTRY ZEROED OK\n"
ok_len = . - ok_msg
fail_msg: .ascii "FP FAIL: post-fork initial FP state non-zero\n"
fail_len = . - fail_msg

.section .text
.globl _start
_start:
    la t6, init_buf
    fsd f0, 0*8(t6)
    fsd f1, 1*8(t6)
    fsd f2, 2*8(t6)
    fsd f3, 3*8(t6)
    fsd f4, 4*8(t6)
    fsd f5, 5*8(t6)
    fsd f6, 6*8(t6)
    fsd f7, 7*8(t6)
    fsd f8, 8*8(t6)
    fsd f9, 9*8(t6)
    fsd f10, 10*8(t6)
    fsd f11, 11*8(t6)
    fsd f12, 12*8(t6)
    fsd f13, 13*8(t6)
    fsd f14, 14*8(t6)
    fsd f15, 15*8(t6)
    fsd f16, 16*8(t6)
    fsd f17, 17*8(t6)
    fsd f18, 18*8(t6)
    fsd f19, 19*8(t6)
    fsd f20, 20*8(t6)
    fsd f21, 21*8(t6)
    fsd f22, 22*8(t6)
    fsd f23, 23*8(t6)
    fsd f24, 24*8(t6)
    fsd f25, 25*8(t6)
    fsd f26, 26*8(t6)
    fsd f27, 27*8(t6)
    fsd f28, 28*8(t6)
    fsd f29, 29*8(t6)
    fsd f30, 30*8(t6)
    fsd f31, 31*8(t6)
    frcsr t0
    sd t0, 32*8(t6)

    la t0, init_buf
    li t1, 33
1:
    ld t2, 0(t0)
    bnez t2, .Lfail
    addi t0, t0, 8
    addi t1, t1, -1
    bnez t1, 1b

    li a0, 1
    la a1, ok_msg
    li a2, ok_len
    li a7, 64
    ecall
    li a0, 0
    li a7, 93
    ecall

.Lfail:
    li a0, 1
    la a1, fail_msg
    li a2, fail_len
    li a7, 64
    ecall
    li a0, 97
    li a7, 93
    ecall

.section .data
.balign 8
init_buf: .zero 264
