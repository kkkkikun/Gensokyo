# Fresh entry zero-check executed right after dirty fault, watchdog timeout, and fork probes.
.section .rodata
ok_msg: .ascii "FP POST-FORK FRESH ENTRY ZEROED OK\n"
ok_len = . - ok_msg
fail_msg: .ascii "FP FAIL: non-zero entry after fork/dirty run\n"
fail_len = . - fail_msg

.section .text
.globl _start
_start:
    la.local $t0, snapshot
    .irp idx, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    fst.d $f\idx, $t0, (\idx * 8)
    .endr
    movfcsr2gr $t1, $fcsr0
    bstrpick.d $t1, $t1, 31, 0
    st.d $t1, $t0, 256
    li.d $t1, 33
1:
    ld.d $t2, $t0, 0
    bnez $t2, .Lfail
    addi.d $t0, $t0, 8
    addi.d $t1, $t1, -1
    bnez $t1, 1b

    li.d $a0, 1
    la.local $a1, ok_msg
    li.d $a2, ok_len
    li.d $a7, 64
    syscall 0
    li.d $a0, 0
    li.d $a7, 93
    syscall 0

.Lfail:
    li.d $a0, 1
    la.local $a1, fail_msg
    li.d $a2, fail_len
    li.d $a7, 64
    syscall 0
    li.d $a0, 97
    li.d $a7, 93
    syscall 0

.section .data
.balign 8
snapshot: .zero 264
