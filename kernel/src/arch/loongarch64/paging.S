# QEMU LA464, 48-bit VA, four 9-bit directory/PTE indices and 4 KiB tables.
# TLB refill enters DA=1, PG=0, IE=0 on TLBRENTRY. It must never touch $sp
# because user mode (PLV3) may trigger a refill with an untrusted or zero $sp.
# Save $t0 in TLBRSAVE (0x8b) and spill $t1..$t5 into static physical scratch.
.section .text.tlb_refill, "ax"
.balign 4096
.globl loongarch64_tlb_refill
.type loongarch64_tlb_refill, @function
loongarch64_tlb_refill:
    csrwr $t0, 0x8b
    la.local $t0, LOONGARCH64_REFILL_SCRATCH
    st.d $t1, $t0, 0
    st.d $t2, $t0, 8
    st.d $t3, $t0, 16
    st.d $t4, $t0, 24
    st.d $t5, $t0, 32
    la.local $t1, loongarch64_refill_count
    ld.d $t2, $t1, 0
    addi.d $t2, $t2, 1
    st.d $t2, $t1, 0
    csrrd $t0, 0x89
    csrrd $t1, 0x1b
    li.d $t5, 0x0000fffffffff000
    bstrpick.d $t2, $t0, 47, 39
    slli.d $t2, $t2, 3
    add.d $t1, $t1, $t2
    ld.d $t1, $t1, 0
    andi $t2, $t1, 1
    beqz $t2, .Lrefill_missing
    and $t1, $t1, $t5
    bstrpick.d $t2, $t0, 38, 30
    slli.d $t2, $t2, 3
    add.d $t1, $t1, $t2
    ld.d $t1, $t1, 0
    andi $t2, $t1, 1
    beqz $t2, .Lrefill_missing
    and $t1, $t1, $t5
    bstrpick.d $t2, $t0, 29, 21
    slli.d $t2, $t2, 3
    add.d $t1, $t1, $t2
    ld.d $t1, $t1, 0
    andi $t2, $t1, 1
    beqz $t2, .Lrefill_missing
    andi $t2, $t1, 0x80
    bnez $t2, .Lrefill_block
    and $t1, $t1, $t5
    bstrpick.d $t2, $t0, 20, 13
    slli.d $t2, $t2, 4
    add.d $t1, $t1, $t2
    ld.d $t3, $t1, 0
    ld.d $t4, $t1, 8
    b .Lrefill_install
.Lrefill_block:
    # A 2 MiB software leaf is filled as a 4 KiB TLB pair. This also handles
    # adjacent blocks with different sizes/permissions without aliasing them.
    li.d $t2, 0x80
    andn $t1, $t1, $t2
    li.d $t2, 0x1fe000
    and $t2, $t0, $t2
    add.d $t3, $t1, $t2
    li.d $t2, 4096
    add.d $t4, $t3, $t2
    b .Lrefill_install
.Lrefill_missing:
    # Install a matching invalid pair, then retry: hardware raises PIL/PIS/PIF
    # through EENTRY. Do not fabricate an exception code in software.
    move $t3, $zero
    move $t4, $zero
.Lrefill_install:
    csrwr $t3, 0x8c
    csrwr $t4, 0x8d
    csrrd $t1, 0x8e
    li.d $t2, 12
    bstrins.d $t1, $t2, 5, 0
    csrwr $t1, 0x8e
    tlbfill
    la.local $t0, LOONGARCH64_REFILL_SCRATCH
    ld.d $t1, $t0, 0
    ld.d $t2, $t0, 8
    ld.d $t3, $t0, 16
    ld.d $t4, $t0, 24
    ld.d $t5, $t0, 32
    csrrd $t0, 0x8b
    ertn

.section .text.paging_probes, "ax"
.balign 4
.globl loongarch64_paging_load
loongarch64_paging_load:
.globl loongarch64_paging_load_pc
loongarch64_paging_load_pc:
    ld.d $t0, $a0, 0
    b paging_probe_returned
.globl loongarch64_paging_store
loongarch64_paging_store:
.globl loongarch64_paging_store_pc
loongarch64_paging_store_pc:
    st.d $zero, $a0, 0
    b paging_probe_returned
.globl loongarch64_paging_execute
loongarch64_paging_execute:
    jirl $ra, $a0, 0
    b paging_probe_returned
