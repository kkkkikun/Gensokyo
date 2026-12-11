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
    # Disable FS in S-mode only if non-zero (avoids a sstatus CSR write / TCG
    # TB exit on the 99.9% of traps where lazy FPU has not been activated).
    ld t0, {sstatus}(sp)
    li t1, {sstatus_fs_mask}
    and t1, t0, t1
    beqz t1, 1f
    csrc sstatus, t1
1:
    # The origin of the trap is the privilege level in the saved status.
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
    # Only rewrite sstatus on RESUME when FS != Off (either FP was active on
    # entry and cleared above, or handle_user_trap lazily activated FP). When
    # FS == Off, hardware sstatus is already identical to frame.sstatus.
    ld t1, {sstatus}(sp)
    li t2, {sstatus_fs_mask}
    and t2, t1, t2
    beqz t2, 2f
    csrw sstatus, t1
2:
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
