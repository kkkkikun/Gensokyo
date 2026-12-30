# SMP: kernel tp addresses the header immediately above the trap stack.
.section .text.user, "ax"
# Save kernel callee-saved + reserved ABI registers and CRMD onto the active
# kernel stack so loongarch64_unwind_to_kernel can resume after a user slice ends.
# Frame layout (128 bytes, 16-byte aligned):
#   0..88  : $ra ($r1), $fp ($r22), $s0..$s8 ($r23..$r31)
#   88     : CRMD (0x0)
#   96     : $r21
#   104    : $tp ($r2)
.macro save_kernel_context
    addi.d $sp, $sp, -128
    st.d $r1, $sp, 0
    st.d $r22, $sp, 8
    st.d $r23, $sp, 16
    st.d $r24, $sp, 24
    st.d $r25, $sp, 32
    st.d $r26, $sp, 40
    st.d $r27, $sp, 48
    st.d $r28, $sp, 56
    st.d $r29, $sp, 64
    st.d $r30, $sp, 72
    st.d $r31, $sp, 80
    csrrd $t0, 0x0
    st.d $t0, $sp, {context_crmd}
    st.d $r21, $sp, {context_r21}
    st.d $r2, $sp, {context_tp}
    .if {per_cpu}
    addi.d $t0, $tp, {cpu_entry}
    .else
    la.local $t0, LOONGARCH64_USER_ENTRY_CONTEXT
    .endif
    st.d $sp, $t0, 0
.endm

.macro zero_user_fp
    # Caller must have EUEN.FPE=1 set before executing FP/FCSR instructions;
    # PLV0 kernel code compiles soft-float (`loongarch64-unknown-none-softfloat`).
    # FCC is independent of FCSR; scrub every bit on fresh entry and unwind.
    movgr2cf $fcc0, $zero
    movgr2cf $fcc1, $zero
    movgr2cf $fcc2, $zero
    movgr2cf $fcc3, $zero
    movgr2cf $fcc4, $zero
    movgr2cf $fcc5, $zero
    movgr2cf $fcc6, $zero
    movgr2cf $fcc7, $zero
    movgr2fcsr $fcsr0, $zero
    movgr2fr.d $f0, $zero
    movgr2fr.d $f1, $zero
    movgr2fr.d $f2, $zero
    movgr2fr.d $f3, $zero
    movgr2fr.d $f4, $zero
    movgr2fr.d $f5, $zero
    movgr2fr.d $f6, $zero
    movgr2fr.d $f7, $zero
    movgr2fr.d $f8, $zero
    movgr2fr.d $f9, $zero
    movgr2fr.d $f10, $zero
    movgr2fr.d $f11, $zero
    movgr2fr.d $f12, $zero
    movgr2fr.d $f13, $zero
    movgr2fr.d $f14, $zero
    movgr2fr.d $f15, $zero
    movgr2fr.d $f16, $zero
    movgr2fr.d $f17, $zero
    movgr2fr.d $f18, $zero
    movgr2fr.d $f19, $zero
    movgr2fr.d $f20, $zero
    movgr2fr.d $f21, $zero
    movgr2fr.d $f22, $zero
    movgr2fr.d $f23, $zero
    movgr2fr.d $f24, $zero
    movgr2fr.d $f25, $zero
    movgr2fr.d $f26, $zero
    movgr2fr.d $f27, $zero
    movgr2fr.d $f28, $zero
    movgr2fr.d $f29, $zero
    movgr2fr.d $f30, $zero
    movgr2fr.d $f31, $zero
.endm

