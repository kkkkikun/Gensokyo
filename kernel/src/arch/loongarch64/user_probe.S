.section .text.user_probe, "ax"
.balign 4
.globl loongarch64_user_probe_entry
.type loongarch64_user_probe_entry, @function
# Position-independent PLV3 user-mode probe program for LoongArch64.
# Register ABI (LP64): $r11 ($a7) = syscall number, $r4..$r9 ($a0..$a5) = args.
# Dispatch touches ONLY $a0 ($r4) so Scenario 7 (gpr-init) verifies every other
# non-stack GPR starts zeroed on fresh entry.
loongarch64_user_probe_entry:
    addi.d $a0, $a0, -1
    bnez $a0, .Lnext_scenario_1
    b .Lscenario_write
.Lnext_scenario_1:
    addi.d $a0, $a0, -1
    bnez $a0, .Lnext_scenario_2
    b .Lscenario_errors
.Lnext_scenario_2:
    addi.d $a0, $a0, -1
    bnez $a0, .Lnext_scenario_3
    b .Lscenario_unmapped_exec
.Lnext_scenario_3:
    addi.d $a0, $a0, -1
    bnez $a0, .Lnext_scenario_4
    b .Lscenario_readonly
.Lnext_scenario_4:
    addi.d $a0, $a0, -1
    bnez $a0, .Lnext_scenario_5
    b .Lscenario_kernel_read
.Lnext_scenario_5:
    addi.d $a0, $a0, -1
    bnez $a0, .Lnext_scenario_6
    b .Lscenario_kernel_write
.Lnext_scenario_6:
    addi.d $a0, $a0, -1
    bnez $a0, .Lnext_scenario_7
    b .Lscenario_gpr_init
.Lnext_scenario_7:
    addi.d $a0, $a0, -1
    bnez $a0, .Lnext_scenario_8
    b .Lscenario_invalid_sp
.Lnext_scenario_8:
    addi.d $a0, $a0, -1
    bnez $a0, .Lnext_scenario_9
    b .Lscenario_uname
.Lnext_scenario_9:
    addi.d $a0, $a0, -1
    bnez $a0, .Lnext_scenario_10
    b .Lscenario_brk
.Lnext_scenario_10:
    addi.d $a0, $a0, -1
    bnez $a0, .Lnext_scenario_11
    b .Lscenario_brk_fault
.Lnext_scenario_11:
    addi.d $a0, $a0, -1
    bnez $a0, .Lnext_scenario_12
    b .Lscenario_brk_budget
.Lnext_scenario_12:
    addi.d $a0, $a0, -1
    bnez $a0, .Lnext_scenario_13
    b .Lscenario_time
.Lnext_scenario_13:
    addi.d $a0, $a0, -1
    bnez $a0, .Lunknown_scenario
    b .Lscenario_nanosleep
.Lunknown_scenario:
    li.d $a7, 93
    li.d $a0, 90
    syscall 0

.balign 4
.Lscenario_write:
    li.d $s0, 0x1111
    li.d $s1, 0x2222
    li.d $s2, 0x3333
    li.d $a7, 64
    li.d $a0, 1
    li.d $a1, {data_base}
    li.d $a2, {message_one_len}
    syscall 0
    li.d $t1, {message_one_len}
    bne $a0, $t1, .Lfail_write
    li.d $t1, 0x1111
    bne $s0, $t1, .Lfail_write
    li.d $t1, 0x2222
    bne $s1, $t1, .Lfail_write
    li.d $t1, 0x3333
    bne $s2, $t1, .Lfail_write
    move $t1, $sp
    li.d $t2, {stack_top}
    bne $t1, $t2, .Lfail_write
    li.d $a7, 64
    li.d $a0, 2
    li.d $a1, {data_base} + {message_one_len}
    li.d $a2, {message_two_len}
    syscall 0
    li.d $t1, {message_two_len}
    bne $a0, $t1, .Lfail_write
    li.d $a7, 64
    li.d $a0, 1
    li.d $a1, {data_base}
    li.d $a2, {message_one_len}
    syscall 0
    li.d $t1, {message_one_len}
    bne $a0, $t1, .Lfail_write
    li.d $a7, 93
    li.d $a0, 0
    syscall 0
.Lfail_write:
    li.d $a7, 93
    li.d $a0, 111
    syscall 0

