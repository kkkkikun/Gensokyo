# Original directed FP context probe: fresh zero init + 32 FPR/fcsr preserve
# across RESUME syscall, SP=0 sched_yield, and File event resume.
.option norelax
.section .rodata
digits: .ascii "0123456789abcdef"
header: .ascii "FP-STATE-SNAPSHOTS\n"
header_end:
.if (header_end-header) != 19
.error "fp probe header length changed"
.endif
payload_start: .ascii "FP-PAYLOAD-START\n"
payload_end: .ascii "FP-PAYLOAD-END\n"
fail_init_msg: .ascii "FP FAIL: nonzero initial FP state\n"
fail_init_len = . - fail_init_msg

.section .text
.globl _start

.macro snapshot_fp target
    la t6, \target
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
.endm

.macro load_fp base, fcsr_val
    li t0, \base
    .irp idx, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    addi t1, t0, \idx
    fmv.d.x f\idx, t1
    .endr
    li t0, \fcsr_val
    fscsr t0
.endm

_start:
    # Check initial hardware f0..f31 and fcsr BEFORE writing any FP register.
    snapshot_fp init_snapshot
    la t0, init_snapshot
    li t1, 33
1:
    ld t2, 0(t0)
    bnez t2, .Lfail_init
    addi t0, t0, 8
    addi t1, t1, -1
    bnez t1, 1b

    li a0, 1
    la a1, payload_start
    li a2, 17
    li a7, 64
    ecall

    # Round 1: NaN-boxed patterns + fcsr=0x75 across in-slice RESUME (getpid).
    load_fp 0xffffffffdead0000, 0x75
    li a7, 172
    ecall
    snapshot_fp snapshot_one

    # Round 2: signaling-NaN patterns + fcsr=0x5a across SP=0 sched_yield.
    mv s11, sp
    load_fp 0x7ff0000000000001, 0x5a
    li sp, 0
    li a7, 124
    ecall
    snapshot_fp snapshot_two
    mv sp, s11

    # Round 3: sign-bit patterns + fcsr=0x2f across File event (write 0 bytes).
    load_fp 0x80000000beef0000, 0x2f
    li a0, 1
    li a1, 0
    li a2, 0
    li a7, 64
    ecall
    snapshot_fp snapshot_three

    # Encode 3 * 33 = 99 64-bit slots as hex without using SP or libc.
    la t0, snapshot_one
    la t1, output
    li t2, 99
2:
    ld t3, 0(t0)
    li t4, 60
3:
    srl t5, t3, t4
    andi t5, t5, 15
    la a3, digits
    add a3, a3, t5
    lbu a4, 0(a3)
    sb a4, 0(t1)
    addi t1, t1, 1
    addi t4, t4, -4
    bgez t4, 3b
    addi t0, t0, 8
    addi t2, t2, -1
    bnez t2, 2b
    li t0, 10
    sb t0, 0(t1)

    li a0, 1
    la a1, header
    li a2, 19
    li a7, 64
    ecall
    li a0, 1
    la a1, output
    li a2, 1585
    li a7, 64
    ecall
    li a0, 1
    la a1, payload_end
    li a2, 15
    li a7, 64
    ecall
    li a0, 0
    li a7, 93
    ecall

.Lfail_init:
    li a0, 1
    la a1, fail_init_msg
    li a2, fail_init_len
    li a7, 64
    ecall
    li a0, 98
    li a7, 93
    ecall

.section .data
.balign 8
init_snapshot: .zero 264
snapshot_one: .zero 264
snapshot_two: .zero 264
snapshot_three: .zero 264
output: .zero 1585
