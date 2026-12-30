# Physical PLV0 only. IE masked on entry. Trusted kernel tp points just
# above the private stack. Preserve sp, t0, t1 in a 32-byte frame. No
# nested traps, FP, Rust calls or user TLS on this vector.
.section .text.boot_irq,"ax"
.balign 4096
.globl cpu_irq_vector
cpu_irq_vector:
    st.d $sp, $tp, -8
    addi.d $sp, $tp, -32
    st.d $t0, $sp, 0
    st.d $t1, $sp, 8
    st.d $sp, $tp, {frame}
    csrrd $t0, 5
    bstrpick.d $t1, $t0, 21, 16
    bnez $t1, 3f
    # ESTAT.IS[11] timer or IS[12] IPI. Clear the local source first.
    andi $t1, $t0, 0x800
    bnez $t1, 1f
    bstrpick.d $t1, $t0, 12, 12
    beqz $t1, 3f
    li.w $t0, 1
    li.w $t1, 0x100c
    iocsrwr.w $t0, $t1
    dbar 0
    ld.d $t0, $tp, {ipis}
    addi.d $t0, $t0, 1
    st.d $t0, $tp, {ipis}
    b 2f
1:
    li.w $t0, 1
    csrwr $t0, 0x44
    ld.d $t0, $tp, {ticks}
    addi.d $t0, $t0, 1
    st.d $t0, $tp, {ticks}
2:
    ld.d $t0, $sp, 0
    ld.d $t1, $sp, 8
    ld.d $sp, $sp, 24
    ertn
3:
    csrwr $zero, 4
    idle 0
    b 3b
