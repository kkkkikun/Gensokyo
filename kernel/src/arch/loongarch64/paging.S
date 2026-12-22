# QEMU LA464, 48-bit VA, four 9-bit directory/PTE indices and 4 KiB tables.
# TLB refill enters DA=1, PG=0, IE=0 on TLBRENTRY. It must never touch $sp
# because user mode (PLV3) may trigger a refill with an untrusted or zero $sp.
# Save $t0 in TLBRSAVE (0x8b) and spill only $t1..$t3 into static physical
# scratch (avoiding CSR.SAVE1..3 helper overhead in QEMU TCG); the cold 2 MiB
# kernel block path spills $t4..$t5 into the remaining scratch slots.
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
.if {count_refills}
    la.local $t1, loongarch64_refill_count
    ld.d $t2, $t1, 0
    addi.d $t2, $t2, 1
    st.d $t2, $t1, 0
.endif
    csrrd $t0, 0x89
    csrrd $t1, 0x1b
    bstrpick.d $t2, $t0, 47, 39
    slli.d $t2, $t2, 3
    add.d $t1, $t1, $t2
    ld.d $t1, $t1, 0
    andi $t2, $t1, 1
    beqz $t2, .Lrefill_missing
    bstrins.d $t1, $zero, 11, 0
    bstrpick.d $t2, $t0, 38, 30
    slli.d $t2, $t2, 3
    add.d $t1, $t1, $t2
    ld.d $t1, $t1, 0
    andi $t2, $t1, 1
    beqz $t2, .Lrefill_missing
    bstrins.d $t1, $zero, 11, 0
    bstrpick.d $t2, $t0, 29, 21
    slli.d $t2, $t2, 3
    add.d $t3, $t1, $t2
    ld.d $t1, $t3, 0
    andi $t2, $t1, 1
    beqz $t2, .Lrefill_missing
    andi $t2, $t1, 0x80
    bnez $t2, .Lrefill_block
    bstrins.d $t1, $zero, 11, 0
    bstrpick.d $t2, $t0, 20, 13
    slli.d $t2, $t2, 4
    add.d $t1, $t1, $t2
    ld.d $t2, $t1, 0
    ld.d $t3, $t1, 8
    # Fast user-page exit: user leaves carry PLV=3 (bits 3:2 != 0), skipping the
    # kernel Global (G=0x40) buddy check in 2 instructions.
    andi $t1, $t2, 0x0c
    bnez $t1, .Lrefill_install_4k
    andi $t1, $t2, 1
    beqz $t1, .Lrefill_install_4k
    andi $t1, $t3, 0x0d
    addi.d $t1, $t1, -1
    bnez $t1, .Lrefill_install_4k
    ori $t2, $t2, 0x40
    ori $t3, $t3, 0x40
    b .Lrefill_install_4k
.Lrefill_block:
    # Cold path: 2 MiB kernel huge-page buddy check spills $t4..$t5 to scratch.
    la.local $t2, LOONGARCH64_REFILL_SCRATCH
    st.d $t4, $t2, 24
    st.d $t5, $t2, 32
    bstrins.d $t3, $zero, 3, 3
    ld.d $t4, $t3, 8
    ld.d $t3, $t3, 0
    li.d $t5, 0x8d
    and $t2, $t3, $t5
    addi.d $t2, $t2, -0x81
    bnez $t2, .Lrefill_block_4k
    and $t2, $t4, $t5
    addi.d $t2, $t2, -0x81
    bnez $t2, .Lrefill_block_4k
    li.d $t2, 0x80
    andn $t3, $t3, $t2
    andn $t4, $t4, $t2
    ori $t3, $t3, 0x40
    ori $t4, $t4, 0x40
    csrwr $t3, 0x8c
    csrwr $t4, 0x8d
    csrrd $t1, 0x8e
    bstrins.d $t1, $zero, 21, 13
    li.d $t2, 21
    bstrins.d $t1, $t2, 5, 0
    csrwr $t1, 0x8e
    tlbfill
    # Restore TLBREHI.PS = 12 (4 KiB) immediately after the rare 2 MiB MTLB
    # fill so every hot 4 KiB refill enters with PS = 12 intact.
    li.d $t2, 12
    csrwr $t2, 0x8e
    la.local $t2, LOONGARCH64_REFILL_SCRATCH
    ld.d $t4, $t2, 24
    ld.d $t5, $t2, 32
    b .Lrefill_done
.Lrefill_block_4k:
    # Edge fallback: restore $t4..$t5 and fill a single 2 MiB software leaf as
    # a 4 KiB TLB pair so adjacent blocks with different attributes never alias.
    la.local $t2, LOONGARCH64_REFILL_SCRATCH
    ld.d $t4, $t2, 24
    ld.d $t5, $t2, 32
    li.d $t2, 0x80
    andn $t1, $t1, $t2
    andi $t2, $t1, 0x0c
    bnez $t2, 1f
    ori $t1, $t1, 0x40
1:
    li.d $t2, 0x1fe000
    and $t2, $t0, $t2
    add.d $t2, $t1, $t2
    li.d $t3, 4096
    add.d $t3, $t2, $t3
    b .Lrefill_install_4k
.Lrefill_missing:
    # Install a matching invalid pair, then retry: hardware raises PIL/PIS/PIF
    # through EENTRY. Do not fabricate an exception code in software.
    move $t2, $zero
    move $t3, $zero
.Lrefill_install_4k:
    # Invariant: `activate()` initializes CSR_TLBREHI.PS (0x8e[5:0]) = 12, and
    # `.Lrefill_block` restores PS = 12 immediately after installing a 2 MiB
    # entry. Hardware only updates TLBREHI.VPPN on TLB refill exceptions.
    csrwr $t2, 0x8c
    csrwr $t3, 0x8d
    tlbfill
.Lrefill_done:
    la.local $t0, LOONGARCH64_REFILL_SCRATCH
    ld.d $t1, $t0, 0
    ld.d $t2, $t0, 8
    ld.d $t3, $t0, 16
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
