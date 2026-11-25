# Minimal original diagnostic, no libc. Used by the local Rust assembler shim.
.macro seed value
    li.d $t0, \value
    srli.d $t1, $t0, 0
    movgr2cf $fcc0, $t1
    srli.d $t1, $t0, 1
    movgr2cf $fcc1, $t1
    srli.d $t1, $t0, 2
    movgr2cf $fcc2, $t1
    srli.d $t1, $t0, 3
    movgr2cf $fcc3, $t1
    srli.d $t1, $t0, 4
    movgr2cf $fcc4, $t1
    srli.d $t1, $t0, 5
    movgr2cf $fcc5, $t1
    srli.d $t1, $t0, 6
    movgr2cf $fcc6, $t1
    srli.d $t1, $t0, 7
    movgr2cf $fcc7, $t1
.endm
.macro verify value
    movcf2gr $t0, $fcc0
    li.d $t1, ((\value >> 0) & 1)
    bne $t0, $t1, fail
    movcf2gr $t0, $fcc1
    li.d $t1, ((\value >> 1) & 1)
    bne $t0, $t1, fail
    movcf2gr $t0, $fcc2
    li.d $t1, ((\value >> 2) & 1)
    bne $t0, $t1, fail
    movcf2gr $t0, $fcc3
    li.d $t1, ((\value >> 3) & 1)
    bne $t0, $t1, fail
    movcf2gr $t0, $fcc4
    li.d $t1, ((\value >> 4) & 1)
    bne $t0, $t1, fail
    movcf2gr $t0, $fcc5
    li.d $t1, ((\value >> 5) & 1)
    bne $t0, $t1, fail
    movcf2gr $t0, $fcc6
    li.d $t1, ((\value >> 6) & 1)
    bne $t0, $t1, fail
    movcf2gr $t0, $fcc7
    li.d $t1, ((\value >> 7) & 1)
    bne $t0, $t1, fail
.endm
.section .text
.globl _start
_start:
.if MODE == 0
    verify 0
    seed 1
    li.d $a7, 172
    syscall 0
    verify 1
    li.d $a7, 124
    syscall 0
    verify 1
    seed 2
    li.d $a7, 172
    syscall 0
    verify 2
    li.d $a7, 124
    syscall 0
    verify 2
    seed 4
    li.d $a7, 172
    syscall 0
    verify 4
    li.d $a7, 124
    syscall 0
    verify 4
    seed 8
    li.d $a7, 172
    syscall 0
    verify 8
    li.d $a7, 124
    syscall 0
    verify 8
    seed 16
    li.d $a7, 172
    syscall 0
    verify 16
    li.d $a7, 124
    syscall 0
    verify 16
    seed 32
    li.d $a7, 172
    syscall 0
    verify 32
    li.d $a7, 124
    syscall 0
    verify 32
    seed 64
    li.d $a7, 172
    syscall 0
    verify 64
    li.d $a7, 124
    syscall 0
    verify 64
    seed 128
    li.d $a7, 172
    syscall 0
    verify 128
    li.d $a7, 124
    syscall 0
    verify 128
    seed 170
    li.d $a0, 1
    move $a1, $zero
    move $a2, $zero
    li.d $a7, 64
    syscall 0
    verify 170
    move $s1, $sp
    move $sp, $zero
    li.d $a7, 172
    syscall 0
    verify 170
    move $sp, $s1
    li.d $a0, 17
    move $a1, $zero
    move $a2, $zero
    move $a3, $zero
    move $a4, $zero
    li.d $a7, 220
    syscall 0
    blt $a0, $zero, fail
    beqz $a0, child
    move $s0, $a0
    addi.d $sp, $sp, -16
    move $a1, $sp
    move $a2, $zero
    move $a3, $zero
    li.d $a7, 260
    syscall 0
    bne $a0, $s0, fail
    ld.w $t0, $sp, 0
    bnez $t0, fail
    addi.d $sp, $sp, 16
    verify 170
    b success
child:
    verify 170
    seed 85
    li.d $a7, 124
    syscall 0
    verify 85
    b success
.elseif MODE == 1
    seed 255
    li.d $t0, 0x20000000
    st.d $zero, $t0, 0
.elseif MODE == 2
    verify 0
    b success
.elseif MODE == 3
    seed 255
spin: b spin
.endif
fail:
    li.d $a0, 99
    li.d $a7, 93
    syscall 0
success:
    move $a0, $zero
    li.d $a7, 93
    syscall 0
1:  b 1b
