# QEMU LA464, 48-bit VA, four 9-bit directory/PTE indices and 4 KiB tables.
# TLB refill enters DA=1, PG=0, IE=0 on TLBRENTRY. It must never touch $sp
# because user mode (PLV3) may trigger a refill with an untrusted or zero $sp.
#
# Uses hardware PWCL/PWCH page-walk instructions (`lddir`/`ldpte`) so the hot
# path needs only `$t0` (saved in `TLBRSAVE 0x8b`) with zero RAM scratch spills
# in contest builds (13 instructions total):
# - Directory pointers store raw 4 KiB-aligned physical addresses (0 = empty).
# - Level 0 4 KiB kernel (`!user`) leaves encode `G=0x40` directly in the PTE.
# - Level 1 2 MiB kernel blocks encode `H=0x40` + `HG=0x1000`, which `ldpte`
#   expands into two 1 MiB halves (`PS=20`, `G=1`) automatically.
.section .text.tlb_refill, "ax"
.balign 4096
.globl loongarch64_tlb_refill
.type loongarch64_tlb_refill, @function
loongarch64_tlb_refill:
    csrwr $t0, 0x8b
.if {count_refills}
    la.local $t0, LOONGARCH64_REFILL_SCRATCH
    st.d $t1, $t0, 0
    st.d $t2, $t0, 8
    la.local $t1, loongarch64_refill_count
    ld.d $t2, $t1, 0
    addi.d $t2, $t2, 1
    st.d $t2, $t1, 0
    ld.d $t1, $t0, 0
    ld.d $t2, $t0, 8
.endif
    csrrd $t0, 0x1b
    lddir $t0, $t0, 3
    beqz $t0, .Lrefill_missing
    lddir $t0, $t0, 2
    beqz $t0, .Lrefill_missing
    lddir $t0, $t0, 1
    beqz $t0, .Lrefill_missing
    ldpte $t0, 0
    ldpte $t0, 1
    tlbfill
    csrrd $t0, 0x8b
    ertn
.Lrefill_missing:
    # Install a 4 KiB matching invalid pair, then retry: hardware raises
    # PIL/PIS/PIF through EENTRY. Preserve TLBREHI.VPPN while resetting PS=12
    # in case the previous refill installed a 2 MiB huge page (PS=20).
    csrwr $zero, 0x8c
    csrwr $zero, 0x8d
    csrrd $t0, 0x8e
    bstrins.d $t0, $zero, 5, 0
    ori $t0, $t0, 12
    csrwr $t0, 0x8e
    tlbfill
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