.balign 4
.globl loongarch64_enter_user
.type loongarch64_enter_user, @function
# $a0 ($r4) = user entry VA, $a1 ($r5) = user stack VA, $a2 ($r6) = entry argument.
loongarch64_enter_user:
    save_kernel_context
    # Set exception return address (ERA = 0x6) and fixed PLV3 PRMD (0x1).
    csrwr $a0, 0x6
    .if {per_cpu}
    addi.d $t0, $tp, {cpu_prmd}
    .else
    la.local $t0, LOONGARCH64_USER_PRMD
    .endif
    ld.d $t0, $t0, 0
    csrwr $t0, 0x1
    # Defer scalar FP activation (`EUEN=0`) until the task executes its first
    # FP instruction (`FPD` exception). Hardware FP state is already scrubbed.
    csrwr $zero, 0x2
    .if {per_cpu}
    addi.d $t0, $tp, {cpu_fp_enabled}
    .else
    la.local $t0, LOONGARCH64_USER_FP_ENABLED
    .endif
    st.d $zero, $t0, 0
    .if {per_cpu}
    addi.d $t0, $tp, {cpu_fp_source}
    .else
    la.local $t0, LOONGARCH64_USER_FP_SOURCE
    .endif
    st.d $zero, $t0, 0
    # Arm SAVE0 (0x30) with the top of the trusted kernel trap stack while in PLV3.
    .if {per_cpu}
    move $t0, $tp
    .else
    la.local $t0, LOONGARCH64_TRAP_STACK
    li.d $t1, {trap_stack_size}
    add.d $t0, $t0, $t1
    .endif
    csrwr $t0, 0x30
    # Hold user stack and first argument across full GPR scrub.
    move $t0, $a1
    move $t1, $a2
    move $r1, $zero
    move $r2, $zero
    move $r4, $zero
    move $r5, $zero
    move $r6, $zero
    move $r7, $zero
    move $r8, $zero
    move $r9, $zero
    move $r10, $zero
    move $r11, $zero
    move $r14, $zero
    move $r15, $zero
    move $r16, $zero
    move $r17, $zero
    move $r18, $zero
    move $r19, $zero
    move $r20, $zero
    move $r21, $zero
    move $r22, $zero
    move $r23, $zero
    move $r24, $zero
    move $r25, $zero
    move $r26, $zero
    move $r27, $zero
    move $r28, $zero
    move $r29, $zero
    move $r30, $zero
    move $r31, $zero
    move $r4, $t1
    move $r3, $t0
    move $t0, $zero
    move $t1, $zero
    ertn

.balign 4
.globl loongarch64_resume_user
.type loongarch64_resume_user, @function
# $a0 ($r4) = pointer to aligned, live UserContext in kernel memory.
loongarch64_resume_user:
    save_kernel_context
    move $r20, $a0
    ld.d $t0, $r20, {user_pc}
    csrwr $t0, 0x6
    .if {per_cpu}
    addi.d $t0, $tp, {cpu_prmd}
    .else
    la.local $t0, LOONGARCH64_USER_PRMD
    .endif
    ld.d $t0, $t0, 0
    csrwr $t0, 0x1
    # On-demand lazy scalar FP: EUEN is already 0 in PLV0. Record `context` in
    # LOONGARCH64_USER_FP_SOURCE and enter PLV3 with EUEN=0 so slices that run
    # no FP instructions pay zero FP loads, saves, scrubs, or EUEN CSR writes.
    .if {per_cpu}
    addi.d $t1, $tp, {cpu_fp_enabled}
    .else
    la.local $t1, LOONGARCH64_USER_FP_ENABLED
    .endif
    st.d $zero, $t1, 0
    .if {per_cpu}
    addi.d $t1, $tp, {cpu_fp_source}
    .else
    la.local $t1, LOONGARCH64_USER_FP_SOURCE
    .endif
    st.d $r20, $t1, 0
    .if {per_cpu}
    move $t0, $tp
    .else
    la.local $t0, LOONGARCH64_TRAP_STACK
    li.d $t1, {trap_stack_size}
    add.d $t0, $t0, $t1
    .endif
    csrwr $t0, 0x30
    # $r20 ($t8) remains the context base until the final load. No PLV0
    # instruction dereferences $sp ($r3) after restoring the user stack value.
    ld.d $r1, $r20, {user_registers}+1*8
    ld.d $r2, $r20, {user_registers}+2*8
    ld.d $r3, $r20, {user_registers}+3*8
    ld.d $r4, $r20, {user_registers}+4*8
    ld.d $r5, $r20, {user_registers}+5*8
    ld.d $r6, $r20, {user_registers}+6*8
    ld.d $r7, $r20, {user_registers}+7*8
    ld.d $r8, $r20, {user_registers}+8*8
    ld.d $r9, $r20, {user_registers}+9*8
    ld.d $r10, $r20, {user_registers}+10*8
    ld.d $r11, $r20, {user_registers}+11*8
    ld.d $r12, $r20, {user_registers}+12*8
    ld.d $r13, $r20, {user_registers}+13*8
    ld.d $r14, $r20, {user_registers}+14*8
    ld.d $r15, $r20, {user_registers}+15*8
    ld.d $r16, $r20, {user_registers}+16*8
    ld.d $r17, $r20, {user_registers}+17*8
    ld.d $r18, $r20, {user_registers}+18*8
    ld.d $r19, $r20, {user_registers}+19*8
    ld.d $r21, $r20, {user_registers}+21*8
    ld.d $r22, $r20, {user_registers}+22*8
    ld.d $r23, $r20, {user_registers}+23*8
    ld.d $r24, $r20, {user_registers}+24*8
    ld.d $r25, $r20, {user_registers}+25*8
    ld.d $r26, $r20, {user_registers}+26*8
    ld.d $r27, $r20, {user_registers}+27*8
    ld.d $r28, $r20, {user_registers}+28*8
    ld.d $r29, $r20, {user_registers}+29*8
    ld.d $r30, $r20, {user_registers}+30*8
    ld.d $r31, $r20, {user_registers}+31*8
    ld.d $r20, $r20, {user_registers}+20*8
    ertn

