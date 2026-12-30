# SMP: kernel tp addresses the header immediately above the trap stack.
.section .text.user, "ax"
.macro save_kernel_context
    # Save the kernel context so a user exit can return to this caller. The
    # kernel status, gp and tp are saved as well: the continuation point must
    # continue with the kernel's own values, not with the user values.
    addi sp, sp, -128
    sd ra, 0(sp)
    sd s0, 8(sp)
    sd s1, 16(sp)
    sd s2, 24(sp)
    sd s3, 32(sp)
    sd s4, 40(sp)
    sd s5, 48(sp)
    sd s6, 56(sp)
    sd s7, 64(sp)
    sd s8, 72(sp)
    sd s9, 80(sp)
    sd s10, 88(sp)
    sd s11, 96(sp)
    csrr t1, sstatus
    sd t1, {context_status}(sp)
    sd gp, {context_gp}(sp)
    sd tp, {context_tp}(sp)
    .if {per_cpu}
    addi t0, tp, {cpu_entry}
    .else
    la t0, RISCV64_USER_ENTRY_CONTEXT
    .endif
    sd sp, 0(t0)
.endm

.macro zero_user_fp
    # Caller must have enabled sstatus.FS before executing FP/fcsr instructions.
    # Kernel target stays integer-only (`riscv64imac`), so F/D encoding is
    # scoped strictly inside `.option push` / `.option pop`.
    .option push
    .option arch, +f, +d
    csrw fcsr, zero
    fmv.d.x f0, zero
    fmv.d.x f1, zero
    fmv.d.x f2, zero
    fmv.d.x f3, zero
    fmv.d.x f4, zero
    fmv.d.x f5, zero
    fmv.d.x f6, zero
    fmv.d.x f7, zero
    fmv.d.x f8, zero
    fmv.d.x f9, zero
    fmv.d.x f10, zero
    fmv.d.x f11, zero
    fmv.d.x f12, zero
    fmv.d.x f13, zero
    fmv.d.x f14, zero
    fmv.d.x f15, zero
    fmv.d.x f16, zero
    fmv.d.x f17, zero
    fmv.d.x f18, zero
    fmv.d.x f19, zero
    fmv.d.x f20, zero
    fmv.d.x f21, zero
    fmv.d.x f22, zero
    fmv.d.x f23, zero
    fmv.d.x f24, zero
    fmv.d.x f25, zero
    fmv.d.x f26, zero
    fmv.d.x f27, zero
    fmv.d.x f28, zero
    fmv.d.x f29, zero
    fmv.d.x f30, zero
    fmv.d.x f31, zero
    .option pop
.endm

.balign 4
.globl riscv64_enter_user
.type riscv64_enter_user, @function
# a0 = user entry point, a1 = user stack pointer, a2 = first argument.
riscv64_enter_user:
    save_kernel_context
    # Program counter of the first entry into user mode.
    csrw sepc, a0
    # SPP=0 selects user mode. SIE and SPIE stay cleared so S-mode Rust remains
    # non-interruptible. UXL=2 selects 64-bit U-mode. FS=Off defers FP register
    # initialization until the task actually executes its first FP instruction.
    li t1, {user_sstatus_off}
    csrw sstatus, t1
    .if {per_cpu}
    addi t1, tp, {cpu_fp_enabled}
    .else
    la t1, RISCV64_USER_FP_ENABLED
    .endif
    sd zero, 0(t1)
    .if {per_cpu}
    addi t1, tp, {cpu_fp_trapped}
    .else
    la t1, RISCV64_USER_FP_TRAPPED
    .endif
    sd zero, 0(t1)
    .if {per_cpu}
    addi t1, tp, {cpu_fp_source}
    .else
    la t1, RISCV64_USER_FP_SOURCE
    .endif
    sd zero, 0(t1)
    # Arm the user trap stack: while the CPU is in user mode, sscratch holds
    # the top of the private kernel trap stack.
    .if {per_cpu}
    mv t1, tp
    .else
    la t1, RISCV64_TRAP_STACK
    li t2, {trap_stack_size}
    add t1, t1, t2
    .endif
    csrw sscratch, t1
    # Keep the user stack pointer and the first argument in registers that the
    # clearing below does not touch.
    mv t0, a1
    mv t1, a2
    # Clear every general-purpose register the user program can observe, so no
    # kernel value leaks into user mode. Only the entry argument and the user
    # stack pointer are visible to the program.
    mv ra, zero
    mv gp, zero
    mv tp, zero
    mv t2, zero
    mv t3, zero
    mv t4, zero
    mv t5, zero
    mv t6, zero
    mv s0, zero
    mv s1, zero
    mv s2, zero
    mv s3, zero
    mv s4, zero
    mv s5, zero
    mv s6, zero
    mv s7, zero
    mv s8, zero
    mv s9, zero
    mv s10, zero
    mv s11, zero
    mv a0, zero
    mv a1, zero
    mv a2, zero
    mv a3, zero
    mv a4, zero
    mv a5, zero
    mv a6, zero
    mv a7, zero
    mv a0, t1
    mv sp, t0
    # t0 and t1 only carried the user stack pointer and the entry argument, so
    # they are cleared as well: the program starts with no kernel value in any
    # general-purpose register.
    mv t0, zero
    mv t1, zero
    sret
