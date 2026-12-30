# QEMU virt slave ROM jumps via mailbox 0 with no usable register ABI.
# Direct PLV0, IE and FP off. CPUID CSR 0x20 gives the hardware ID.
# IOCSR 0x1028 (mailbox 1 low word) carries our logical stack index.
.section .text.secondary,"ax"
.balign 4
.globl secondary_entry
secondary_entry:
    li.w $t0, 8
    csrwr $t0, 0
    csrwr $zero, 2
    csrrd $a0, 0x20
    andi $a0, $a0, 0x1ff
    li.w $t0, 0x1028
    iocsrrd.w $a1, $t0
    beqz $a1, 1f
    li.w $t0, {limit}
    bgeu $a1, $t0, 1f
    # Each logical i owns [(i-1)*stride,i*stride); 16-byte ABI.
    la.local $sp, SECONDARY_STACKS
    slli.d $t0, $a1, {shift}
    add.d $sp, $sp, $t0
    dbar 0
    # The checked logical index selects a disjoint trap stack and header.
    la.local $tp, CPU_TRAPS
    li.d $t0, {stack}
    add.d $tp, $tp, $t0
    li.d $t0, {stride}
    mul.d $t0, $t0, $a1
    add.d $tp, $tp, $t0
    st.d $a1, $tp, 0
    b secondary_main
1:
    idle 0
    b 1b