.balign 4
.globl loongarch64_unwind_to_kernel
.type loongarch64_unwind_to_kernel, @function
loongarch64_unwind_to_kernel:
    .if {per_cpu}
    addi.d $t0, $tp, {cpu_entry}
    .else
    la.local $t0, LOONGARCH64_USER_ENTRY_CONTEXT
    .endif
    ld.d $sp, $t0, 0
    # Restore kernel CRMD, reserved $r21/$tp, scrub FP only if activated, and clear SAVE0.
    csrwr $zero, 0x30
    # Clear borrowed UserContext pointer; scrub FP and reset EUEN only if this
    # slice loaded live FP state (otherwise EUEN is already 0).
    .if {per_cpu}
    addi.d $t0, $tp, {cpu_fp_source}
    .else
    la.local $t0, LOONGARCH64_USER_FP_SOURCE
    .endif
    st.d $zero, $t0, 0
    .if {per_cpu}
    addi.d $t0, $tp, {cpu_fp_enabled}
    .else
    la.local $t0, LOONGARCH64_USER_FP_ENABLED
    .endif
    ld.d $t1, $t0, 0
    beqz $t1, .Lunwind_fp_done
    st.d $zero, $t0, 0
    li.d $t0, {euen_fpe}
    csrwr $t0, 0x2
    zero_user_fp
    csrwr $zero, 0x2
.Lunwind_fp_done:
    ld.d $t0, $sp, {context_crmd}
    csrwr $t0, 0x0
    ld.d $r21, $sp, {context_r21}
    ld.d $r2, $sp, {context_tp}
    ld.d $r1, $sp, 0
    ld.d $r22, $sp, 8
    ld.d $r23, $sp, 16
    ld.d $r24, $sp, 24
    ld.d $r25, $sp, 32
    ld.d $r26, $sp, 40
    ld.d $r27, $sp, 48
    ld.d $r28, $sp, 56
    ld.d $r29, $sp, 64
    ld.d $r30, $sp, 72
    ld.d $r31, $sp, 80
    addi.d $sp, $sp, 128
    jirl $zero, $r1, 0

.balign 4
.globl loongarch64_init_user_fp
.type loongarch64_init_user_fp, @function
loongarch64_init_user_fp:
    li.d $t0, {euen_fpe}
    csrwr $t0, 0x2
    zero_user_fp
    # Leave EUEN.FPE=1 active for the returning PLV3 slice (PLV0 kernel is
    # compiled soft-float; unwind_to_kernel clears EUEN=0 on slice end).
    .if {per_cpu}
    addi.d $t0, $tp, {cpu_fp_enabled}
    .else
    la.local $t0, LOONGARCH64_USER_FP_ENABLED
    .endif
    li.d $t1, 1
    st.d $t1, $t0, 0
    jirl $zero, $r1, 0