.size riscv64_enter_user, . - riscv64_enter_user

.balign 4
.globl riscv64_resume_user
.type riscv64_resume_user, @function
# a0 = aligned, live immutable UserContext in kernel memory. Save the
# current caller's continuation first; no old kernel stack frame is reused.
riscv64_resume_user:
    save_kernel_context
    mv t6, a0
    ld t0, {user_pc}(t6)
    csrw sepc, t0
    # Adaptive on-demand lazy FPU: cool (1) or unused (0) contexts enter with
    # FS=Off (zero FP loads/saves/scrubs/CSR writes); hot (2) contexts (e.g.
    # glibc pthread threads running _setjmp) eagerly restore FP with FS=Clean.
    .if {per_cpu}
    addi t1, tp, {cpu_fp_trapped}
    .else
    la t1, RISCV64_USER_FP_TRAPPED
    .endif
    sd zero, 0(t1)
    .if {per_cpu}
    addi t1, tp, {cpu_fp_source}
    .else
    la t1, RISCV64_USER_FP_SOURCE
    .endif
    sd t6, 0(t1)
    ld t1, {user_fp_enabled}(t6)
    li t2, 2
    bgeu t1, t2, .Lresume_fp_hot
    .if {per_cpu}
    addi t1, tp, {cpu_fp_enabled}
    .else
    la t1, RISCV64_USER_FP_ENABLED
    .endif
    sd zero, 0(t1)
    li t0, {user_sstatus_off}
    csrw sstatus, t0
    j .Lresume_gprs
.Lresume_fp_hot:
    .if {per_cpu}
    addi t1, tp, {cpu_fp_enabled}
    .else
    la t1, RISCV64_USER_FP_ENABLED
    .endif
    li t2, 1
    sd t2, 0(t1)
    li t0, {user_sstatus_clean}
    csrw sstatus, t0
    .option push
    .option arch, +f, +d
    ld t1, {user_fcsr}(t6)
    csrw fcsr, t1
    fld f0, {user_fregisters}+0*8(t6)
    fld f1, {user_fregisters}+1*8(t6)
    fld f2, {user_fregisters}+2*8(t6)
    fld f3, {user_fregisters}+3*8(t6)
    fld f4, {user_fregisters}+4*8(t6)
    fld f5, {user_fregisters}+5*8(t6)
    fld f6, {user_fregisters}+6*8(t6)
    fld f7, {user_fregisters}+7*8(t6)
    fld f8, {user_fregisters}+8*8(t6)
    fld f9, {user_fregisters}+9*8(t6)
    fld f10, {user_fregisters}+10*8(t6)
    fld f11, {user_fregisters}+11*8(t6)
    fld f12, {user_fregisters}+12*8(t6)
    fld f13, {user_fregisters}+13*8(t6)
    fld f14, {user_fregisters}+14*8(t6)
    fld f15, {user_fregisters}+15*8(t6)
    fld f16, {user_fregisters}+16*8(t6)
    fld f17, {user_fregisters}+17*8(t6)
    fld f18, {user_fregisters}+18*8(t6)
    fld f19, {user_fregisters}+19*8(t6)
    fld f20, {user_fregisters}+20*8(t6)
    fld f21, {user_fregisters}+21*8(t6)
    fld f22, {user_fregisters}+22*8(t6)
    fld f23, {user_fregisters}+23*8(t6)
    fld f24, {user_fregisters}+24*8(t6)
    fld f25, {user_fregisters}+25*8(t6)
    fld f26, {user_fregisters}+26*8(t6)
    fld f27, {user_fregisters}+27*8(t6)
    fld f28, {user_fregisters}+28*8(t6)
    fld f29, {user_fregisters}+29*8(t6)
    fld f30, {user_fregisters}+30*8(t6)
    fld f31, {user_fregisters}+31*8(t6)
    .option pop
    csrw sstatus, t0
.Lresume_gprs:
    .if {per_cpu}
    mv t0, tp
    .else
    la t0, RISCV64_TRAP_STACK
    li t1, {trap_stack_size}
    add t0, t0, t1
    .endif
    csrw sscratch, t0
    # t6 is the context base until the final load. SP is only a saved user
    # integer; after restoring it, no S-mode instruction addresses via SP.
    ld ra, {user_registers}+1*8(t6)
    ld sp, {user_registers}+2*8(t6)
    ld gp, {user_registers}+3*8(t6)
    ld tp, {user_registers}+4*8(t6)
    ld t0, {user_registers}+5*8(t6)
    ld t1, {user_registers}+6*8(t6)
    ld t2, {user_registers}+7*8(t6)
    ld s0, {user_registers}+8*8(t6)
    ld s1, {user_registers}+9*8(t6)
    ld a0, {user_registers}+10*8(t6)
    ld a1, {user_registers}+11*8(t6)
    ld a2, {user_registers}+12*8(t6)
    ld a3, {user_registers}+13*8(t6)
    ld a4, {user_registers}+14*8(t6)
    ld a5, {user_registers}+15*8(t6)
    ld a6, {user_registers}+16*8(t6)
    ld a7, {user_registers}+17*8(t6)
    ld s2, {user_registers}+18*8(t6)
    ld s3, {user_registers}+19*8(t6)
    ld s4, {user_registers}+20*8(t6)
    ld s5, {user_registers}+21*8(t6)
    ld s6, {user_registers}+22*8(t6)
    ld s7, {user_registers}+23*8(t6)
    ld s8, {user_registers}+24*8(t6)
    ld s9, {user_registers}+25*8(t6)
    ld s10, {user_registers}+26*8(t6)
    ld s11, {user_registers}+27*8(t6)
    ld t3, {user_registers}+28*8(t6)
    ld t4, {user_registers}+29*8(t6)
    ld t5, {user_registers}+30*8(t6)
    ld t6, {user_registers}+31*8(t6)
    sret
.size riscv64_resume_user, . - riscv64_resume_user

.balign 4
.globl riscv64_unwind_to_kernel
.type riscv64_unwind_to_kernel, @function
riscv64_unwind_to_kernel:
    # Clear the borrowed UserContext pointer and scrub hardware user FP state
    # only if this slice loaded live FP state.
    .if {per_cpu}
    addi t0, tp, {cpu_fp_source}
    .else
    la t0, RISCV64_USER_FP_SOURCE
    .endif
    sd zero, 0(t0)
    .if {per_cpu}
    addi t0, tp, {cpu_fp_trapped}
    .else
    la t0, RISCV64_USER_FP_TRAPPED
    .endif
    sd zero, 0(t0)
    .if {per_cpu}
    addi t0, tp, {cpu_fp_enabled}
    .else
    la t0, RISCV64_USER_FP_ENABLED
    .endif
    ld t1, 0(t0)
    beqz t1, .Lunwind_fp_done
    sd zero, 0(t0)
    li t0, {sstatus_fs_dirty}
    csrs sstatus, t0
    zero_user_fp
.Lunwind_fp_done:
    # Restore the kernel context saved by riscv64_enter_user and return to the
    # kernel continuation point. The user root is still active here; the caller
    # restores the kernel root before it drops the user mappings.
    .if {per_cpu}
    addi t0, tp, {cpu_entry}
    .else
    la t0, RISCV64_USER_ENTRY_CONTEXT
    .endif
    ld sp, 0(t0)
    # Restore the kernel status (FS=Off), gp and tp, so the continuation point
    # is not left with the privilege level or register state of the user task.
    ld t1, {context_status}(sp)
    csrw sstatus, t1
    ld t1, {context_gp}(sp)
    mv gp, t1
    ld t1, {context_tp}(sp)
    mv tp, t1
    # The CPU is in supervisor mode, so the trap stack contract holds again.
    csrw sscratch, zero
    ld ra, 0(sp)
    ld s0, 8(sp)
    ld s1, 16(sp)
    ld s2, 24(sp)
    ld s3, 32(sp)
    ld s4, 40(sp)
    ld s5, 48(sp)
    ld s6, 56(sp)
    ld s7, 64(sp)
    ld s8, 72(sp)
    ld s9, 80(sp)
    ld s10, 88(sp)
    ld s11, 96(sp)
    addi sp, sp, 128
    ret
.size riscv64_unwind_to_kernel, . - riscv64_unwind_to_kernel

.balign 4
.globl riscv64_init_user_fp
.type riscv64_init_user_fp, @function
riscv64_init_user_fp:
    li t0, {sstatus_fs_dirty}
    csrs sstatus, t0
    zero_user_fp
    li t0, {sstatus_fs_mask}
    csrc sstatus, t0
    .if {per_cpu}
    addi t0, tp, {cpu_fp_enabled}
    .else
    la t0, RISCV64_USER_FP_ENABLED
    .endif
    li t1, 1
    sd t1, 0(t0)
    ret
.size riscv64_init_user_fp, . - riscv64_init_user_fp

.balign 4
.globl riscv64_restore_user_fp
.type riscv64_restore_user_fp, @function
# a0 = *const UserContext
riscv64_restore_user_fp:
    li t0, {sstatus_fs_dirty}
    csrs sstatus, t0
    .option push
    .option arch, +f, +d
    ld t1, {user_fcsr}(a0)
    csrw fcsr, t1
    fld f0, {user_fregisters}+0*8(a0)
    fld f1, {user_fregisters}+1*8(a0)
    fld f2, {user_fregisters}+2*8(a0)
    fld f3, {user_fregisters}+3*8(a0)
    fld f4, {user_fregisters}+4*8(a0)
    fld f5, {user_fregisters}+5*8(a0)
    fld f6, {user_fregisters}+6*8(a0)
    fld f7, {user_fregisters}+7*8(a0)
    fld f8, {user_fregisters}+8*8(a0)
    fld f9, {user_fregisters}+9*8(a0)
    fld f10, {user_fregisters}+10*8(a0)
    fld f11, {user_fregisters}+11*8(a0)
    fld f12, {user_fregisters}+12*8(a0)
    fld f13, {user_fregisters}+13*8(a0)
    fld f14, {user_fregisters}+14*8(a0)
    fld f15, {user_fregisters}+15*8(a0)
    fld f16, {user_fregisters}+16*8(a0)
    fld f17, {user_fregisters}+17*8(a0)
    fld f18, {user_fregisters}+18*8(a0)
    fld f19, {user_fregisters}+19*8(a0)
    fld f20, {user_fregisters}+20*8(a0)
    fld f21, {user_fregisters}+21*8(a0)
    fld f22, {user_fregisters}+22*8(a0)
    fld f23, {user_fregisters}+23*8(a0)
    fld f24, {user_fregisters}+24*8(a0)
    fld f25, {user_fregisters}+25*8(a0)
    fld f26, {user_fregisters}+26*8(a0)
    fld f27, {user_fregisters}+27*8(a0)
    fld f28, {user_fregisters}+28*8(a0)
    fld f29, {user_fregisters}+29*8(a0)
    fld f30, {user_fregisters}+30*8(a0)
    fld f31, {user_fregisters}+31*8(a0)
    .option pop
    li t0, {sstatus_fs_mask}
    csrc sstatus, t0
    .if {per_cpu}
    addi t0, tp, {cpu_fp_enabled}
    .else
    la t0, RISCV64_USER_FP_ENABLED
    .endif
    li t1, 1
    sd t1, 0(t0)
    ret
.size riscv64_restore_user_fp, . - riscv64_restore_user_fp

.balign 4
.globl riscv64_save_user_fp
.type riscv64_save_user_fp, @function
# a0 = *mut [u64; 32], a1 = *mut usize (fcsr)
riscv64_save_user_fp:
    li t0, {sstatus_fs_dirty}
    csrs sstatus, t0
    .option push
    .option arch, +f, +d
    fsd f0, 0*8(a0)
    fsd f1, 1*8(a0)
    fsd f2, 2*8(a0)
    fsd f3, 3*8(a0)
    fsd f4, 4*8(a0)
    fsd f5, 5*8(a0)
    fsd f6, 6*8(a0)
    fsd f7, 7*8(a0)
    fsd f8, 8*8(a0)
    fsd f9, 9*8(a0)
    fsd f10, 10*8(a0)
    fsd f11, 11*8(a0)
    fsd f12, 12*8(a0)
    fsd f13, 13*8(a0)
    fsd f14, 14*8(a0)
    fsd f15, 15*8(a0)
    fsd f16, 16*8(a0)
    fsd f17, 17*8(a0)
    fsd f18, 18*8(a0)
    fsd f19, 19*8(a0)
    fsd f20, 20*8(a0)
    fsd f21, 21*8(a0)
    fsd f22, 22*8(a0)
    fsd f23, 23*8(a0)
    fsd f24, 24*8(a0)
    fsd f25, 25*8(a0)
    fsd f26, 26*8(a0)
    fsd f27, 27*8(a0)
    fsd f28, 28*8(a0)
    fsd f29, 29*8(a0)
    fsd f30, 30*8(a0)
    fsd f31, 31*8(a0)
    csrr t0, fcsr
    sd t0, 0(a1)
    .option pop
    li t0, {sstatus_fs_mask}
    csrc sstatus, t0
    ret
.size riscv64_save_user_fp, . - riscv64_save_user_fp
