# Pure-assembly fork + FP isolation test helper, ensuring compiler register
# allocation cannot overwrite f0..f31 or fcsr around clone/pipe/yield.
.option norelax
.section .text
.globl fp_fork_exact_test
.type fp_fork_exact_test, @function

.macro fp_set base, fcsr_val
    li t0, \base
    .irp idx, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    addi t1, t0, \idx
    fmv.d.x f\idx, t1
    .endr
    li t0, \fcsr_val
    fscsr t0
.endm

.macro fp_verify base, fcsr_val, fail_label
    la t6, verify_buf
    .irp idx, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    fsd f\idx, \idx*8(t6)
    .endr
    frcsr t0
    sd t0, 32*8(t6)
    li t0, \base
    li t1, 0
    li t2, 32
1:
    ld t3, 0(t6)
    add t4, t0, t1
    bne t3, t4, \fail_label
    addi t6, t6, 8
    addi t1, t1, 1
    blt t1, t2, 1b
    ld t3, 0(t6)
    li t4, \fcsr_val
    bne t3, t4, \fail_label
.endm

# Returns 0 on pass, nonzero error code on failure.
fp_fork_exact_test:
    addi sp, sp, -48
    sd ra, 0(sp)
    sd s0, 8(sp)
    sd s1, 16(sp)
    sd s2, 24(sp)
    sd s3, 32(sp)

    # Create pipe p[2] on stack/data.
    la a0, pipe_fds
    li a1, 0
    li a7, 59
    ecall
    bnez a0, .Lfail_setup
    la t0, pipe_fds
    lw s0, 0(t0)   # read fd
    lw s1, 4(t0)   # write fd

    # Load parent FP state before clone(SIGCHLD=17).
    fp_set 0x4010000011000000, 0x73
    li a0, 17
    li a1, 0
    li a2, 0
    li a3, 0
    li a4, 0
    li a7, 220
    ecall
    bltz a0, .Lfail_clone
    beqz a0, .Lchild_one

    # Parent: close write end, wait for child 1 to dirty FPU and send 'K'.
    mv s2, a0
    mv a0, s1
    li a7, 57
    ecall
    bnez a0, .Lfail_parent

    mv a0, s0
    la a1, pipe_byte
    li a2, 1
    li a7, 63
    ecall
    li t0, 1
    bne a0, t0, .Lfail_parent
    la t0, pipe_byte
    lbu t1, 0(t0)
    li t2, 0x4b
    bne t1, t2, .Lfail_parent

    # Verify parent FP registers and fcsr are untouched after child 1 ran!
    fp_verify 0x4010000011000000, 0x73, .Lfail_parent_fp

    # Wait for child 1 (status == 7 << 8).
    mv a0, s2
    la a1, wait_status
    li a2, 0
    li a3, 0
    li a7, 260
    ecall
    bne a0, s2, .Lfail_wait
    la t0, wait_status
    lw t1, 0(t0)
    li t2, (7 << 8)
    bne t1, t2, .Lfail_wait
    mv a0, s0
    li a7, 57
    ecall

    # Fork child 2 which dirties FPU and dies with store page fault.
    li a0, 17
    li a1, 0
    li a2, 0
    li a3, 0
    li a4, 0
    li a7, 220
    ecall
    bltz a0, .Lfail_clone
    beqz a0, .Lchild_two

    mv s2, a0
    mv a0, s2
    la a1, wait_status
    li a2, 0
    li a3, 0
    li a7, 260
    ecall
    bne a0, s2, .Lfail_wait
    la t0, wait_status
    lw t1, 0(t0)
    li t2, 11
    bne t1, t2, .Lfail_wait

    # Parent FP state must still be intact after child 2 faulted with dirty FPU!
    fp_verify 0x4010000011000000, 0x73, .Lfail_parent_fault_fp

    li a0, 0
    j .Ldone

.Lchild_one:
    # Child 1 must inherit parent's exact f0..f31 and fcsr at fork time.
    fp_verify 0x4010000011000000, 0x73, .Lfail_child_inherit
    # Mutate all f0..f31 and fcsr to distinct child values, yield, re-verify.
    fp_set 0x4020000022000000, 0x2d
    li a7, 124
    ecall
    fp_verify 0x4020000022000000, 0x2d, .Lfail_child_yield
    # Close read end, send 'K' to wake parent, yield again so parent runs too.
    mv a0, s0
    li a7, 57
    ecall
    la t0, pipe_byte
    li t1, 0x4b
    sb t1, 0(t0)
    mv a0, s1
    la a1, pipe_byte
    li a2, 1
    li a7, 64
    ecall
    li a7, 124
    ecall
    fp_verify 0x4020000022000000, 0x2d, .Lfail_child_yield
    mv a0, s1
    li a7, 57
    ecall
    li a0, 7
    li a7, 93
    ecall

.Lchild_two:
    fp_set 0x7ff00000baad0000, 0x7f
    li t0, 0x20000000
    sd zero, 0(t0)
    li a0, 99
    li a7, 93
    ecall

.Lfail_setup:
    li a0, 1
    j .Ldone
.Lfail_clone:
    li a0, 2
    j .Ldone
.Lfail_parent:
    li a0, 3
    j .Ldone
.Lfail_parent_fp:
    li a0, 4
    j .Ldone
.Lfail_wait:
    li a0, 5
    j .Ldone
.Lfail_parent_fault_fp:
    li a0, 6
    j .Ldone
.Lfail_child_inherit:
    li a0, 21
    li a7, 93
    ecall
.Lfail_child_yield:
    li a0, 22
    li a7, 93
    ecall

.Ldone:
    ld ra, 0(sp)
    ld s0, 8(sp)
    ld s1, 16(sp)
    ld s2, 24(sp)
    ld s3, 32(sp)
    addi sp, sp, 48
    ret

.section .data
.balign 8
pipe_fds: .zero 8
wait_status: .zero 4
pipe_byte: .zero 4
verify_buf: .zero 264
