.section .text.user_probe, "ax"
.balign 4
.globl riscv64_user_probe_entry
.type riscv64_user_probe_entry, @function
# Hand-written user program for the user-mode probes.
#
# The program is position independent: it only uses absolute constants that the
# kernel sets up, so it can be copied into any user page and executed there.
# a0 selects the scenario; every scenario ends with the exit system call, and
# the protection scenarios end in a fault instead.
riscv64_user_probe_entry:
    # a0 selects the scenario. The dispatch only ever modifies a0, because a0
    # is the one register the program is allowed to see as non-zero; every
    # other general purpose register must still hold the value the kernel left
    # when it entered user mode. The initial register check depends on that.
    addi a0, a0, -1
    bnez a0, .Lnext_scenario_1
    j .Lscenario_write
.Lnext_scenario_1:
    addi a0, a0, -1
    bnez a0, .Lnext_scenario_2
    j .Lscenario_errors
.Lnext_scenario_2:
    addi a0, a0, -1
    bnez a0, .Lnext_scenario_3
    j .Lscenario_noexec
.Lnext_scenario_3:
    addi a0, a0, -1
    bnez a0, .Lnext_scenario_4
    j .Lscenario_readonly
.Lnext_scenario_4:
    addi a0, a0, -1
    bnez a0, .Lnext_scenario_5
    j .Lscenario_kernel_read
.Lnext_scenario_5:
    addi a0, a0, -1
    bnez a0, .Lnext_scenario_6
    j .Lscenario_kernel_write
.Lnext_scenario_6:
    addi a0, a0, -1
    bnez a0, .Lnext_scenario_7
    j .Lscenario_gpr_init
.Lnext_scenario_7:
    addi a0, a0, -1
    bnez a0, .Lnext_scenario_8
    j .Lscenario_invalid_sp
.Lnext_scenario_8:
    addi a0, a0, -1
    bnez a0, .Lnext_scenario_9
    j .Lscenario_uname
.Lnext_scenario_9:
    addi a0, a0, -1
    bnez a0, .Lnext_scenario_10
    j .Lscenario_brk
.Lnext_scenario_10:
    addi a0, a0, -1
    bnez a0, .Lnext_scenario_11
    j .Lscenario_brk_fault
.Lnext_scenario_11:
    addi a0, a0, -1
    bnez a0, .Lnext_scenario_12
    j .Lscenario_brk_budget
.Lnext_scenario_12:
    addi a0, a0, -1
    bnez a0, .Lnext_scenario_13
    j .Lscenario_time
.Lnext_scenario_13:
    addi a0, a0, -1
    bnez a0, .Lunknown_scenario
    j .Lscenario_nanosleep
.Lunknown_scenario:
    # Unknown scenario: report it through the exit code.
    li a7, 93
    li a0, 90
    ecall

.balign 4
.Lscenario_write:
    # Sentinels that the kernel must not disturb across a system call.
    li s0, 0x1111
    li s1, 0x2222
    li s2, 0x3333
    # write(1, message one, length one)
    li a7, 64
    li a0, 1
    li a1, {data_base}
    li a2, {message_one_len}
    ecall
    li t1, {message_one_len}
    bne a0, t1, .Lfail_write
    li t1, 0x1111
    bne s0, t1, .Lfail_write
    li t1, 0x2222
    bne s1, t1, .Lfail_write
    li t1, 0x3333
    bne s2, t1, .Lfail_write
    # The stack pointer must be unchanged across the system call.
    mv t1, sp
    li t2, {stack_top}
    bne t1, t2, .Lfail_write
    # write(2, message two, length two)
    li a7, 64
    li a0, 2
    li a1, {data_base} + {message_one_len}
    li a2, {message_two_len}
    ecall
    li t1, {message_two_len}
    bne a0, t1, .Lfail_write
    # A third call proves that the return path can be repeated.
    li a7, 64
    li a0, 1
    li a1, {data_base}
    li a2, {message_one_len}
    ecall
    li t1, {message_one_len}
    bne a0, t1, .Lfail_write
    li a7, 93
    li a0, 0
    ecall
.Lfail_write:
    li a7, 93
    li a0, 111
    ecall

