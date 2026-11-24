.section .text.trap, "ax"
.balign 4
.globl riscv64_trap_entry
.type riscv64_trap_entry, @function
riscv64_trap_entry:
    # Contract: sscratch is zero while the CPU runs in supervisor mode, and
    # holds the top of the private kernel trap stack while the CPU runs in
    # user mode. The swap below either restores the supervisor stack pointer
    # or moves to the trusted trap stack. No general purpose register is
    # touched before the frame is saved, so the interrupted values survive.
    csrrw sp, sscratch, sp
    beqz sp, .Lsupervisor_stack
    # User mode: the frame is built on the private trap stack, and sscratch
    # now holds the interrupted user stack pointer.
    j .Lbuild_frame
.Lsupervisor_stack:
    # Supervisor mode: undo the swap, so the frame is built below the current
    # kernel stack pointer. A nested trap therefore never reuses the frame
    # region of a trap that is still live.
    csrrw sp, sscratch, sp
.Lbuild_frame:
    addi sp, sp, -{frame_size}
    sd zero, 0*8(sp)
    sd ra, 1*8(sp)
    sd gp, 3*8(sp)
    sd tp, 4*8(sp)
    sd t0, 5*8(sp)
    sd t1, 6*8(sp)
    sd t2, 7*8(sp)
    sd s0, 8*8(sp)
    sd s1, 9*8(sp)
    sd a0, 10*8(sp)
    sd a1, 11*8(sp)
    sd a2, 12*8(sp)
    sd a3, 13*8(sp)
    sd a4, 14*8(sp)
    sd a5, 15*8(sp)
    sd a6, 16*8(sp)
    sd a7, 17*8(sp)
    sd s2, 18*8(sp)
    sd s3, 19*8(sp)
    sd s4, 20*8(sp)
    sd s5, 21*8(sp)
    sd s6, 22*8(sp)
    sd s7, 23*8(sp)
    sd s8, 24*8(sp)
    sd s9, 25*8(sp)
    sd s10, 26*8(sp)
    sd s11, 27*8(sp)
    sd t3, 28*8(sp)
    sd t4, 29*8(sp)
    sd t5, 30*8(sp)
    sd t6, 31*8(sp)
    csrr t0, sstatus
    sd t0, {sstatus}(sp)
    csrr t0, sepc
    sd t0, {sepc}(sp)
    csrr t0, scause
    sd t0, {scause}(sp)
    csrr t0, stval
    sd t0, {stval}(sp)
    # Save floating-point state only when sstatus.FS != Off (user traps).
    # Kernel S-mode traps run with FS=Off; executing fsd/csrr fcsr with FS=Off
    # would recurse with an illegal-instruction fault.
    ld t0, {sstatus}(sp)
    li t1, {sstatus_fs_mask}
    and t2, t0, t1
    beqz t2, .Lskip_fp_save
    .option push
    .option arch, +f, +d
    fsd f0, {fregisters}+0*8(sp)
    fsd f1, {fregisters}+1*8(sp)
    fsd f2, {fregisters}+2*8(sp)
    fsd f3, {fregisters}+3*8(sp)
    fsd f4, {fregisters}+4*8(sp)
    fsd f5, {fregisters}+5*8(sp)
    fsd f6, {fregisters}+6*8(sp)
    fsd f7, {fregisters}+7*8(sp)
    fsd f8, {fregisters}+8*8(sp)
    fsd f9, {fregisters}+9*8(sp)
    fsd f10, {fregisters}+10*8(sp)
    fsd f11, {fregisters}+11*8(sp)
    fsd f12, {fregisters}+12*8(sp)
    fsd f13, {fregisters}+13*8(sp)
    fsd f14, {fregisters}+14*8(sp)
    fsd f15, {fregisters}+15*8(sp)
    fsd f16, {fregisters}+16*8(sp)
    fsd f17, {fregisters}+17*8(sp)
    fsd f18, {fregisters}+18*8(sp)
    fsd f19, {fregisters}+19*8(sp)
    fsd f20, {fregisters}+20*8(sp)
    fsd f21, {fregisters}+21*8(sp)
    fsd f22, {fregisters}+22*8(sp)
    fsd f23, {fregisters}+23*8(sp)
    fsd f24, {fregisters}+24*8(sp)
    fsd f25, {fregisters}+25*8(sp)
    fsd f26, {fregisters}+26*8(sp)
    fsd f27, {fregisters}+27*8(sp)
    fsd f28, {fregisters}+28*8(sp)
    fsd f29, {fregisters}+29*8(sp)
    fsd f30, {fregisters}+30*8(sp)
    fsd f31, {fregisters}+31*8(sp)
    csrr t2, fcsr
    sd t2, {fcsr}(sp)
    .option pop
    # Disable FS in S-mode so kernel Rust stays strictly integer-only.
    csrc sstatus, t1
    j .Lfp_save_done
.Lskip_fp_save:
    sd zero, {fregisters}+0*8(sp)
    sd zero, {fregisters}+1*8(sp)
    sd zero, {fregisters}+2*8(sp)
    sd zero, {fregisters}+3*8(sp)
    sd zero, {fregisters}+4*8(sp)
    sd zero, {fregisters}+5*8(sp)
    sd zero, {fregisters}+6*8(sp)
    sd zero, {fregisters}+7*8(sp)
    sd zero, {fregisters}+8*8(sp)
    sd zero, {fregisters}+9*8(sp)
    sd zero, {fregisters}+10*8(sp)
    sd zero, {fregisters}+11*8(sp)
    sd zero, {fregisters}+12*8(sp)
    sd zero, {fregisters}+13*8(sp)
    sd zero, {fregisters}+14*8(sp)
    sd zero, {fregisters}+15*8(sp)
    sd zero, {fregisters}+16*8(sp)
    sd zero, {fregisters}+17*8(sp)
    sd zero, {fregisters}+18*8(sp)
    sd zero, {fregisters}+19*8(sp)
    sd zero, {fregisters}+20*8(sp)
    sd zero, {fregisters}+21*8(sp)
    sd zero, {fregisters}+22*8(sp)
    sd zero, {fregisters}+23*8(sp)
    sd zero, {fregisters}+24*8(sp)
    sd zero, {fregisters}+25*8(sp)
    sd zero, {fregisters}+26*8(sp)
    sd zero, {fregisters}+27*8(sp)
    sd zero, {fregisters}+28*8(sp)
    sd zero, {fregisters}+29*8(sp)
    sd zero, {fregisters}+30*8(sp)
    sd zero, {fregisters}+31*8(sp)
    sd zero, {fcsr}(sp)
.Lfp_save_done:
    # The origin of the trap is the privilege level in the saved status.
    ld t0, {sstatus}(sp)
    andi t0, t0, 0x100
    bnez t0, .Lsupervisor_origin
    # User mode: the interrupted stack pointer is the user stack, which
    # sscratch kept for us.
    csrr t0, sscratch
    sd t0, 2*8(sp)
    # The kernel needs its own gp and tp before it calls Rust; the
    # interrupted values are in the frame and are restored on return.
    la t1, RISCV64_USER_ENTRY_CONTEXT
    ld t1, 0(t1)
    ld t2, {kernel_gp}(t1)
    ld t3, {kernel_tp}(t1)
    mv gp, t2
    mv tp, t3
    j .Lorigin_done
.Lsupervisor_origin:
    # The interrupted stack pointer is the frame base plus the frame size.
    addi t0, sp, {frame_size}
    sd t0, 2*8(sp)
.Lorigin_done:
    # The CPU is in supervisor mode now, so the contract is restored: a
    # nested trap allocates below the current stack pointer instead of
    # reusing the user trap stack top.
    csrw sscratch, zero
    mv a0, sp
    call riscv64_trap_handler
    # a0 selects the outcome: 0 resumes the interrupted context, 1 ends the
    # user program and returns to the kernel continuation point.
    bnez a0, .Lterminate
    # Resume: restore the interrupted context and return to user mode.
    ld t1, {sepc}(sp)
    csrw sepc, t1
    # Ensure FS != Off before fld/csrw fcsr; saved sstatus already carries the
    # fixed U-mode policy (SPP=0, UXL=2, SIE/SPIE/SUM=0).
    ld t1, {sstatus}(sp)
    li t2, {sstatus_fs_mask}
    and t3, t1, t2
    bnez t3, 1f
    li t3, {sstatus_fs_initial}
    or t1, t1, t3
1:
    csrw sstatus, t1
    .option push
    .option arch, +f, +d
    fld f0, {fregisters}+0*8(sp)
    fld f1, {fregisters}+1*8(sp)
    fld f2, {fregisters}+2*8(sp)
    fld f3, {fregisters}+3*8(sp)
    fld f4, {fregisters}+4*8(sp)
    fld f5, {fregisters}+5*8(sp)
    fld f6, {fregisters}+6*8(sp)
    fld f7, {fregisters}+7*8(sp)
    fld f8, {fregisters}+8*8(sp)
    fld f9, {fregisters}+9*8(sp)
    fld f10, {fregisters}+10*8(sp)
    fld f11, {fregisters}+11*8(sp)
    fld f12, {fregisters}+12*8(sp)
    fld f13, {fregisters}+13*8(sp)
    fld f14, {fregisters}+14*8(sp)
    fld f15, {fregisters}+15*8(sp)
    fld f16, {fregisters}+16*8(sp)
    fld f17, {fregisters}+17*8(sp)
    fld f18, {fregisters}+18*8(sp)
    fld f19, {fregisters}+19*8(sp)
    fld f20, {fregisters}+20*8(sp)
    fld f21, {fregisters}+21*8(sp)
    fld f22, {fregisters}+22*8(sp)
    fld f23, {fregisters}+23*8(sp)
    fld f24, {fregisters}+24*8(sp)
    fld f25, {fregisters}+25*8(sp)
    fld f26, {fregisters}+26*8(sp)
    fld f27, {fregisters}+27*8(sp)
    fld f28, {fregisters}+28*8(sp)
    fld f29, {fregisters}+29*8(sp)
    fld f30, {fregisters}+30*8(sp)
    fld f31, {fregisters}+31*8(sp)
    ld t0, {fcsr}(sp)
    csrw fcsr, t0
    .option pop
    # fld/csrw fcsr put hardware FS in Dirty (11); clear bit 13 to return Clean (10).
    li t3, {sstatus_fs_initial}
    csrc sstatus, t3
    # Arm the user trap stack again before returning to user mode.
    la t2, RISCV64_TRAP_STACK
    li t3, {trap_stack_size}
    add t2, t2, t3
    csrw sscratch, t2
    ld ra, 1*8(sp)
    ld gp, 3*8(sp)
    ld tp, 4*8(sp)
    ld t0, 5*8(sp)
    ld t1, 6*8(sp)
    ld t2, 7*8(sp)
    ld s0, 8*8(sp)
    ld s1, 9*8(sp)
    ld a0, 10*8(sp)
    ld a1, 11*8(sp)
    ld a2, 12*8(sp)
    ld a3, 13*8(sp)
    ld a4, 14*8(sp)
    ld a5, 15*8(sp)
    ld a6, 16*8(sp)
    ld a7, 17*8(sp)
    ld s2, 18*8(sp)
    ld s3, 19*8(sp)
    ld s4, 20*8(sp)
    ld s5, 21*8(sp)
    ld s6, 22*8(sp)
    ld s7, 23*8(sp)
    ld s8, 24*8(sp)
    ld s9, 25*8(sp)
    ld s10, 26*8(sp)
    ld s11, 27*8(sp)
    ld t3, 28*8(sp)
    ld t4, 29*8(sp)
    ld t5, 30*8(sp)
    ld t6, 31*8(sp)
    # The stack pointer is restored last, because it is the frame base itself.
    ld sp, 2*8(sp)
    sret
.Lterminate:
    # The user program ended: restore the kernel context and continue in the
    # kernel, so the caller can reclaim the user mappings.
    j riscv64_unwind_to_kernel

.section .text.trap_probes, "ax"
.balign 4
.globl riscv64_probe_illegal
.type riscv64_probe_illegal, @function
riscv64_probe_illegal:
    li t0, 0x13579
    li t1, 0x2468a
    li a0, 0x1122
    mv t2, sp
.globl riscv64_probe_illegal_pc
riscv64_probe_illegal_pc:
    .word 0
1:  j 1b

.balign 4
.globl riscv64_probe_breakpoint
.type riscv64_probe_breakpoint, @function
riscv64_probe_breakpoint:
    li t0, 0x13579
    li t1, 0x2468a
    li a0, 0x1122
    mv t2, sp
.globl riscv64_probe_breakpoint_pc
riscv64_probe_breakpoint_pc:
    .word 0x00100073
2:  j 2b
