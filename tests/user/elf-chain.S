# Original PIC main/interpreter pair. The interpreter verifies the kernel's
# auxiliary entry contract and transfers to AT_ENTRY without a kernel shortcut.
.section .text
.global _start
_start:
    mv s0, sp
    andi t0, sp, 15
    bnez t0, failed
    ld t0, 0(sp)
    li t1, 1
    bne t0, t1, failed
    ld s4, 8(sp)
    lbu t0, 0(s4)
    li t1, 47
    bne t0, t1, failed
    ld t0, 16(sp)
    bnez t0, failed
    ld t0, 24(sp)
    bnez t0, failed
    addi t0, sp, 32
    li s1, 0
    li s2, 0
    li s3, 0
    li s5, 0
    li s6, 0
    li s7, 0
    li s8, 0
    li t3, 64
scan:
    ld t1, 0(t0)
    ld t2, 8(t0)
    beqz t1, scanned
    li t4, 3
    bne t1, t4, no_phdr
    mv s1, t2
no_phdr:
    li t4, 9
    bne t1, t4, no_entry
    mv s2, t2
no_entry:
    li t4, 7
    bne t1, t4, no_base
    mv s3, t2
no_base:
    li t4, 4
    bne t1, t4, no_phent
    li t4, 56
    bne t2, t4, failed
    li s5, 1
no_phent:
    li t4, 5
    bne t1, t4, no_phnum
    mv s6, t2
no_phnum:
    li t4, 6
    bne t1, t4, no_page
    li t4, 4096
    bne t2, t4, failed
    li s7, 1
no_page:
    li t4, 25
    bne t1, t4, no_random
    mv s8, t2
no_random:
    li t4, 31
    bne t1, t4, no_execfn
    bne t2, s4, failed
no_execfn:
    addi t0, t0, 16
    addi t3, t3, -1
    bnez t3, scan
    j failed
scanned:
    beqz s8, failed
    addi t4, t0, 16
    bltu s8, t4, failed
    addi t4, s8, 16
    bltu s4, t4, failed
    mv t4, s8
    li t5, 16
read_random:
    lbu t6, 0(t4)
    addi t4, t4, 1
    addi t5, t5, -1
    bnez t5, read_random
    beqz s1, failed
    beqz s2, failed
    beqz s3, failed
    beqz s5, failed
    beqz s6, failed
    beqz s7, failed
    lw t0, 0(s3)
    li t1, 0x464c457f
    bne t0, t1, failed
    # Find the main's PT_PHDR and derive its real bias from AT_PHDR. Then
    # check the original ELF entry + bias is precisely the supplied AT_ENTRY.
    mv t0, s1
    mv t3, s6
find_phdr:
    lw t1, 0(t0)
    li t2, 6
    beq t1, t2, found_phdr
    addi t0, t0, 56
    addi t3, t3, -1
    bnez t3, find_phdr
    j failed
found_phdr:
    ld t1, 16(t0)
    sub t2, s1, t1
    lw t0, 0(t2)
    li t1, 0x464c457f
    bne t0, t1, failed
    ld t0, 24(t2)
    add t0, t0, t2
    bne t0, s2, failed
.ifdef MAIN
    li a0, 1
    li a1, 1
    li a2, 0
    li a7, 66
    ecall
    bnez a0, failed
    li a0, 1
    li a1, 1
    li a2, 1025
    li a7, 66
    ecall
    li t0, -22
    bne a0, t0, failed
    li a0, 1
    li a1, 1
    li a2, 1
    li a7, 66
    ecall
    li t0, -14
    bne a0, t0, failed
    # A complete first vector must survive a fault in a later data buffer.
    lla t0, prefix_message
    sd t0, -32(sp)
    li t0, 17
    sd t0, -24(sp)
    li t0, 1
    sd t0, -16(sp)
    sd t0, -8(sp)
    li a0, 1
    addi a1, sp, -32
    li a2, 2
    li a7, 66
    ecall
    li t0, 17
    bne a0, t0, failed
    # Exercise vectored output with one real vector and one empty NULL vector.
    lla t0, main_message
    sd t0, -32(sp)
    li t0, 19
    sd t0, -24(sp)
    sd zero, -16(sp)
    sd zero, -8(sp)
    li a0, 1
    addi a1, sp, -32
    li a2, 2
    li a7, 66
    ecall
    li a0, 0
    li a7, 94
    ecall
.else
    li a0, 1
    lla a1, interpreter_message
    li a2, 26
    li a7, 64
    ecall
    mv sp, s0
    li a0, 0
    jr s2
.endif
failed:
    li a0, 1
    lla a1, failure_message
    li a2, 20
    li a7, 64
    ecall
    li a0, 99
    li a7, 93
    ecall
1:  j 1b
.section .rodata
main_message:
    .ascii "CHAIN MAIN REACHED\n"
.if (. - main_message) != 19
    .error "main length"
.endif
prefix_message:
    .ascii "CHAIN IOV-PREFIX\n"
.if (. - prefix_message) != 17
    .error "prefix length"
.endif
interpreter_message:
    .ascii "CHAIN INTERPRETER ENTERED\n"
.if (. - interpreter_message) != 26
    .error "interpreter length"
.endif
failure_message:
    .ascii "CHAIN STARTUP FAIL!\n"
.if (. - failure_message) != 20
    .error "failure length"
.endif