.balign 4
.Lscenario_errors:
    # An unknown system call must report -ENOSYS.
    li a7, 1234
    li a0, 0
    ecall
    li t1, -38
    bne a0, t1, .Lfail_errors
    # An unknown descriptor must report -EBADF.
    li a7, 64
    li a0, 3
    li a1, {data_base}
    li a2, 4
    ecall
    li t1, -9
    bne a0, t1, .Lfail_errors
    # A null buffer must report -EFAULT.
    li a7, 64
    li a0, 1
    li a1, 0
    li a2, 4
    ecall
    li t1, -14
    bne a0, t1, .Lfail_errors
    # A kernel address must report -EFAULT.
    li a7, 64
    li a0, 1
    li a1, 0x80200000
    li a2, 4
    ecall
    li t1, -14
    bne a0, t1, .Lfail_errors
    # The first address above the user window must report -EFAULT.
    li a7, 64
    li a0, 1
    li a1, 0x40000000
    li a2, 4
    ecall
    li t1, -14
    bne a0, t1, .Lfail_errors
    # A buffer that crosses into an unmapped page must report -EFAULT.
    li a7, 64
    li a0, 1
    li a1, {data_base} + 4092
    li a2, 8
    ecall
    li t1, -14
    bne a0, t1, .Lfail_errors
    # A zero length write transfers nothing and succeeds.
    li a7, 64
    li a0, 1
    li a1, 0
    li a2, 0
    ecall
    bnez a0, .Lfail_errors
    # A valid write still works after the rejected ones.
    li a7, 64
    li a0, 1
    li a1, {data_base}
    li a2, {message_one_len}
    ecall
    li t1, {message_one_len}
    bne a0, t1, .Lfail_errors
    li a7, 93
    li a0, 0
    ecall
.Lfail_errors:
    li a7, 93
    li a0, 112
    ecall

.balign 4
.Lscenario_noexec:
    # Fetch from a user page without execute permission: instruction page fault.
    li t0, {noexec_page}
    jr t0
    # Unreachable: the fault must end the program.
    li a7, 93
    li a0, 113
    ecall

.balign 4
.Lscenario_readonly:
    # Store into a read-only user page: store page fault.
    li t0, {readonly_page}
    li t1, 0x41
    sb t1, 0(t0)
    li a7, 93
    li a0, 114
    ecall

.balign 4
.Lscenario_kernel_read:
    # Load from a kernel page: load page fault.
    li t0, 0x80200000
    ld t1, 0(t0)
    li a7, 93
    li a0, 115
    ecall

.balign 4
.Lscenario_kernel_write:
    # Store into a kernel page: store page fault.
    li t0, 0x80200000
    li t1, 0x41
    sd t1, 0(t0)
    li a7, 93
    li a0, 116
    ecall

.balign 4
.Lscenario_gpr_init:
    # Every general-purpose register except the argument register must be zero
    # when the program starts.
    bnez ra, .Lfail_gpr
    bnez gp, .Lfail_gpr
    bnez tp, .Lfail_gpr
    bnez t0, .Lfail_gpr
    bnez t1, .Lfail_gpr
    bnez t2, .Lfail_gpr
    bnez t3, .Lfail_gpr
    bnez t4, .Lfail_gpr
    bnez t5, .Lfail_gpr
    bnez t6, .Lfail_gpr
    bnez s0, .Lfail_gpr
    bnez s1, .Lfail_gpr
    bnez s2, .Lfail_gpr
    bnez s3, .Lfail_gpr
    bnez s4, .Lfail_gpr
    bnez s5, .Lfail_gpr
    bnez s6, .Lfail_gpr
    bnez s7, .Lfail_gpr
    bnez s8, .Lfail_gpr
    bnez s9, .Lfail_gpr
    bnez s10, .Lfail_gpr
    bnez s11, .Lfail_gpr
    bnez a1, .Lfail_gpr
    bnez a2, .Lfail_gpr
    bnez a3, .Lfail_gpr
    bnez a4, .Lfail_gpr
    bnez a5, .Lfail_gpr
    bnez a6, .Lfail_gpr
    bnez a7, .Lfail_gpr
    li a7, 93
    li a0, 0
    ecall
.Lfail_gpr:
    li a7, 93
    li a0, 117
    ecall

.balign 4
.Lscenario_invalid_sp:
    # Break the user stack pointer on purpose. The trap entry must still use
    # the trusted kernel trap stack, and the interrupted stack pointer must be
    # reported as the invalid value.
    li sp, 0
    li a7, 64
    li a0, 1
    li a1, {data_base}
    li a2, 4
    ecall
    li t1, 4
    bne a0, t1, .Lfail_sp
    li a7, 93
    li a0, 0
    ecall
.Lfail_sp:
    li a7, 93
    li a0, 118
    ecall