.balign 4
.Lscenario_errors:
    li.d $a7, 1234
    li.d $a0, 0
    syscall 0
    li.d $t1, -38
    bne $a0, $t1, .Lfail_errors
    li.d $a7, 64
    li.d $a0, 3
    li.d $a1, {data_base}
    li.d $a2, 4
    syscall 0
    li.d $t1, -9
    bne $a0, $t1, .Lfail_errors
    li.d $a7, 64
    li.d $a0, 1
    li.d $a1, 0
    li.d $a2, 4
    syscall 0
    li.d $t1, -14
    bne $a0, $t1, .Lfail_errors
    li.d $a7, 64
    li.d $a0, 1
    li.d $a1, 0x80200000
    li.d $a2, 4
    syscall 0
    li.d $t1, -14
    bne $a0, $t1, .Lfail_errors
    li.d $a7, 64
    li.d $a0, 1
    li.d $a1, 0x40000000
    li.d $a2, 4
    syscall 0
    li.d $t1, -14
    bne $a0, $t1, .Lfail_errors
    li.d $a7, 64
    li.d $a0, 1
    li.d $a1, {data_base} + 4092
    li.d $a2, 8
    syscall 0
    li.d $t1, -14
    bne $a0, $t1, .Lfail_errors
    li.d $a7, 64
    li.d $a0, 1
    li.d $a1, 0
    li.d $a2, 0
    syscall 0
    bnez $a0, .Lfail_errors
    li.d $a7, 64
    li.d $a0, 1
    li.d $a1, {data_base}
    li.d $a2, {message_one_len}
    syscall 0
    li.d $t1, {message_one_len}
    bne $a0, $t1, .Lfail_errors
    li.d $a7, 93
    li.d $a0, 0
    syscall 0
.Lfail_errors:
    li.d $a7, 93
    li.d $a0, 112
    syscall 0

.balign 4
.Lscenario_unmapped_exec:
    # Fetch from an unmapped user page -> PIF (ecode = 3).
    # Mapped NX user pages hit QEMU 10.0.2 recursive BADI fetch on PNX.
    li.d $t0, {noexec_page}
    jirl $zero, $t0, 0
    li.d $a7, 93
    li.d $a0, 113
    syscall 0

.balign 4
.Lscenario_readonly:
    # Store into a read-only user page -> PME (ecode = 4).
    li.d $t0, {readonly_page}
    li.d $t1, 0x41
    st.b $t1, $t0, 0
    li.d $a7, 93
    li.d $a0, 114
    syscall 0

.balign 4
.Lscenario_kernel_read:
    # Load from a U=0 kernel page -> PPI (ecode = 7).
    li.d $t0, 0x80200000
    ld.d $t1, $t0, 0
    li.d $a7, 93
    li.d $a0, 115
    syscall 0

.balign 4
.Lscenario_kernel_write:
    # Store into a U=0 kernel page -> PPI (ecode = 7).
    li.d $t0, 0x80200000
    li.d $t1, 0x41
    st.d $t1, $t0, 0
    li.d $a7, 93
    li.d $a0, 116
    syscall 0

.balign 4
.Lscenario_gpr_init:
    # Every GPR except $zero ($r0), $sp ($r3), and argument $a0 ($r4) must be 0.
    bnez $r1, .Lfail_gpr
    bnez $r2, .Lfail_gpr
    bnez $r5, .Lfail_gpr
    bnez $r6, .Lfail_gpr
    bnez $r7, .Lfail_gpr
    bnez $r8, .Lfail_gpr
    bnez $r9, .Lfail_gpr
    bnez $r10, .Lfail_gpr
    bnez $r11, .Lfail_gpr
    bnez $r12, .Lfail_gpr
    bnez $r13, .Lfail_gpr
    bnez $r14, .Lfail_gpr
    bnez $r15, .Lfail_gpr
    bnez $r16, .Lfail_gpr
    bnez $r17, .Lfail_gpr
    bnez $r18, .Lfail_gpr
    bnez $r19, .Lfail_gpr
    bnez $r20, .Lfail_gpr
    bnez $r21, .Lfail_gpr
    bnez $r22, .Lfail_gpr
    bnez $r23, .Lfail_gpr
    bnez $r24, .Lfail_gpr
    bnez $r25, .Lfail_gpr
    bnez $r26, .Lfail_gpr
    bnez $r27, .Lfail_gpr
    bnez $r28, .Lfail_gpr
    bnez $r29, .Lfail_gpr
    bnez $r30, .Lfail_gpr
    bnez $r31, .Lfail_gpr
    li.d $a7, 93
    li.d $a0, 0
    syscall 0
