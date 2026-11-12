.section .text.trap, "ax"
.balign 4096
.globl loongarch64_trap_entry
.type loongarch64_trap_entry, @function
loongarch64_trap_entry:
    addi.d $sp, $sp, -{frame_size}
    st.d $zero, $sp, 0*8
    st.d $r1, $sp, 1*8
    st.d $r2, $sp, 2*8
    st.d $r4, $sp, 4*8
    st.d $r5, $sp, 5*8
    st.d $r6, $sp, 6*8
    st.d $r7, $sp, 7*8
    st.d $r8, $sp, 8*8
    st.d $r9, $sp, 9*8
    st.d $r10, $sp, 10*8
    st.d $r11, $sp, 11*8
    st.d $r12, $sp, 12*8
    st.d $r13, $sp, 13*8
    st.d $r14, $sp, 14*8
    st.d $r15, $sp, 15*8
    st.d $r16, $sp, 16*8
    st.d $r17, $sp, 17*8
    st.d $r18, $sp, 18*8
    st.d $r19, $sp, 19*8
    st.d $r20, $sp, 20*8
    st.d $r21, $sp, 21*8
    st.d $r22, $sp, 22*8
    st.d $r23, $sp, 23*8
    st.d $r24, $sp, 24*8
    st.d $r25, $sp, 25*8
    st.d $r26, $sp, 26*8
    st.d $r27, $sp, 27*8
    st.d $r28, $sp, 28*8
    st.d $r29, $sp, 29*8
    st.d $r30, $sp, 30*8
    st.d $r31, $sp, 31*8
    # r12/t0 is saved before being used to reconstruct the interrupted SP.
    addi.d $t0, $sp, {frame_size}
    st.d $t0, $sp, 3*8
    csrrd $t0, 0x6
    st.d $t0, $sp, {era}
    csrrd $t0, 0x5
    st.d $t0, $sp, {estat}
    csrrd $t0, 0x7
    st.d $t0, $sp, {badv}
    csrrd $t0, 0x1
    st.d $t0, $sp, {prmd}
    csrrd $t0, 0x0
    st.d $t0, $sp, {crmd}
    csrrd $t0, 0x4
    st.d $t0, $sp, {ecfg}
    move $a0, $sp
    b loongarch64_trap_handler

.section .text.trap_probes, "ax"
.balign 4
.globl loongarch64_probe_illegal
.type loongarch64_probe_illegal, @function
loongarch64_probe_illegal:
    li.d $t0, 0x13579
    li.d $t1, 0x2468a
    li.d $a0, 0x1122
    move $t2, $sp
.globl loongarch64_probe_illegal_pc
loongarch64_probe_illegal_pc:
    .word 0
1:  b 1b

.balign 4
.globl loongarch64_probe_breakpoint
.type loongarch64_probe_breakpoint, @function
loongarch64_probe_breakpoint:
    li.d $t0, 0x13579
    li.d $t1, 0x2468a
    li.d $a0, 0x1122
    move $t2, $sp
.globl loongarch64_probe_breakpoint_pc
loongarch64_probe_breakpoint_pc:
    break 0
2:  b 2b