.balign 4
.Lscenario_uname:
    # uname(2) with a pointer that the program does not own must report
    # -EFAULT, and the call must not write anything.
    li a7, 160
    li a0, 0
    ecall
    li t1, -14
    bne a0, t1, .Lfail_uname
    # A kernel address must report -EFAULT.
    li a7, 160
    li a0, 0x80200000
    ecall
    li t1, -14
    bne a0, t1, .Lfail_uname
    # A structure that crosses into an unmapped page must report -EFAULT.
    li a7, 160
    li a0, {data_base} + 4092
    ecall
    li t1, -14
    bne a0, t1, .Lfail_uname
    # A structure in the writable user page is filled and the call succeeds.
    li a7, 160
    li a0, {data_base}
    ecall
    bnez a0, .Lfail_uname
    # The first field starts with the name of the kernel and is terminated.
    li t3, {data_base}
    lbu t1, 0(t3)
    li t2, {utsname_first_byte}
    bne t1, t2, .Lfail_uname
    lbu t1, {utsname_terminator_offset}(t3)
    bnez t1, .Lfail_uname
    li a7, 93
    li a0, 0
    ecall
.Lfail_uname:
    li a7, 93
    li a0, 119
    ecall

.balign 4
.Lscenario_brk:
    # brk(0) reports the current break, which is where the heap starts.
    li a7, 214
    li a0, 0
    ecall
    beqz a0, .Lfail_brk
    mv s0, a0                 # s0 = the start of the heap
    mv s1, a0                 # s1 = the current break
    # Growing by one page and 64 bytes reports the new break.
    li t1, 4160
    add t1, s0, t1
    li a7, 214
    mv a0, t1
    ecall
    bne a0, t1, .Lfail_brk
    mv s1, t1                 # s1 = the new break
    # The new pages must read as zero.
    lbu t1, 0(s0)
    bnez t1, .Lfail_brk
    li t3, 4095
    add t3, s0, t3
    lbu t1, 0(t3)
    bnez t1, .Lfail_brk
    # A write across the page boundary must be readable again.
    li t3, 4090
    add t3, s0, t3
    li t1, 0x5a
    sb t1, 0(t3)
    li t3, 4100
    add t3, s0, t3
    li t2, 0xa5
    sb t2, 0(t3)
    li t3, 4090
    add t3, s0, t3
    lbu t1, 0(t3)
    li t4, 0x5a
    bne t1, t4, .Lfail_brk
    li t3, 4100
    add t3, s0, t3
    lbu t1, 0(t3)
    li t4, 0xa5
    bne t1, t4, .Lfail_brk
    # A request below the start of the heap is refused: the break stands and
    # the content stays.
    li a7, 214
    li a0, 0x1000
    ecall
    bne a0, s1, .Lfail_brk
    # A request that reaches the page of the user stack is refused.
    li a7, 214
    li a0, 0x3ffff000
    ecall
    bne a0, s1, .Lfail_brk
    # A request that overflows the address space is refused.
    li a7, 214
    li a0, -1
    ecall
    bne a0, s1, .Lfail_brk
    # A request beyond the limit of the heap is refused.
    li a7, 214
    li t1, 0x5000000
    add t1, s0, t1
    mv a0, t1
    ecall
    bne a0, s1, .Lfail_brk
    # Every refusal left the content of the heap alone.
    li t3, 4100
    add t3, s0, t3
    lbu t1, 0(t3)
    li t4, 0xa5
    bne t1, t4, .Lfail_brk
    # Shrinking to the start of the heap and growing again works, and the
    # pages come back zeroed.
    li a7, 214
    mv a0, s0
    ecall
    bne a0, s0, .Lfail_brk
    li a7, 214
    li a0, 0
    ecall
    bne a0, s0, .Lfail_brk
    li t1, 4160
    add t1, s0, t1
    li a7, 214
    mv a0, t1
    ecall
    bne a0, t1, .Lfail_brk
    lbu t1, 0(s0)
    bnez t1, .Lfail_brk
    li t3, 4100
    add t3, s0, t3
    lbu t1, 0(t3)
    bnez t1, .Lfail_brk
    li a7, 93
    li a0, 0
    ecall
.Lfail_brk:
    li a7, 93
    li a0, 120
    ecall

.balign 4
.Lscenario_brk_fault:
    # Grow the heap, then shrink it again. The page that left the heap must be
    # gone, so the store below must fault.
    li a7, 214
    li a0, 0
    ecall
    mv s0, a0
    li t1, 4160
    add t1, s0, t1
    li a7, 214
    mv a0, t1
    ecall
    bne a0, t1, .Lfail_brk_fault
    li a7, 214
    mv a0, s0
    ecall
    bne a0, s0, .Lfail_brk_fault
    # The page is gone: the store must fault.
    li t1, 0x41
    sb t1, 0(s0)
    # Unreachable: the fault must end the program.
    li a7, 93
    li a0, 121
    ecall
.Lfail_brk_fault:
    li a7, 93
    li a0, 122
    ecall

.balign 4
.Lscenario_brk_budget:
    # The space may take only two frames, so the second growth fails after it
    # has taken one page. The kernel must roll the attempt back.
    li a7, 214
    li a0, 0
    ecall
    mv s0, a0                 # s0 = the start of the heap
    li t1, 4160
    add t1, s0, t1
    li a7, 214
    mv a0, t1
    ecall
    bne a0, t1, .Lfail_brk_budget
    mv s1, t1                 # s1 = the break after the first growth
    # The content of the heap must survive the failing growth.
    li t1, 0x5a
    sb t1, 0(s0)
    # The second growth needs two new pages, but only one frame is left: the
    # kernel maps the first page of the attempt and then rolls it back.
    li t1, 12480
    add t1, s0, t1
    li a7, 214
    mv a0, t1
    ecall
    bne a0, s1, .Lfail_brk_budget
    # The same request twice more must behave the same way.
    li t1, 12480
    add t1, s0, t1
    li a7, 214
    mv a0, t1
    ecall
    bne a0, s1, .Lfail_brk_budget
    li t1, 12480
    add t1, s0, t1
    li a7, 214
    mv a0, t1
    ecall
    bne a0, s1, .Lfail_brk_budget
    # The break is the old one and the content is still there.
    li a7, 214
    li a0, 0
    ecall
    bne a0, s1, .Lfail_brk_budget
    lbu t1, 0(s0)
    li t3, 0x5a
    bne t1, t3, .Lfail_brk_budget
    # The page of the rolled back attempt does not exist: the load must fault.
    li t3, 8192
    add t3, s0, t3
    lbu t1, 0(t3)
    # Unreachable: the fault must end the program.
    li a7, 93
    li a0, 123
    ecall
.Lfail_brk_budget:
    li a7, 93
    li a0, 124
    ecall

.balign 4
.Lscenario_time:
    # gettimeofday(2) with a writable structure must succeed.
    li a7, 169
    li a0, {data_base}
    li a1, 0
    ecall
    bnez a0, .Lfail_time
    # A null pointer is accepted by the raw convention of Linux.
    li a7, 169
    li a0, 0
    li a1, 0
    ecall
    bnez a0, .Lfail_time
    # A kernel address must report -EFAULT.
    li a7, 169
    li a0, 0x80200000
    li a1, 0
    ecall
    li t1, -14
    bne a0, t1, .Lfail_time
    # A structure that crosses into an unmapped page must report -EFAULT.
    li a7, 169
    li a0, {data_base} + 4092
    li a1, 0
    ecall
    li t1, -14
    bne a0, t1, .Lfail_time
    # The clock must advance: read the time, wait, and read it again.
    li a7, 169
    li a0, {data_base}
    li a1, 0
    ecall
    bnez a0, .Lfail_time
    li t4, {data_base}
    ld s0, 0(t4)
    ld s1, 8(t4)
    li t1, 4000000
.Lwait_time:
    addi t1, t1, -1
    bnez t1, .Lwait_time
    li a7, 169
    li a0, {data_base}
    li a1, 0
    ecall
    bnez a0, .Lfail_time
    li t4, {data_base}
    ld t2, 0(t4)
    ld t3, 8(t4)
    # The seconds must not go backwards.
    blt t2, s0, .Lfail_time
    # The time must have advanced: the seconds are larger, or the seconds are
    # the same and the microseconds are larger.
    bgt t2, s0, .Ltime_advanced
    bne t2, s0, .Lfail_time
    bleu t3, s1, .Lfail_time
.Ltime_advanced:
    li a7, 93
    li a0, 0
    ecall
.Lfail_time:
    li a7, 93
    li a0, 125
    ecall

