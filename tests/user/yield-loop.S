# Continually yield rather than spin. The enclosing execution deadline must
# survive every owned-context handoff and eventually terminate this program.
.section .text
.globl _start
_start:
    li a7, 124
    ecall
    j _start