.Lfail_gpr:
    li.d $a7, 93
    li.d $a0, 117
    syscall 0

.balign 4
.Lscenario_invalid_sp:
    move $sp, $zero
    li.d $a7, 64
    li.d $a0, 1
    li.d $a1, {data_base}
    li.d $a2, 4
    syscall 0
    li.d $t1, 4
    bne $a0, $t1, .Lfail_sp
    li.d $a7, 93
    li.d $a0, 0
    syscall 0
.Lfail_sp:
    li.d $a7, 93
    li.d $a0, 118
    syscall 0

.balign 4
.Lscenario_uname:
    li.d $a7, 160
    li.d $a0, 0
    syscall 0
    li.d $t1, -14
    bne $a0, $t1, .Lfail_uname
    li.d $a7, 160
    li.d $a0, 0x80200000
    syscall 0
    li.d $t1, -14
    bne $a0, $t1, .Lfail_uname
    li.d $a7, 160
    li.d $a0, {data_base} + 4092
    syscall 0
    li.d $t1, -14
    bne $a0, $t1, .Lfail_uname
    li.d $a7, 160
    li.d $a0, {data_base}
    syscall 0
    bnez $a0, .Lfail_uname
    li.d $t3, {data_base}
    ld.bu $t1, $t3, 0
    li.d $t2, {utsname_first_byte}
    bne $t1, $t2, .Lfail_uname
    ld.bu $t1, $t3, {utsname_terminator_offset}
    bnez $t1, .Lfail_uname
    li.d $a7, 93
    li.d $a0, 0
    syscall 0
.Lfail_uname:
    li.d $a7, 93
    li.d $a0, 119
    syscall 0

.balign 4
.Lscenario_brk:
    li.d $a7, 214
    li.d $a0, 0
    syscall 0
    beqz $a0, .Lfail_brk
    move $s0, $a0
    move $s1, $a0
    li.d $t1, 4160
    add.d $t1, $s0, $t1
    li.d $a7, 214
    move $a0, $t1
    syscall 0
    bne $a0, $t1, .Lfail_brk
    move $s1, $t1
    ld.bu $t1, $s0, 0
    bnez $t1, .Lfail_brk
    li.d $t3, 4095
    add.d $t3, $s0, $t3
    ld.bu $t1, $t3, 0
    bnez $t1, .Lfail_brk
    li.d $t3, 4090
    add.d $t3, $s0, $t3
    li.d $t1, 0x5a
    st.b $t1, $t3, 0
    li.d $t3, 4100
    add.d $t3, $s0, $t3
    li.d $t2, 0xa5
    st.b $t2, $t3, 0
    li.d $t3, 4090
    add.d $t3, $s0, $t3
    ld.bu $t1, $t3, 0
    li.d $t4, 0x5a
    bne $t1, $t4, .Lfail_brk
    li.d $t3, 4100
    add.d $t3, $s0, $t3
    ld.bu $t1, $t3, 0
    li.d $t4, 0xa5
    bne $t1, $t4, .Lfail_brk
    li.d $a7, 214
    li.d $a0, 0x1000
    syscall 0
    bne $a0, $s1, .Lfail_brk
    li.d $a7, 214
    li.d $a0, 0x3ffff000
    syscall 0
    bne $a0, $s1, .Lfail_brk
    li.d $a7, 214
    li.d $a0, -1
    syscall 0
    bne $a0, $s1, .Lfail_brk
    li.d $a7, 214
    li.d $t1, 0x5000000
    add.d $t1, $s0, $t1
    move $a0, $t1
    syscall 0
    bne $a0, $s1, .Lfail_brk
    li.d $t3, 4100
    add.d $t3, $s0, $t3
    ld.bu $t1, $t3, 0
    li.d $t4, 0xa5
    bne $t1, $t4, .Lfail_brk
    li.d $a7, 214
    move $a0, $s0
    syscall 0
    bne $a0, $s0, .Lfail_brk
    li.d $a7, 214
    li.d $a0, 0
    syscall 0
    bne $a0, $s0, .Lfail_brk
    li.d $t1, 4160
    add.d $t1, $s0, $t1
    li.d $a7, 214
    move $a0, $t1
    syscall 0
    bne $a0, $t1, .Lfail_brk
    ld.bu $t1, $s0, 0
    bnez $t1, .Lfail_brk
    li.d $t3, 4100
    add.d $t3, $s0, $t3
    ld.bu $t1, $t3, 0
    bnez $t1, .Lfail_brk
    li.d $a7, 93
    li.d $a0, 0
    syscall 0
.Lfail_brk:
    li.d $a7, 93
    li.d $a0, 120
    syscall 0

.balign 4
.Lscenario_brk_fault:
    li.d $a7, 214
    li.d $a0, 0
    syscall 0
    move $s0, $a0
    li.d $t1, 4160
    add.d $t1, $s0, $t1
    li.d $a7, 214
    move $a0, $t1
    syscall 0
    bne $a0, $t1, .Lfail_brk_fault
    li.d $a7, 214
    move $a0, $s0
    syscall 0
    bne $a0, $s0, .Lfail_brk_fault
    # Unmapped heap page store -> PIS (ecode = 2).
    li.d $t1, 0x41
    st.b $t1, $s0, 0
    li.d $a7, 93
    li.d $a0, 121
    syscall 0
.Lfail_brk_fault:
    li.d $a7, 93
    li.d $a0, 122
    syscall 0

.balign 4
.Lscenario_brk_budget:
    li.d $a7, 214
    li.d $a0, 0
    syscall 0
    move $s0, $a0
    li.d $t1, 4160
    add.d $t1, $s0, $t1
    li.d $a7, 214
    move $a0, $t1
    syscall 0
    bne $a0, $t1, .Lfail_brk_budget
    move $s1, $t1
    li.d $t1, 0x5a
    st.b $t1, $s0, 0
    li.d $t1, 12480
    add.d $t1, $s0, $t1
    li.d $a7, 214
    move $a0, $t1
    syscall 0
    bne $a0, $s1, .Lfail_brk_budget
    li.d $t1, 12480
    add.d $t1, $s0, $t1
    li.d $a7, 214
    move $a0, $t1
    syscall 0
    bne $a0, $s1, .Lfail_brk_budget
    li.d $t1, 12480
    add.d $t1, $s0, $t1
    li.d $a7, 214
    move $a0, $t1
    syscall 0
    bne $a0, $s1, .Lfail_brk_budget
    li.d $a7, 214
    li.d $a0, 0
    syscall 0
    bne $a0, $s1, .Lfail_brk_budget
    ld.bu $t1, $s0, 0
    li.d $t3, 0x5a
    bne $t1, $t3, .Lfail_brk_budget
    # Load from rolled-back unmapped heap page -> PIL (ecode = 1).
    li.d $t3, 8192
    add.d $t3, $s0, $t3
    ld.bu $t1, $t3, 0
    li.d $a7, 93
    li.d $a0, 123
    syscall 0
.Lfail_brk_budget:
    li.d $a7, 93
    li.d $a0, 124
    syscall 0

.balign 4
.Lscenario_time:
    li.d $a7, 169
    li.d $a0, {data_base}
    li.d $a1, 0
    syscall 0
    bnez $a0, .Lfail_time
    li.d $a7, 169
    li.d $a0, 0
    li.d $a1, 0
    syscall 0
    bnez $a0, .Lfail_time
    li.d $a7, 169
    li.d $a0, 0x80200000
    li.d $a1, 0
    syscall 0
    li.d $t1, -14
    bne $a0, $t1, .Lfail_time
    li.d $a7, 169
    li.d $a0, {data_base} + 4092
    li.d $a1, 0
    syscall 0
    li.d $t1, -14
    bne $a0, $t1, .Lfail_time
    li.d $a7, 169
    li.d $a0, {data_base}
    li.d $a1, 0
    syscall 0
    bnez $a0, .Lfail_time
    li.d $t4, {data_base}
    ld.d $s0, $t4, 0
    ld.d $s1, $t4, 8
    li.d $t1, 4000000
.Lwait_time:
    addi.d $t1, $t1, -1
    bnez $t1, .Lwait_time
    li.d $a7, 169
    li.d $a0, {data_base}
    li.d $a1, 0
    syscall 0
    bnez $a0, .Lfail_time
    li.d $t4, {data_base}
    ld.d $t2, $t4, 0
    ld.d $t3, $t4, 8
    blt $t2, $s0, .Lfail_time
    blt $s0, $t2, .Ltime_advanced
    bne $t2, $s0, .Lfail_time
    bgeu $s1, $t3, .Lfail_time
.Ltime_advanced:
    li.d $a7, 93
    li.d $a0, 0
    syscall 0
.Lfail_time:
    li.d $a7, 93
    li.d $a0, 125
    syscall 0