.balign 4
.Lscenario_nanosleep:
    # The request of the sleep call is a timespec in the data page: the
    # seconds at the first address, the nanoseconds at the second one.
    li t4, {data_base}
    sd zero, 0(t4)
    sd zero, 8(t4)
    # Read the time before the sleep and keep it: the registers that survive
    # a system call are the saved ones.
    li a7, 169
    mv a0, t4
    li a1, 0
    ecall
    bnez a0, .Lfail_nanosleep
    li t4, {data_base}
    ld s0, 0(t4)
    ld s1, 8(t4)
    # Sleep for one millisecond. The seconds of the request are written
    # again, because the reading of the time stands in the same place.
    sd zero, 0(t4)
    li t5, 1000000
    sd t5, 8(t4)
    li a7, 101
    mv a0, t4
    li a1, 0
    ecall
    bnez a0, .Lfail_nanosleep
    # Read the time after the sleep.
    li a7, 169
    li a0, {data_base}
    li a1, 0
    ecall
    bnez a0, .Lfail_nanosleep
    li t4, {data_base}
    # The difference of the seconds and of the microseconds.
    ld t5, 0(t4)
    sub t5, t5, s0
    ld t6, 8(t4)
    sub t6, t6, s1
    # The threshold is a thousand microseconds.
    li s2, 1000
    # The difference is compared with the base integer instructions only, so
    # that this probe does not depend on the multiplication feature of this
    # assembly block. The cause of the earlier build error of a
    # multiplication here is not known yet. A negative difference
    # of the seconds fails, a difference of zero compares the microseconds,
    # a difference of one adds a second of microseconds to them, and two
    # seconds are always enough.
    blt t5, zero, .Lfail_nanosleep
    beq t5, zero, .Lmillisecond_same_second
    li t3, 2
    bge t5, t3, .Lmillisecond_ok
    li t3, 1000000
    add t6, t6, t3
    blt t6, s2, .Lfail_nanosleep
    j .Lmillisecond_ok
.Lmillisecond_same_second:
    blt t6, s2, .Lfail_nanosleep
.Lmillisecond_ok:
    # The time after the first wait is the baseline of the second one.
    ld s0, 0(t4)
    ld s1, 8(t4)
    # Sleep for one second, the duration of the official test. The seconds
    # of the request carry the second, because a billion nanoseconds are a
    # whole second and not a part of one.
    li t5, 1
    sd t5, 0(t4)
    sd zero, 8(t4)
    li a7, 101
    mv a0, t4
    li a1, 0
    ecall
    bnez a0, .Lfail_nanosleep
    # Read the time after the second wait.
    li a7, 169
    li a0, {data_base}
    li a1, 0
    ecall
    bnez a0, .Lfail_nanosleep
    li t4, {data_base}
    ld t5, 0(t4)
    sub t5, t5, s0
    ld t6, 8(t4)
    sub t6, t6, s1
    # The threshold is a million microseconds.
    li s2, 1000000
    blt t5, zero, .Lfail_nanosleep
    beq t5, zero, .Lsecond_same_second
    li t3, 2
    bge t5, t3, .Lsecond_ok
    li t3, 1000000
    add t6, t6, t3
    blt t6, s2, .Lfail_nanosleep
    j .Lsecond_ok
.Lsecond_same_second:
    blt t6, s2, .Lfail_nanosleep
.Lsecond_ok:
    # A duration of zero returns at once.
    li t4, {data_base}
    sd zero, 0(t4)
    sd zero, 8(t4)
    li a7, 101
    mv a0, t4
    li a1, 0
    ecall
    bnez a0, .Lfail_nanosleep
    # A negative number of seconds is not a duration.
    li t4, {data_base}
    li t5, -1
    sd t5, 0(t4)
    sd zero, 8(t4)
    li a7, 101
    mv a0, t4
    li a1, 0
    ecall
    li t1, -22
    bne a0, t1, .Lfail_nanosleep
    # A negative number of nanoseconds is not a duration.
    li t4, {data_base}
    sd zero, 0(t4)
    li t5, -1
    sd t5, 8(t4)
    li a7, 101
    mv a0, t4
    li a1, 0
    ecall
    li t1, -22
    bne a0, t1, .Lfail_nanosleep
    # A billion nanoseconds are a whole second, not a part of one.
    li t4, {data_base}
    sd zero, 0(t4)
    li t5, 1000000000
    sd t5, 8(t4)
    li a7, 101
    mv a0, t4
    li a1, 0
    ecall
    li t1, -22
    bne a0, t1, .Lfail_nanosleep
    # A request that points into the kernel is refused.
    li a7, 101
    li a0, 0x80200000
    li a1, 0
    ecall
    li t1, -14
    bne a0, t1, .Lfail_nanosleep
    # A request that crosses into an unmapped page is refused.
    li a7, 101
    li a0, {data_base} + 4092
    li a1, 0
    ecall
    li t1, -14
    bne a0, t1, .Lfail_nanosleep
    li a7, 93
    li a0, 0
    ecall
.Lfail_nanosleep:
    li a7, 93
    li a0, 126
    ecall

.balign 4
.globl riscv64_user_probe_end
riscv64_user_probe_end:
