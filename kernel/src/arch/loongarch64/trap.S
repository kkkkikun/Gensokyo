.section .text.trap, "ax"
.balign 4096
.globl loongarch64_trap_entry
.type loongarch64_trap_entry, @function
# Contract: CSR_SAVE0 (0x30) is zero while executing in PLV0 (kernel), and holds
# the top of LOONGARCH64_TRAP_STACK while executing in PLV3 (user mode). Swapping
# $sp with SAVE0 distinguishes kernel traps ($sp becomes 0 -> restore $sp) from
# user traps ($sp switches to the private kernel trap stack without trusting $sp).
loongarch64_trap_entry:
    csrwr $sp, 0x30
    beqz $sp, .Lsupervisor_stack
    b .Lbuild_frame
.Lsupervisor_stack:
    csrwr $sp, 0x30
.Lbuild_frame:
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
    # Save user scalar FP state only when EUEN.FPE was active; clear EUEN=0
    # unconditionally before entering PLV0 soft-float Rust handlers.
    csrrd $t0, 0x2
    andi $t0, $t0, {euen_fpe}
    beqz $t0, .Lskip_fp_save
    fst.d $f0, $sp, {fregisters}+0*8
    fst.d $f1, $sp, {fregisters}+1*8
    fst.d $f2, $sp, {fregisters}+2*8
    fst.d $f3, $sp, {fregisters}+3*8
    fst.d $f4, $sp, {fregisters}+4*8
    fst.d $f5, $sp, {fregisters}+5*8
    fst.d $f6, $sp, {fregisters}+6*8
    fst.d $f7, $sp, {fregisters}+7*8
    fst.d $f8, $sp, {fregisters}+8*8
    fst.d $f9, $sp, {fregisters}+9*8
    fst.d $f10, $sp, {fregisters}+10*8
    fst.d $f11, $sp, {fregisters}+11*8
    fst.d $f12, $sp, {fregisters}+12*8
    fst.d $f13, $sp, {fregisters}+13*8
    fst.d $f14, $sp, {fregisters}+14*8
    fst.d $f15, $sp, {fregisters}+15*8
    fst.d $f16, $sp, {fregisters}+16*8
    fst.d $f17, $sp, {fregisters}+17*8
    fst.d $f18, $sp, {fregisters}+18*8
    fst.d $f19, $sp, {fregisters}+19*8
    fst.d $f20, $sp, {fregisters}+20*8
    fst.d $f21, $sp, {fregisters}+21*8
    fst.d $f22, $sp, {fregisters}+22*8
    fst.d $f23, $sp, {fregisters}+23*8
    fst.d $f24, $sp, {fregisters}+24*8
    fst.d $f25, $sp, {fregisters}+25*8
    fst.d $f26, $sp, {fregisters}+26*8
    fst.d $f27, $sp, {fregisters}+27*8
    fst.d $f28, $sp, {fregisters}+28*8
    fst.d $f29, $sp, {fregisters}+29*8
    fst.d $f30, $sp, {fregisters}+30*8
    fst.d $f31, $sp, {fregisters}+31*8
    movfcsr2gr $t0, $fcsr0
    bstrpick.d $t0, $t0, 31, 0
    st.d $t0, $sp, {fcsr}
    # Independent FCC bits, packed 0..7. GPRs were saved before t0/t1 use.
    move $t1, $zero
    movcf2gr $t0, $fcc0
    slli.d $t0, $t0, 0
    or $t1, $t1, $t0
    movcf2gr $t0, $fcc1
    slli.d $t0, $t0, 1
    or $t1, $t1, $t0
    movcf2gr $t0, $fcc2
    slli.d $t0, $t0, 2
    or $t1, $t1, $t0
    movcf2gr $t0, $fcc3
    slli.d $t0, $t0, 3
    or $t1, $t1, $t0
    movcf2gr $t0, $fcc4
    slli.d $t0, $t0, 4
    or $t1, $t1, $t0
    movcf2gr $t0, $fcc5
    slli.d $t0, $t0, 5
    or $t1, $t1, $t0
    movcf2gr $t0, $fcc6
    slli.d $t0, $t0, 6
    or $t1, $t1, $t0
    movcf2gr $t0, $fcc7
    slli.d $t0, $t0, 7
    or $t1, $t1, $t0
    st.d $t1, $sp, {fcc}
    b .Lfp_save_done
.Lskip_fp_save:
    st.d $zero, $sp, {fregisters}+0*8
    st.d $zero, $sp, {fregisters}+1*8
    st.d $zero, $sp, {fregisters}+2*8
    st.d $zero, $sp, {fregisters}+3*8
    st.d $zero, $sp, {fregisters}+4*8
    st.d $zero, $sp, {fregisters}+5*8
    st.d $zero, $sp, {fregisters}+6*8
    st.d $zero, $sp, {fregisters}+7*8
    st.d $zero, $sp, {fregisters}+8*8
    st.d $zero, $sp, {fregisters}+9*8
    st.d $zero, $sp, {fregisters}+10*8
    st.d $zero, $sp, {fregisters}+11*8
    st.d $zero, $sp, {fregisters}+12*8
    st.d $zero, $sp, {fregisters}+13*8
    st.d $zero, $sp, {fregisters}+14*8
    st.d $zero, $sp, {fregisters}+15*8
    st.d $zero, $sp, {fregisters}+16*8
    st.d $zero, $sp, {fregisters}+17*8
    st.d $zero, $sp, {fregisters}+18*8
    st.d $zero, $sp, {fregisters}+19*8
    st.d $zero, $sp, {fregisters}+20*8
    st.d $zero, $sp, {fregisters}+21*8
    st.d $zero, $sp, {fregisters}+22*8
    st.d $zero, $sp, {fregisters}+23*8
    st.d $zero, $sp, {fregisters}+24*8
    st.d $zero, $sp, {fregisters}+25*8
    st.d $zero, $sp, {fregisters}+26*8
    st.d $zero, $sp, {fregisters}+27*8
    st.d $zero, $sp, {fregisters}+28*8
    st.d $zero, $sp, {fregisters}+29*8
    st.d $zero, $sp, {fregisters}+30*8
    st.d $zero, $sp, {fregisters}+31*8
    st.d $zero, $sp, {fcsr}
    st.d $zero, $sp, {fcc}
.Lfp_save_done:
    csrwr $zero, 0x2
    # PRMD.PPLV (bits [1:0]) tells whether we trapped from PLV0 or PLV3.
    ld.d $t0, $sp, {prmd}
    andi $t0, $t0, 3
    beqz $t0, .Lsupervisor_origin
    # PLV3 user origin: SAVE0 holds the interrupted user $sp; restore kernel's
    # reserved $r21 and $tp ($r2) before invoking Rust.
    csrrd $t0, 0x30
    st.d $t0, $sp, 3*8
    la.local $t1, LOONGARCH64_USER_ENTRY_CONTEXT
    ld.d $t1, $t1, 0
    ld.d $r21, $t1, {kernel_r21}
    ld.d $r2, $t1, {kernel_tp}
    b .Lorigin_done
.Lsupervisor_origin:
    # PLV0 supervisor origin: interrupted $sp is frame base + frame_size.
    addi.d $t0, $sp, {frame_size}
    st.d $t0, $sp, 3*8
.Lorigin_done:
    # Invariant: SAVE0 is 0 whenever executing inside PLV0 Rust handlers so nested
    # supervisor traps push below the live outer frame rather than clobbering it.
    csrwr $zero, 0x30
    move $a0, $sp
    bl loongarch64_trap_handler
    bnez $a0, .Lterminate
    # Resume PLV3 user mode: restore ERA, reinstall user PRMD, restore user
    # scalar FP state under EUEN.FPE=1, re-arm SAVE0, and restore GPRs ($sp last).
    ld.d $t0, $sp, {era}
    csrwr $t0, 0x6
    la.local $t0, LOONGARCH64_USER_PRMD
    ld.d $t0, $t0, 0
    csrwr $t0, 0x1
    li.d $t0, {euen_fpe}
    csrwr $t0, 0x2
    # FPE is enabled; restore FCC before user GPR reload, including direct RESUME.
    ld.d $t0, $sp, {fcc}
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
    ld.d $t0, $sp, {fcsr}
    movgr2fcsr $fcsr0, $t0
    fld.d $f0, $sp, {fregisters}+0*8
    fld.d $f1, $sp, {fregisters}+1*8
    fld.d $f2, $sp, {fregisters}+2*8
    fld.d $f3, $sp, {fregisters}+3*8
    fld.d $f4, $sp, {fregisters}+4*8
    fld.d $f5, $sp, {fregisters}+5*8
    fld.d $f6, $sp, {fregisters}+6*8
    fld.d $f7, $sp, {fregisters}+7*8
    fld.d $f8, $sp, {fregisters}+8*8
    fld.d $f9, $sp, {fregisters}+9*8
    fld.d $f10, $sp, {fregisters}+10*8
    fld.d $f11, $sp, {fregisters}+11*8
    fld.d $f12, $sp, {fregisters}+12*8
    fld.d $f13, $sp, {fregisters}+13*8
    fld.d $f14, $sp, {fregisters}+14*8
    fld.d $f15, $sp, {fregisters}+15*8
    fld.d $f16, $sp, {fregisters}+16*8
    fld.d $f17, $sp, {fregisters}+17*8
    fld.d $f18, $sp, {fregisters}+18*8
    fld.d $f19, $sp, {fregisters}+19*8
    fld.d $f20, $sp, {fregisters}+20*8
    fld.d $f21, $sp, {fregisters}+21*8
    fld.d $f22, $sp, {fregisters}+22*8
    fld.d $f23, $sp, {fregisters}+23*8
    fld.d $f24, $sp, {fregisters}+24*8
    fld.d $f25, $sp, {fregisters}+25*8
    fld.d $f26, $sp, {fregisters}+26*8
    fld.d $f27, $sp, {fregisters}+27*8
    fld.d $f28, $sp, {fregisters}+28*8
    fld.d $f29, $sp, {fregisters}+29*8
    fld.d $f30, $sp, {fregisters}+30*8
    fld.d $f31, $sp, {fregisters}+31*8
    la.local $t0, LOONGARCH64_TRAP_STACK
    li.d $t1, {trap_stack_size}
    add.d $t0, $t0, $t1
    csrwr $t0, 0x30
    ld.d $r1, $sp, 1*8
    ld.d $r2, $sp, 2*8
    ld.d $r4, $sp, 4*8
    ld.d $r5, $sp, 5*8
    ld.d $r6, $sp, 6*8
    ld.d $r7, $sp, 7*8
    ld.d $r8, $sp, 8*8
    ld.d $r9, $sp, 9*8
    ld.d $r10, $sp, 10*8
    ld.d $r11, $sp, 11*8
    ld.d $r12, $sp, 12*8
    ld.d $r13, $sp, 13*8
    ld.d $r14, $sp, 14*8
    ld.d $r15, $sp, 15*8
    ld.d $r16, $sp, 16*8
    ld.d $r17, $sp, 17*8
    ld.d $r18, $sp, 18*8
    ld.d $r19, $sp, 19*8
    ld.d $r20, $sp, 20*8
    ld.d $r21, $sp, 21*8
    ld.d $r22, $sp, 22*8
    ld.d $r23, $sp, 23*8
    ld.d $r24, $sp, 24*8
    ld.d $r25, $sp, 25*8
    ld.d $r26, $sp, 26*8
    ld.d $r27, $sp, 27*8
    ld.d $r28, $sp, 28*8
    ld.d $r29, $sp, 29*8
    ld.d $r30, $sp, 30*8
    ld.d $r31, $sp, 31*8
    ld.d $r3, $sp, 3*8
    ertn
.Lterminate:
    b loongarch64_unwind_to_kernel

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
