# Original directed probe: the root exits, its orphan spins without ecall.
# The outer case deadline must terminate the remaining family on the kernel
# stack and release its memory before the next independent ELF is started.
.section .text.entry
.globl _start
_start:
    li a7, 173
    ecall
    mv s0, a0 # Real supervisor inherited by the orphan after root exit.
    blez s0, failed
    li a0, 17
    li a1, 0
    li a2, 0
    li a3, 0
    li a4, 0
    li a7, 220
    ecall
    beqz a0, child
    bltz a0, failed
    li a0, 0
    j finish
failed:
    li a0, 99
finish:
    li a7, 93
    ecall
child:
    # The child runs first. Yield to let the root actually exit before checking
    # orphanhood; merely spinning here would test a family with a live parent.
    li a7, 124
    ecall
    li a7, 173
    ecall
    bne a0, s0, failed
    li a0, 1
    la a1, orphan_marker
    li a2, 24
    li a7, 64
    ecall
spin:
    j spin
.section .rodata
orphan_marker:
    .ascii "PROCESS-ORPHAN-VERIFIED\n"
.if (. - orphan_marker) != 24
    .error "orphan marker length changed"
.endif