.balign 4
.Lscenario_nanosleep:
    li.d $t4, {data_base}
    st.d $zero, $t4, 0
    st.d $zero, $t4, 8
    li.d $a7, 169
    move $a0, $t4
    li.d $a1, 0
    syscall 0
    bnez $a0, .Lfail_nanosleep
    li.d $t4, {data_base}
    ld.d $s0, $t4, 0
    ld.d $s1, $t4, 8
    st.d $zero, $t4, 0
    li.d $t5, 1000000
    st.d $t5, $t4, 8
    li.d $a7, 101
    move $a0, $t4
    li.d $a1, 0
    syscall 0
    bnez $a0, .Lfail_nanosleep
    li.d $a7, 169
    li.d $a0, {data_base}
    li.d $a1, 0
    syscall 0
    bnez $a0, .Lfail_nanosleep
    li.d $t4, {data_base}
    ld.d $t5, $t4, 0
    sub.d $t5, $t5, $s0
    ld.d $t6, $t4, 8
    sub.d $t6, $t6, $s1
    li.d $s2, 1000
    blt $t5, $zero, .Lfail_nanosleep
    beqz $t5, .Lmillisecond_same_second
    li.d $t3, 2
    bge $t5, $t3, .Lmillisecond_ok
    li.d $t3, 1000000
    add.d $t6, $t6, $t3
    blt $t6, $s2, .Lfail_nanosleep
    b .Lmillisecond_ok
.Lmillisecond_same_second:
    blt $t6, $s2, .Lfail_nanosleep
.Lmillisecond_ok:
    ld.d $s0, $t4, 0
    ld.d $s1, $t4, 8
    li.d $t5, 1
    st.d $t5, $t4, 0
    st.d $zero, $t4, 8
    li.d $a7, 101
    move $a0, $t4
    li.d $a1, 0
    syscall 0
    bnez $a0, .Lfail_nanosleep
    li.d $a7, 169
    li.d $a0, {data_base}
    li.d $a1, 0
    syscall 0
    bnez $a0, .Lfail_nanosleep
    li.d $t4, {data_base}
    ld.d $t5, $t4, 0
    sub.d $t5, $t5, $s0
    ld.d $t6, $t4, 8
    sub.d $t6, $t6, $s1
    li.d $s2, 1000000
    blt $t5, $zero, .Lfail_nanosleep
    beqz $t5, .Lsecond_same_second
    li.d $t3, 2
    bge $t5, $t3, .Lsecond_ok
    li.d $t3, 1000000
    add.d $t6, $t6, $t3
    blt $t6, $s2, .Lfail_nanosleep
    b .Lsecond_ok
.Lsecond_same_second:
    blt $t6, $s2, .Lfail_nanosleep
.Lsecond_ok:
    li.d $t4, {data_base}
    st.d $zero, $t4, 0
    st.d $zero, $t4, 8
    li.d $a7, 101
    move $a0, $t4
    li.d $a1, 0
    syscall 0
    bnez $a0, .Lfail_nanosleep
    li.d $t4, {data_base}
    li.d $t5, -1
    st.d $t5, $t4, 0
    st.d $zero, $t4, 8
    li.d $a7, 101
    move $a0, $t4
    li.d $a1, 0
    syscall 0
    li.d $t1, -22
    bne $a0, $t1, .Lfail_nanosleep
    li.d $t4, {data_base}
    st.d $zero, $t4, 0
    li.d $t5, -1
    st.d $t5, $t4, 8
    li.d $a7, 101
    move $a0, $t4
    li.d $a1, 0
    syscall 0
    li.d $t1, -22
    bne $a0, $t1, .Lfail_nanosleep
    li.d $t4, {data_base}
    st.d $zero, $t4, 0
    li.d $t5, 1000000000
    st.d $t5, $t4, 8
    li.d $a7, 101
    move $a0, $t4
    li.d $a1, 0
    syscall 0
    li.d $t1, -22
    bne $a0, $t1, .Lfail_nanosleep
    li.d $a7, 101
    li.d $a0, 0x80200000
    li.d $a1, 0
    syscall 0
    li.d $t1, -14
    bne $a0, $t1, .Lfail_nanosleep
    li.d $a7, 101
    li.d $a0, {data_base} + 4092
    li.d $a1, 0
    syscall 0
    li.d $t1, -14
    bne $a0, $t1, .Lfail_nanosleep
    li.d $a7, 93
    li.d $a0, 0
    syscall 0
.Lfail_nanosleep:
    li.d $a7, 93
    li.d $a0, 126
    syscall 0

.balign 4
.globl loongarch64_user_probe_end
loongarch64_user_probe_end:
