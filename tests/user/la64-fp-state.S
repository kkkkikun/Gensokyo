# Original LoongArch64 floating-point state preservation probe.
# Checks zeroed initial entry (after prior dirty fault + timeout), then tests
# all 32 FPRs ($f0..$f31) and $fcsr0 across RESUME write, sched_yield, and
# zero-$sp trap paths.

.macro snapshot_fp label
    la.local $t0, \label
    .irp idx, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    fst.d $f\idx, $t0, (\idx * 8)
    .endr
    movfcsr2gr $t1, $fcsr0
    bstrpick.d $t1, $t1, 31, 0
    st.d $t1, $t0, 256
.endm

.macro load_fp base, fcsr_val
    li.d $t0, \base
    .irp idx, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    addi.d $t1, $t0, \idx
    movgr2fr.d $f\idx, $t1
    .endr
    li.d $t0, \fcsr_val
    movgr2fcsr $fcsr0, $t0
.endm

.section .rodata
header: .ascii "FP-STATE-SNAPSHOTS\n"
payload_start: .ascii "FP-PAYLOAD-START\n"
payload_end: .ascii "FP-PAYLOAD-END\n"
fail_init_msg: .ascii "FP FAIL: non-zero initial state\n"
fail_init_len = . - fail_init_msg
digits: .ascii "0123456789abcdef"

.section .text
.globl _start
_start:
    # Verify EUEN.FPE=1 and zeroed f0..f31/$fcsr0 at fresh entry before touching any FP/SP state.
    snapshot_fp init_snapshot
    la.local $t0, init_snapshot
    li.d $t1, 33
1:
    ld.d $t2, $t0, 0
    bnez $t2, .Lfail_init
    addi.d $t0, $t0, 8
    addi.d $t1, $t1, -1
    bnez $t1, 1b

    li.d $a0, 1
    la.local $a1, payload_start
    li.d $a2, 17
    li.d $a7, 64
    syscall 0

    # Round 1: trap-and-RESUME via 0-byte SYS_write ($fcsr0: Flags=0x15, RM=RP(2), Enables=0).
    load_fp 0xffffffffdead0000, 0x00150200
    li.d $a0, 1
    li.d $a1, 0
    li.d $a2, 0
    li.d $a7, 64
    syscall 0
    snapshot_fp snapshot_one

    # Round 2: TERMINATE + resume_user path via SYS_sched_yield ($fcsr0: Flags=0x0a, RM=RZ(1)).
    load_fp 0x7ff0000000000001, 0x000a0100
    li.d $a7, 124
    syscall 0
    snapshot_fp snapshot_two

    # Round 3: FP save/restore under $sp = 0 (trap.S must switch to kernel trap stack safely).
    load_fp 0x80000000beef0000, 0x001f0305
    move $s0, $sp
    move $sp, $zero
    li.d $a0, 1
    li.d $a1, 0
    li.d $a2, 0
    li.d $a7, 64
    syscall 0
    move $sp, $s0
    snapshot_fp snapshot_three
    movgr2fcsr $fcsr0, $zero

    # Emit 99 64-bit hex slots (3 rounds * (32 FPR + FCSR0)).
    la.local $t0, snapshot_one
    la.local $t1, output
    li.d $t2, 99
2:
    ld.d $t3, $t0, 0
    li.d $t4, 60
3:
    srl.d $t5, $t3, $t4
    andi $t5, $t5, 15
    la.local $a3, digits
    add.d $a3, $a3, $t5
    ld.bu $a4, $a3, 0
    st.b $a4, $t1, 0
    addi.d $t1, $t1, 1
    addi.d $t4, $t4, -4
    bge $t4, $zero, 3b
    addi.d $t0, $t0, 8
    addi.d $t2, $t2, -1
    bnez $t2, 2b
    li.d $t0, 10
    st.b $t0, $t1, 0

    li.d $a0, 1
    la.local $a1, header
    li.d $a2, 19
    li.d $a7, 64
    syscall 0
    li.d $a0, 1
    la.local $a1, output
    li.d $a2, 1585
    li.d $a7, 64
    syscall 0
    li.d $a0, 1
    la.local $a1, payload_end
    li.d $a2, 15
    li.d $a7, 64
    syscall 0
    li.d $a0, 0
    li.d $a7, 93
    syscall 0

.Lfail_init:
    li.d $a0, 1
    la.local $a1, fail_init_msg
    li.d $a2, fail_init_len
    li.d $a7, 64
    syscall 0
    li.d $a0, 98
    li.d $a7, 93
    syscall 0

.section .data
.balign 8
init_snapshot: .zero 264
snapshot_one: .zero 264
snapshot_two: .zero 264
snapshot_three: .zero 264
output: .zero 1585
