.section .text.paging_probes, "ax"
.balign 4
.globl riscv64_paging_load
riscv64_paging_load:
.globl riscv64_paging_load_pc
riscv64_paging_load_pc:
    ld t0, 0(a0)
    tail paging_probe_returned
.globl riscv64_paging_store
riscv64_paging_store:
.globl riscv64_paging_store_pc
riscv64_paging_store_pc:
    sd zero, 0(a0)
    tail paging_probe_returned
.globl riscv64_paging_execute
riscv64_paging_execute:
    jalr ra, a0, 0
    tail paging_probe_returned