.balign 4
.globl loongarch64_restore_user_fp
.type loongarch64_restore_user_fp, @function
# $a0 ($r4) = *const UserContext
loongarch64_restore_user_fp:
    li.d $t0, {euen_fpe}
    csrwr $t0, 0x2
    ld.d $t0, $a0, {user_fcc}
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
    ld.d $t0, $a0, {user_fcsr}
    movgr2fcsr $fcsr0, $t0
    fld.d $f0, $a0, {user_fregisters}+0*8
    fld.d $f1, $a0, {user_fregisters}+1*8
    fld.d $f2, $a0, {user_fregisters}+2*8
    fld.d $f3, $a0, {user_fregisters}+3*8
    fld.d $f4, $a0, {user_fregisters}+4*8
    fld.d $f5, $a0, {user_fregisters}+5*8
    fld.d $f6, $a0, {user_fregisters}+6*8
    fld.d $f7, $a0, {user_fregisters}+7*8
    fld.d $f8, $a0, {user_fregisters}+8*8
    fld.d $f9, $a0, {user_fregisters}+9*8
    fld.d $f10, $a0, {user_fregisters}+10*8
    fld.d $f11, $a0, {user_fregisters}+11*8
    fld.d $f12, $a0, {user_fregisters}+12*8
    fld.d $f13, $a0, {user_fregisters}+13*8
    fld.d $f14, $a0, {user_fregisters}+14*8
    fld.d $f15, $a0, {user_fregisters}+15*8
    fld.d $f16, $a0, {user_fregisters}+16*8
    fld.d $f17, $a0, {user_fregisters}+17*8
    fld.d $f18, $a0, {user_fregisters}+18*8
    fld.d $f19, $a0, {user_fregisters}+19*8
    fld.d $f20, $a0, {user_fregisters}+20*8
    fld.d $f21, $a0, {user_fregisters}+21*8
    fld.d $f22, $a0, {user_fregisters}+22*8
    fld.d $f23, $a0, {user_fregisters}+23*8
    fld.d $f24, $a0, {user_fregisters}+24*8
    fld.d $f25, $a0, {user_fregisters}+25*8
    fld.d $f26, $a0, {user_fregisters}+26*8
    fld.d $f27, $a0, {user_fregisters}+27*8
    fld.d $f28, $a0, {user_fregisters}+28*8
    fld.d $f29, $a0, {user_fregisters}+29*8
    fld.d $f30, $a0, {user_fregisters}+30*8
    fld.d $f31, $a0, {user_fregisters}+31*8
    # Leave EUEN.FPE=1 active for the returning PLV3 slice; unwind clears EUEN=0.
    .if {per_cpu}
    addi.d $t0, $tp, {cpu_fp_enabled}
    .else
    la.local $t0, LOONGARCH64_USER_FP_ENABLED
    .endif
    li.d $t1, 1
    st.d $t1, $t0, 0
    jirl $zero, $r1, 0

.balign 4
.globl loongarch64_save_user_fp
.type loongarch64_save_user_fp, @function
# $a0 ($r4) = *mut [u64; 32], $a1 ($r5) = *mut usize (fcsr), $a2 ($r6) = *mut usize (fcc)
loongarch64_save_user_fp:
    li.d $t0, {euen_fpe}
    csrwr $t0, 0x2
    fst.d $f0, $a0, 0*8
    fst.d $f1, $a0, 1*8
    fst.d $f2, $a0, 2*8
    fst.d $f3, $a0, 3*8
    fst.d $f4, $a0, 4*8
    fst.d $f5, $a0, 5*8
    fst.d $f6, $a0, 6*8
    fst.d $f7, $a0, 7*8
    fst.d $f8, $a0, 8*8
    fst.d $f9, $a0, 9*8
    fst.d $f10, $a0, 10*8
    fst.d $f11, $a0, 11*8
    fst.d $f12, $a0, 12*8
    fst.d $f13, $a0, 13*8
    fst.d $f14, $a0, 14*8
    fst.d $f15, $a0, 15*8
    fst.d $f16, $a0, 16*8
    fst.d $f17, $a0, 17*8
    fst.d $f18, $a0, 18*8
    fst.d $f19, $a0, 19*8
    fst.d $f20, $a0, 20*8
    fst.d $f21, $a0, 21*8
    fst.d $f22, $a0, 22*8
    fst.d $f23, $a0, 23*8
    fst.d $f24, $a0, 24*8
    fst.d $f25, $a0, 25*8
    fst.d $f26, $a0, 26*8
    fst.d $f27, $a0, 27*8
    fst.d $f28, $a0, 28*8
    fst.d $f29, $a0, 29*8
    fst.d $f30, $a0, 30*8
    fst.d $f31, $a0, 31*8
    movfcsr2gr $t0, $fcsr0
    bstrpick.d $t0, $t0, 31, 0
    st.d $t0, $a1, 0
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
    st.d $t1, $a2, 0
    csrwr $zero, 0x2
    jirl $zero, $r1, 0
