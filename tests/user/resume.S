# Original directed user probe, not an upstream basic test. No stack access:
# SP=0 across two yields tests the trusted trap stack and exact GPR restore.
.option norelax
.section .rodata
digits: .ascii "0123456789abcdef"
header: .ascii "RESUME-INTEGER-SNAPSHOTS\n"
header_end:
.if (header_end-header) != 25
.error "resume probe header length changed"
.endif
payload_start: .ascii "RESUME-PAYLOAD-START\n"
payload_end: .ascii "RESUME-PAYLOAD-END\n"
.section .text
.globl _start

.macro setup value, target
    li ra, \value+1
    li sp, 0
    li gp, \value+3
    li tp, \value+4
    li t0, \value+5
    li t1, \value+6
    li t2, \value+7
    li s0, \value+8
    li s1, \value+9
    li a0, \value+10
    li a1, \value+11
    li a2, \value+12
    li a3, \value+13
    li a4, \value+14
    li a5, \value+15
    li a6, \value+16
    li a7, 124
    li s2, \value+18
    li s3, \value+19
    li s4, \value+20
    li s5, \value+21
    li s6, \value+22
    li s7, \value+23
    li s8, \value+24
    li s9, \value+25
    li s10, \value+26
    li s11, \value+27
    li t3, \value+28
    li t4, \value+29
    li t5, \value+30
    la t6, \target
    ecall
.endm

.macro snapshot
    # Do not reload t6 before saving: a corrupted restored base must fail.
    sd ra, 1*8(t6)
    # The first post-ecall store has a nonzero expected value: skipping the
    # first instruction cannot accidentally pass because a slot began zero.
    sd zero, 0*8(t6)
    sd sp, 2*8(t6)
    sd gp, 3*8(t6)
    sd tp, 4*8(t6)
    sd t0, 5*8(t6)
    sd t1, 6*8(t6)
    sd t2, 7*8(t6)
    sd s0, 8*8(t6)
    sd s1, 9*8(t6)
    sd a0, 10*8(t6)
    sd a1, 11*8(t6)
    sd a2, 12*8(t6)
    sd a3, 13*8(t6)
    sd a4, 14*8(t6)
    sd a5, 15*8(t6)
    sd a6, 16*8(t6)
    sd a7, 17*8(t6)
    sd s2, 18*8(t6)
    sd s3, 19*8(t6)
    sd s4, 20*8(t6)
    sd s5, 21*8(t6)
    sd s6, 22*8(t6)
    sd s7, 23*8(t6)
    sd s8, 24*8(t6)
    sd s9, 25*8(t6)
    sd s10, 26*8(t6)
    sd s11, 27*8(t6)
    sd t3, 28*8(t6)
    sd t4, 29*8(t6)
    sd t5, 30*8(t6)
    sd t6, 31*8(t6)
.endm

_start:
    li a0, 1
    la a1, payload_start
    li a2, 21
    li a7, 64
    ecall
    setup 0x100, snapshot_one
    snapshot
    setup 0x200, snapshot_two
    snapshot

    # Encode the captured integers as text without using SP or libc.
    la t0, snapshot_one
    la t1, output
    li t2, 64
1:
    ld t3, 0(t0)
    li t4, 60
2:
    srl t5, t3, t4
    andi t5, t5, 15
    la a3, digits
    add a3, a3, t5
    lbu a4, 0(a3)
    sb a4, 0(t1)
    addi t1, t1, 1
    addi t4, t4, -4
    bgez t4, 2b
    addi t0, t0, 8
    addi t2, t2, -1
    bnez t2, 1b
    li t0, 10
    sb t0, 0(t1)
    li a0, 1
    la a1, header
    li a2, 25
    li a7, 64
    ecall
    li a0, 1
    la a1, output
    li a2, 1025
    li a7, 64
    ecall
    li a0, 1
    la a1, payload_end
    li a2, 19
    li a7, 64
    ecall
    li a0, 0
    li a7, 93
    ecall
3:  j 3b

.section .data
.balign 8
.globl snapshot_one
snapshot_one: .zero 256
.globl snapshot_two
snapshot_two: .zero 256
output: .zero 1025
