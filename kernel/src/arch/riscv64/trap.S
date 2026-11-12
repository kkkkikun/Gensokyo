.section .text.trap, "ax"
.balign 4
.globl riscv64_trap_entry
.type riscv64_trap_entry, @function
riscv64_trap_entry:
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
    # t0 is already saved. Record the interrupted SP, not the frame address.
    addi t0, sp, {frame_size}
    sd t0, 2*8(sp)
    csrr t0, sstatus
    sd t0, {sstatus}(sp)
    csrr t0, sepc
    sd t0, {sepc}(sp)
    csrr t0, scause
    sd t0, {scause}(sp)
    csrr t0, stval
    sd t0, {stval}(sp)
    mv a0, sp
    tail riscv64_trap_handler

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
