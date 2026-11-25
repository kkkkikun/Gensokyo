# Exact 32-FPR + FCSR0 fork inheritance, pipe wakeup, yield, and child fault isolation helper for LP64D.

.macro fp_set base, fcsr_val
    li.d $t0, \base
    .irp idx, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    addi.d $t1, $t0, \idx
    movgr2fr.d $f\idx, $t1
    .endr
    li.d $t0, \fcsr_val
    movgr2fcsr $fcsr0, $t0
.endm

.macro fp_verify base, fcsr_val, fail
    la.local $t0, verify_buf
    .irp idx, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    fst.d $f\idx, $t0, (\idx * 8)
    .endr
    movfcsr2gr $t1, $fcsr0
    bstrpick.d $t1, $t1, 31, 0
    li.d $t2, \fcsr_val
    bne $t1, $t2, \fail
    li.d $t3, \base
    .irp idx, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    ld.d $t1, $t0, (\idx * 8)
    addi.d $t2, $t3, \idx
    bne $t1, $t2, \fail
    .endr
.endm

.section .text
.globl fp_fork_exact_test
.type fp_fork_exact_test, @function
fp_fork_exact_test:
    addi.d $sp, $sp, -48
    st.d $ra, $sp, 0
    st.d $s0, $sp, 8
    st.d $s1, $sp, 16
    st.d $s2, $sp, 24
    st.d $s3, $sp, 32

    # Open pipe2(pipe_fds, 0)
    la.local $a0, pipe_fds
    li.d $a1, 0
    li.d $a7, 59
    syscall 0
    bnez $a0, .Lfail_setup
    la.local $t0, pipe_fds
    ld.w $s0, $t0, 0
    ld.w $s1, $t0, 4

    # Seed parent f0..f31 + fcsr0 across a fork boundary (valid LoongArch FCSR0 Flags=0x15, RM=3).
    fp_set 0x4010000011000000, 0x00150300

    # clone(SIGCHLD=17, 0, 0, 0, 0)
    li.d $a0, 17
    li.d $a1, 0
    li.d $a2, 0
    li.d $a3, 0
    li.d $a4, 0
    li.d $a7, 220
    syscall 0
    blt $a0, $zero, .Lfail_clone
    beqz $a0, .Lchild_one

    move $s2, $a0
    move $a0, $s1
    li.d $a7, 57
    syscall 0
    bnez $a0, .Lfail_setup

    # Parent keeps exact FP while blocking/waking on pipe read, yield, and wait4.
    move $a0, $s0
    la.local $a1, pipe_byte
    li.d $a2, 1
    li.d $a7, 63
    syscall 0
    li.d $t0, 1
    bne $a0, $t0, .Lfail_parent
    la.local $t0, pipe_byte
    ld.bu $t1, $t0, 0
    li.d $t2, 0x4b
    bne $t1, $t2, .Lfail_parent

    fp_verify 0x4010000011000000, 0x00150300, .Lfail_parent_fp

    move $a0, $s2
    la.local $a1, wait_status
    li.d $a2, 0
    li.d $a3, 0
    li.d $a7, 260
    syscall 0
    bne $a0, $s2, .Lfail_wait
    la.local $t0, wait_status
    ld.w $t1, $t0, 0
    li.d $t2, (7 << 8)
    bne $t1, $t2, .Lfail_wait
    move $a0, $s0
    li.d $a7, 57
    syscall 0

    # Fork child 2 which dirties all 32 FPRs + FCSR0 and dies on PIS store fault.
    li.d $a0, 17
    li.d $a1, 0
    li.d $a2, 0
    li.d $a3, 0
    li.d $a4, 0
    li.d $a7, 220
    syscall 0
    blt $a0, $zero, .Lfail_clone
    beqz $a0, .Lchild_two

    move $s2, $a0
    move $a0, $s2
    la.local $a1, wait_status
    li.d $a2, 0
    li.d $a3, 0
    li.d $a7, 260
    syscall 0
    bne $a0, $s2, .Lfail_wait
    la.local $t0, wait_status
    ld.w $t1, $t0, 0
    li.d $t2, 11
    bne $t1, $t2, .Lfail_wait

    fp_verify 0x4010000011000000, 0x00150300, .Lfail_parent_fault_fp

    li.d $a0, 0
    b .Ldone

.Lchild_one:
    fp_verify 0x4010000011000000, 0x00150300, .Lfail_child_inherit
    fp_set 0x4020000022000000, 0x000a0200
    li.d $a7, 124
    syscall 0
    fp_verify 0x4020000022000000, 0x000a0200, .Lfail_child_yield
    move $a0, $s0
    li.d $a7, 57
    syscall 0
    la.local $t0, pipe_byte
    li.d $t1, 0x4b
    st.b $t1, $t0, 0
    move $a0, $s1
    la.local $a1, pipe_byte
    li.d $a2, 1
    li.d $a7, 64
    syscall 0
    li.d $a7, 124
    syscall 0
    fp_verify 0x4020000022000000, 0x000a0200, .Lfail_child_yield
    move $a0, $s1
    li.d $a7, 57
    syscall 0
    li.d $a0, 7
    li.d $a7, 93
    syscall 0

.Lchild_two:
    fp_set 0x7ff00000baad0000, 0x001f031f
    li.d $t0, 0x20000000
    st.d $zero, $t0, 0
    li.d $a0, 99
    li.d $a7, 93
    syscall 0

.Lfail_setup:
    li.d $a0, 1
    b .Ldone
.Lfail_clone:
    li.d $a0, 2
    b .Ldone
.Lfail_parent:
    li.d $a0, 3
    b .Ldone
.Lfail_parent_fp:
    li.d $a0, 4
    b .Ldone
.Lfail_wait:
    li.d $a0, 5
    b .Ldone
.Lfail_parent_fault_fp:
    li.d $a0, 6
    b .Ldone
.Lfail_child_inherit:
    li.d $a0, 21
    li.d $a7, 93
    syscall 0
.Lfail_child_yield:
    li.d $a0, 22
    li.d $a7, 93
    syscall 0

.Ldone:
    ld.d $ra, $sp, 0
    ld.d $s0, $sp, 8
    ld.d $s1, $sp, 16
    ld.d $s2, $sp, 24
    ld.d $s3, $sp, 32
    addi.d $sp, $sp, 48
    jirl $zero, $ra, 0

.section .data
.balign 8
pipe_fds: .zero 8
wait_status: .zero 4
pipe_byte: .zero 4
verify_buf: .zero 264
