# Original LoongArch64 directed FP dirtying probe (fault or core-timer watchdog timeout).
.section .text
.globl _start
_start:
    li.d $t0, 0xdeadbeef00000000
    .irp idx, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    addi.d $t1, $t0, \idx
    movgr2fr.d $f\idx, $t1
    .endr
    # Enable non-zero valid FCSR0 fields (Flags=0x1f, RM=3, Enables=0 while arith runs).
    li.d $t0, 0x001f0300
    movgr2fcsr $fcsr0, $t0
#ifdef MODE_TIMEOUT
    li.d $t0, 0x3ff0000000000000
    movgr2fr.d $f0, $t0
    movgr2fr.d $f1, $t0
1:
    fadd.d $f0, $f0, $f1
    b 1b
#else
    li.d $t0, 0x001f031f
    movgr2fcsr $fcsr0, $t0
    # Fault with dirty FP state: store to unmapped VA 0x20000000 -> PIS (cause=2).
    li.d $t0, 0x20000000
    st.d $zero, $t0, 0
    li.d $a0, 99
    li.d $a7, 93
    syscall 0
#endif
