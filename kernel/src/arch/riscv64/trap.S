# SMP: trusted stack top = sp + frame_size. Never index by user tp.
# RISC-V 64 unified S-mode trap entry (`stvec` Direct mode) and pure-assembly
# express syscall lanes.
#
# Layout invariants: `TrapFrame` field offsets and `ExpressAsmCtx` / `ClockAsmCtx` /
# `StatAsmCtx` / `SelectAsmCtx` offsets are injected from Rust `offset_of!` /
# `size_of!` at compile time. Kernel code executes with `sscratch == 0` and
# `sstatus.FS == Off`; user traps swap `sp` with `sscratch` onto the private
# kernel trap stack, saving 9 caller-saved scratch registers first for express
# lanes before falling back to full 32-GPR frame save when required.
.section .text.trap, "ax"
.balign 4096
.globl riscv64_trap_entry
.type riscv64_trap_entry, @function
riscv64_trap_entry:
    # Contract: sscratch is zero while the CPU runs in supervisor mode, and
    # holds the top of the private kernel trap stack while the CPU runs in
    # user mode. The swap below either restores the supervisor stack pointer
    # or moves to the trusted trap stack. No general purpose register is
    # touched before the frame is saved, so the interrupted values survive.
    csrrw sp, sscratch, sp
    beqz sp, .Lsupervisor_stack
    # User mode: allocate TrapFrame on the private trap stack and save ONLY 9
    # scratch registers (t0..t6, a5, a6) first so the pure-assembly express lane
    # for hot regular RAM-file syscalls (`lseek`, single-page aligned `read`/
    # `pread64`/`write`/`pwrite64`) completes with zero callee-saved spills,
    # zero Rust calls, and zero `gp`/`tp`/`sscratch` reload overhead.
    # Kernel code compiles integer-only (`riscv64imac`), so hardware sstatus.FS
    # stays untouched across fast/normal RESUME traps (zero CSR writes / TCG TB exits).
    addi sp, sp, -{frame_size}
    sd t0, 5*8(sp)
    sd t1, 6*8(sp)
    sd t2, 7*8(sp)
    sd a5, 15*8(sp)
    sd a6, 16*8(sp)
    sd t3, 28*8(sp)
    sd t4, 29*8(sp)
    sd t5, 30*8(sp)
    sd t6, 31*8(sp)
    # Check syscall nr in 62..=70 FIRST (3 ALU insns, zero CSR read); outside
    # 62..=70 check identity syscalls (172/173/178) in 3 more ALU insns before
    # jumping to `.Luser_full_from_scratch` without a redundant `scause` read.
    addi t1, a7, -62
    li t2, 8
    bgtu t1, t2, .Lcheck_id_sys
    csrr t0, scause
    li t1, 8
    bne t0, t1, .Luser_full_from_scratch
    # Syscall nr in 62..=70: try pure-assembly express lane when armed.
    # Budget decrement (`budget_step >= 1` / `pipe_w_cost >= 1`) strictly bounds
    # every pure-asm return before a full-trap watchdog check; Rust fallbacks
    # check `watchdog::has_fatal_alarm()` directly.
    la t6, EXPRESS_ASM_CTX
    lbu t1, {ctx_enabled}(t6)
    beqz t1, .Lexpress_rust_from_scratch
    # Enforce per-slice fairness budget before mutating state.
    ld t1, {ctx_budget}(t6)
    ld t2, {ctx_budget_step}(t6)
    bleu t1, t2, .Luser_full_from_scratch
    # Match 32-bit sign-extended fd against hot cached regular RAM-file fd.
    sext.w t3, a0
    ld t4, {ctx_cached_fd}(t6)
    bne t3, t4, .Lasm_fd_miss
    # Direct ordered dispatch (zero indirect jump table / TB exit).
    li t0, 63
    beq a7, t0, .Lasm_read
    li t0, 64
    beq a7, t0, .Lasm_write
    li t0, 62
    beq a7, t0, .Lasm_lseek
    li t0, 66
    beq a7, t0, .Lasm_writev
    li t0, 65
    beq a7, t0, .Lasm_readv
    li t0, 67
    beq a7, t0, .Lasm_pread
    li t0, 68
    beq a7, t0, .Lasm_pwrite
    j .Lexpress_rust_from_scratch

.Lasm_lseek:
    # lseek(fd, offset=a1, whence=a2): handle SEEK_SET(0) and SEEK_CUR(1) inline.
    sext.w t3, a2
    beqz t3, .Lasm_lseek_set
    li t4, 1
    bne t3, t4, .Lexpress_rust_from_scratch
    ld t4, {ctx_desc_offset_ptr}(t6)
    ld t3, 0(t4)
    bltz t3, .Lexpress_rust_from_scratch
    # For cur in [0, i64::MAX] and any i64 off, `next < 0` iff signed overflow or < 0.
    add t0, t3, a1
    bltz t0, .Lexpress_rust_from_scratch
    sd t0, 0(t4)
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    mv a0, t0
    j .Lasm_express_done
.Lasm_lseek_set:
    bltz a1, .Lexpress_rust_from_scratch
    ld t4, {ctx_desc_offset_ptr}(t6)
    sd a1, 0(t4)
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    mv a0, a1
    j .Lasm_express_done

.Lasm_pread:
    mv t3, a3
    bltz t3, .Lexpress_rust_from_scratch
    j .Lasm_read_common
.Lasm_read:
    ld t4, {ctx_desc_offset_ptr}(t6)
    ld t3, 0(t4)
.Lasm_read_common:
    # Require readable fd (flags & 3 != O_WRONLY), non-zero 128B-multiple count,
    # 8B-aligned single-page user & file range wholly within current file_len.
    lwu t0, {ctx_flags}(t6)
    andi t0, t0, 3
    li t4, 1
    beq t0, t4, .Lexpress_rust_from_scratch
    beqz a2, .Lexpress_rust_from_scratch
    andi t0, a2, 127
    bnez t0, .Lexpress_rust_from_scratch
    add t4, t3, a2
    bltu t4, t3, .Lexpress_rust_from_scratch
    ld t5, {ctx_file_len_ptr}(t6)
    ld t5, 0(t5)
    bgtu t4, t5, .Lexpress_rust_from_scratch
    or t5, a1, t3
    andi t5, t5, 7
    bnez t5, .Lexpress_rust_from_scratch
    slli t5, a1, 52
    srli t5, t5, 52
    add a5, t5, a2
    li a6, 4096
    bgtu a5, a6, .Lexpress_rust_from_scratch
    slli a5, t3, 52
    srli a5, a5, 52
    add t0, a5, a2
    bgtu t0, a6, .Lexpress_rust_from_scratch
    sub t0, a1, t5
    ld a6, {ctx_user_va_page}(t6)
    bne t0, a6, 3f
    ld a6, {ctx_user_pa_rw}(t6)
    j 4f
3:
    ld a6, {ctx_user2_va_page}(t6)
    bne t0, a6, .Lexpress_rust_from_scratch
    ld a6, {ctx_user2_pa_rw}(t6)
4:
    andi t0, a6, 1
    beqz t0, .Lexpress_rust_from_scratch
    # Committed read hit: charge budget, advance fd offset if `read`, copy inline.
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    li t0, 63
    bne a7, t0, 1f
    ld t1, {ctx_desc_offset_ptr}(t6)
    sd t4, 0(t1)
1:
    addi a6, a6, -1
    add t4, a6, t5
    srli t0, t3, 12
    slli t0, t0, 3
    ld t1, {ctx_file_ptrs}(t6)
    add t1, t1, t0
    ld t1, 0(t1)
    add t3, t1, a5
    mv a5, a2
    j .Lasm_copy_aligned_128

.Lasm_pwrite:
    mv t3, a3
    bltz t3, .Lexpress_rust_from_scratch
    j .Lasm_write_common
.Lasm_write:
    ld t4, {ctx_desc_offset_ptr}(t6)
    ld t3, 0(t4)
.Lasm_write_common:
    # Require writable non-O_APPEND fd, mtime already synced for this slice,
    # non-zero 128B-multiple 8B-aligned single-page overwrite or in-page append.
    lwu t0, {ctx_flags}(t6)
    andi t4, t0, 3
    beqz t4, .Lexpress_rust_from_scratch
    andi t4, t0, 0x400
    bnez t4, .Lexpress_rust_from_scratch
    lbu t0, {ctx_mtime_synced}(t6)
    beqz t0, .Lexpress_rust_from_scratch
    beqz a2, .Lexpress_rust_from_scratch
    add t4, t3, a2
    bltu t4, t3, .Lexpress_rust_from_scratch
    bltz t4, .Lexpress_rust_from_scratch
    ld t5, {ctx_fsize_limit}(t6)
    bgtu t4, t5, .Lexpress_rust_from_scratch
    andi t0, a2, 127
    bnez t0, .Lasm_write_cap_miss
    or t5, a1, t3
    andi t5, t5, 7
    bnez t5, .Lasm_write_cap_miss
    slli t5, a1, 52
    srli t5, t5, 52
    add a5, t5, a2
    li a6, 4096
    bgtu a5, a6, .Lasm_write_check_8k
    slli a5, t3, 52
    srli a5, a5, 52
    add t0, a5, a2
    bgtu t0, a6, .Lasm_write_cap_miss
    # Validate file_len/file_cap read-only before matching user page slots.
    ld t0, {ctx_file_len_ptr}(t6)
    ld a6, 0(t0)
    bleu t4, a6, 2f
    bne t3, a6, .Lexpress_rust_from_scratch
    ld a6, {ctx_file_cap}(t6)
    bgtu t4, a6, .Lasm_write_cap_miss
2:
    sub t0, a1, t5
    ld a6, {ctx_user_va_page}(t6)
    bne t0, a6, 3f
    ld a6, {ctx_user_pa_rw}(t6)
    j .Lasm_write_commit
3:
    ld a6, {ctx_user2_va_page}(t6)
    bne t0, a6, .Lexpress_rust_from_scratch
    ld a6, {ctx_user2_pa_rw}(t6)
.Lasm_write_commit:
    # Committed write hit: charge budget, invalidate stat cache, grow file_len if appending, advance fd offset if `write`.
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    sb zero, {ctx_stat_valid}(t6)
    ld t0, {ctx_file_len_ptr}(t6)
    ld t1, 0(t0)
    bleu t4, t1, 1f
    sd t4, 0(t0)
1:
    li t0, 64
    bne a7, t0, 1f
    ld t1, {ctx_desc_offset_ptr}(t6)
    sd t4, 0(t1)
1:
    srli t0, t3, 12
    slli t0, t0, 3
    ld t1, {ctx_file_ptrs}(t6)
    add t1, t1, t0
    ld t1, 0(t1)
    add t4, t1, a5
    andi a6, a6, -2
    add t3, a6, t5
    mv a5, a2
    j .Lasm_copy_aligned_128

.Lasm_write_check_8k:
    # Pure-asm fast lane for page-aligned 8 KiB writes (`lmbench lmdd bs=8k`)
    # when both user pages hit the 2-slot user page cache (in either order).
    li t0, 8192
    bne a2, t0, .Lasm_write_cap_miss
    bnez t5, .Lasm_write_cap_miss
    slli t0, t3, 52
    bnez t0, .Lasm_write_cap_miss
    ld t0, {ctx_file_len_ptr}(t6)
    ld a5, 0(t0)
    bleu t4, a5, 1f
    bne t3, a5, .Lexpress_rust_from_scratch
    ld a5, {ctx_file_cap}(t6)
    bgtu t4, a5, .Lasm_write_cap_miss
1:
    add a5, a1, a6
    ld t0, {ctx_user_va_page}(t6)
    ld t5, {ctx_user2_va_page}(t6)
    bne a1, t0, 2f
    bne a5, t5, .Lexpress_rust_from_scratch
    ld t5, {ctx_user_pa_rw}(t6)
    ld a5, {ctx_user2_pa_rw}(t6)
    j 3f
2:
    bne a1, t5, .Lexpress_rust_from_scratch
    bne a5, t0, .Lexpress_rust_from_scratch
    ld t5, {ctx_user2_pa_rw}(t6)
    ld a5, {ctx_user_pa_rw}(t6)
3:
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    sb zero, {ctx_stat_valid}(t6)
    ld t0, {ctx_file_len_ptr}(t6)
    ld t1, 0(t0)
    bleu t4, t1, 4f
    sd t4, 0(t0)
4:
    li t0, 64
    bne a7, t0, 5f
    ld t1, {ctx_desc_offset_ptr}(t6)
    sd t4, 0(t1)
5:
    andi t5, t5, -2
    andi a5, a5, -2
    srli t0, t3, 12
    slli t0, t0, 3
    ld t1, {ctx_file_ptrs}(t6)
    add t1, t1, t0
    ld t4, 0(t1)
    ld t0, 8(t1)
    # Post-commit: {stval}/{scause} TrapFrame slots are dead on pure-asm return.
    sd a5, {stval}(sp)
    sd t0, {scause}(sp)
    mv t3, t5
    li t6, 2
6:
    li a6, 4096
    add a6, t4, a6
7:
    ld t0, 0(t3)
    ld t1, 8(t3)
    ld t2, 16(t3)
    ld t5, 24(t3)
    sd t0, 0(t4)
    sd t1, 8(t4)
    sd t2, 16(t4)
    sd t5, 24(t4)
    ld t0, 32(t3)
    ld t1, 40(t3)
    ld t2, 48(t3)
    ld t5, 56(t3)
    sd t0, 32(t4)
    sd t1, 40(t4)
    sd t2, 48(t4)
    sd t5, 56(t4)
    ld t0, 64(t3)
    ld t1, 72(t3)
    ld t2, 80(t3)
    ld t5, 88(t3)
    sd t0, 64(t4)
    sd t1, 72(t4)
    sd t2, 80(t4)
    sd t5, 88(t4)
    ld t0, 96(t3)
    ld t1, 104(t3)
    ld t2, 112(t3)
    ld t5, 120(t3)
    sd t0, 96(t4)
    sd t1, 104(t4)
    sd t2, 112(t4)
    sd t5, 120(t4)
    ld t0, 128(t3)
    ld t1, 136(t3)
    ld t2, 144(t3)
    ld t5, 152(t3)
    sd t0, 128(t4)
    sd t1, 136(t4)
    sd t2, 144(t4)
    sd t5, 152(t4)
    ld t0, 160(t3)
    ld t1, 168(t3)
    ld t2, 176(t3)
    ld t5, 184(t3)
    sd t0, 160(t4)
    sd t1, 168(t4)
    sd t2, 176(t4)
    sd t5, 184(t4)
    ld t0, 192(t3)
    ld t1, 200(t3)
    ld t2, 208(t3)
    ld t5, 216(t3)
    sd t0, 192(t4)
    sd t1, 200(t4)
    sd t2, 208(t4)
    sd t5, 216(t4)
    ld t0, 224(t3)
    ld t1, 232(t3)
    ld t2, 240(t3)
    ld t5, 248(t3)
    sd t0, 224(t4)
    sd t1, 232(t4)
    sd t2, 240(t4)
    sd t5, 248(t4)
    addi t3, t3, 256
    addi t4, t4, 256
    bltu t4, a6, 7b
    addi t6, t6, -1
    beqz t6, 8f
    ld t3, {stval}(sp)
    ld t4, {scause}(sp)
    j 6b
8:
    li a0, 8192
    j .Lasm_express_done

.Lasm_write_cap_miss:
    # Pure-assembly fast lane for `pos == 0` writes (`lat_fs 1k/4k/10k`) into a
    # freshly created RAMFS file with pre-promoted `Inline` frames:
    # - Case A (`page_off + a2 <= 4096`): single-page 128B-aligned copy from page 0.
    # - Case B (`page_off + a2 > 4096`): copies real head page 0 (`c0 = 4096 - page_off`),
    #   zeroes page 0 tail (`min(a2, 4096) - c0`), and skips file pages 1..2 when
    #   `[va1, a1+a2) ⊆ [dz_va_lo, dz_va_hi)` and `file_zero_mask` proves them zeroed.
    bnez t3, .Lexpress_rust_from_scratch
    ld t0, {ctx_file_zero_cap}(t6)
    bgtu a2, t0, .Lexpress_rust_from_scratch
    andi t0, a1, 7
    bnez t0, .Lexpress_rust_from_scratch
    andi t0, a2, 127
    bnez t0, .Lexpress_rust_from_scratch
    ld t0, {ctx_file_len_ptr}(t6)
    ld t5, 0(t0)
    bnez t5, .Lexpress_rust_from_scratch
    slli t5, a1, 52
    srli t5, t5, 52
    sub t4, a1, t5
    ld a6, {ctx_user_va_page}(t6)
    bne t4, a6, 1f
    ld a6, {ctx_user_pa_rw}(t6)
    j 2f
1:
    ld a6, {ctx_user2_va_page}(t6)
    bne t4, a6, .Lexpress_rust_from_scratch
    ld a6, {ctx_user2_pa_rw}(t6)
2:
    add a5, t5, a2
    li t3, 4096
    bgtu a5, t3, .Lasm_write_zero_cross
    sd a2, 0(t0)
    sd zero, {ctx_file_zero_cap}(t6)
    sb zero, {ctx_stat_valid}(t6)
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    li t0, 64
    bne a7, t0, 3f
    ld t1, {ctx_desc_offset_ptr}(t6)
    sd a2, 0(t1)
3:
    ld t1, {ctx_file_ptrs}(t6)
    ld t4, 0(t1)
    andi a6, a6, -2
    add t3, a6, t5
    mv a5, a2
    j .Lasm_copy_aligned_128

.Lasm_write_zero_cross:
    add a5, t4, t3
    ld t3, {ctx_dz_va_lo}(t6)
    bltu a5, t3, .Lexpress_rust_from_scratch
    add t4, a1, a2
    bltu t4, a1, .Lexpress_rust_from_scratch
    ld t3, {ctx_dz_va_hi}(t6)
    bgtu t4, t3, .Lexpress_rust_from_scratch
    li t3, 4096
    bleu a2, t3, 4f
    li t4, 8192
    li t3, 2
    bleu a2, t4, 3f
    li t3, 6
3:
    lbu t4, {ctx_file_zero_mask}(t6)
    and t4, t4, t3
    bne t4, t3, .Lexpress_rust_from_scratch
4:
    sd a2, 0(t0)
    sd zero, {ctx_file_zero_cap}(t6)
    sb zero, {ctx_stat_valid}(t6)
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    li t0, 64
    bne a7, t0, 5f
    ld t1, {ctx_desc_offset_ptr}(t6)
    sd a2, 0(t1)
5:
    ld t1, {ctx_file_ptrs}(t6)
    ld t4, 0(t1)
    andi a6, a6, -2
    add t3, a6, t5
    li t0, 4096
    sub t5, t0, t5
    mv a5, a2
    bleu a5, t0, 6f
    mv a5, t0
6:
    add a6, t4, a5
    add a5, t4, t5
    andi t0, t5, -64
    beqz t0, 8f
    add t2, t4, t0
7:
    ld t0, 0(t3)
    ld t1, 8(t3)
    ld t5, 16(t3)
    ld t6, 24(t3)
    sd t0, 0(t4)
    sd t1, 8(t4)
    sd t5, 16(t4)
    sd t6, 24(t4)
    ld t0, 32(t3)
    ld t1, 40(t3)
    ld t5, 48(t3)
    ld t6, 56(t3)
    sd t0, 32(t4)
    sd t1, 40(t4)
    sd t5, 48(t4)
    sd t6, 56(t4)
    addi t3, t3, 64
    addi t4, t4, 64
    bltu t4, t2, 7b
8:
    bgeu t4, a5, 9f
    ld t0, 0(t3)
    sd t0, 0(t4)
    addi t3, t3, 8
    addi t4, t4, 8
    bltu t4, a5, 8b
9:
    bgeu t4, a6, 12f
    la t0, RISCV64_CBOZ_64
    lbu t0, 0(t0)
    beqz t0, 13f
    neg t0, t4
    andi t0, t0, 63
    beqz t0, 15f
    add t2, t4, t0
    bleu t2, a6, 14f
    mv t2, a6
14:
    sd zero, 0(t4)
    addi t4, t4, 8
    bltu t4, t2, 14b
15:
    sub t5, a6, t4
    andi t0, t5, -64
    beqz t0, 11f
    add t2, t4, t0
    .option push
    .option arch, +zicboz
16:
    cbo.zero 0(t4)
    addi t4, t4, 64
    bltu t4, t2, 16b
    .option pop
    j 11f
13:
    sub t5, a6, t4
    andi t0, t5, -64
    beqz t0, 11f
    add t2, t4, t0
10:
    sd zero, 0(t4)
    sd zero, 8(t4)
    sd zero, 16(t4)
    sd zero, 24(t4)
    sd zero, 32(t4)
    sd zero, 40(t4)
    sd zero, 48(t4)
    sd zero, 56(t4)
    addi t4, t4, 64
    bltu t4, t2, 10b
11:
    bgeu t4, a6, 12f
    sd zero, 0(t4)
    addi t4, t4, 8
    bltu t4, a6, 11b
12:
    mv a0, a2
    j .Lasm_express_done

.Lasm_copy_aligned_128:
    # Inline 256B + optional 128B aligned non-overlapping copy:
    # t3 = src (8B aligned), t4 = dst (8B aligned), a5 = len (>= 128, % 128 == 0).
    andi t6, a5, -256
    beqz t6, .Lasm_copy_128_tail
    add a6, t4, t6
2:
    ld t0, 0(t3)
    ld t1, 8(t3)
    ld t2, 16(t3)
    ld t5, 24(t3)
    sd t0, 0(t4)
    sd t1, 8(t4)
    sd t2, 16(t4)
    sd t5, 24(t4)
    ld t0, 32(t3)
    ld t1, 40(t3)
    ld t2, 48(t3)
    ld t5, 56(t3)
    sd t0, 32(t4)
    sd t1, 40(t4)
    sd t2, 48(t4)
    sd t5, 56(t4)
    ld t0, 64(t3)
    ld t1, 72(t3)
    ld t2, 80(t3)
    ld t5, 88(t3)
    sd t0, 64(t4)
    sd t1, 72(t4)
    sd t2, 80(t4)
    sd t5, 88(t4)
    ld t0, 96(t3)
    ld t1, 104(t3)
    ld t2, 112(t3)
    ld t5, 120(t3)
    sd t0, 96(t4)
    sd t1, 104(t4)
    sd t2, 112(t4)
    sd t5, 120(t4)
    ld t0, 128(t3)
    ld t1, 136(t3)
    ld t2, 144(t3)
    ld t5, 152(t3)
    sd t0, 128(t4)
    sd t1, 136(t4)
    sd t2, 144(t4)
    sd t5, 152(t4)
    ld t0, 160(t3)
    ld t1, 168(t3)
    ld t2, 176(t3)
    ld t5, 184(t3)
    sd t0, 160(t4)
    sd t1, 168(t4)
    sd t2, 176(t4)
    sd t5, 184(t4)
    ld t0, 192(t3)
    ld t1, 200(t3)
    ld t2, 208(t3)
    ld t5, 216(t3)
    sd t0, 192(t4)
    sd t1, 200(t4)
    sd t2, 208(t4)
    sd t5, 216(t4)
    ld t0, 224(t3)
    ld t1, 232(t3)
    ld t2, 240(t3)
    ld t5, 248(t3)
    sd t0, 224(t4)
    sd t1, 232(t4)
    sd t2, 240(t4)
    sd t5, 248(t4)
    addi t3, t3, 256
    addi t4, t4, 256
    bltu t4, a6, 2b
.Lasm_copy_128_tail:
    andi t6, a5, 128
    beqz t6, .Lasm_copy_done
    ld t0, 0(t3)
    ld t1, 8(t3)
    ld t2, 16(t3)
    ld t5, 24(t3)
    sd t0, 0(t4)
    sd t1, 8(t4)
    sd t2, 16(t4)
    sd t5, 24(t4)
    ld t0, 32(t3)
    ld t1, 40(t3)
    ld t2, 48(t3)
    ld t5, 56(t3)
    sd t0, 32(t4)
    sd t1, 40(t4)
    sd t2, 48(t4)
    sd t5, 56(t4)
    ld t0, 64(t3)
    ld t1, 72(t3)
    ld t2, 80(t3)
    ld t5, 88(t3)
    sd t0, 64(t4)
    sd t1, 72(t4)
    sd t2, 80(t4)
    sd t5, 88(t4)
    ld t0, 96(t3)
    ld t1, 104(t3)
    ld t2, 112(t3)
    ld t5, 120(t3)
    sd t0, 96(t4)
    sd t1, 104(t4)
    sd t2, 112(t4)
    sd t5, 120(t4)
.Lasm_copy_done:
    mv a0, a5

.Lasm_express_done:
    # Pure-asm HIT: advance sepc by 4, restore 9 scratch regs, swap sp back with
    # sscratch (which still holds user sp -> re-arms trap stack top), and sret.
    csrr t0, sepc
    addi t0, t0, 4
    csrw sepc, t0
    ld t0, 5*8(sp)
    ld t1, 6*8(sp)
    ld t2, 7*8(sp)
    ld a5, 15*8(sp)
    ld a6, 16*8(sp)
    ld t3, 28*8(sp)
    ld t4, 29*8(sp)
    ld t5, 30*8(sp)
    ld t6, 31*8(sp)
    addi sp, sp, {frame_size}
    csrrw sp, sscratch, sp
    sret

.Lasm_writev:
    # Pure-asm musl stdio writev(fd, iov, 2) fast lane when iov[0].len == 0
    # and iov[1] is a single-page 8B-aligned 128B-multiple regular-RAM write.
    sext.w t0, a2
    li t3, 2
    bne t0, t3, .Lexpress_rust_from_scratch
    andi t0, a1, 7
    bnez t0, .Lexpress_rust_from_scratch
    slli t5, a1, 52
    srli t5, t5, 52
    li t0, 4064
    bgtu t5, t0, .Lexpress_rust_from_scratch
    sub t0, a1, t5
    ld t3, {ctx_iov_va_page}(t6)
    bne t0, t3, .Lexpress_rust_from_scratch
    ld t3, {ctx_iov_pa}(t6)
    add t3, t3, t5
    ld t0, 8(t3)
    bnez t0, .Lexpress_rust_from_scratch
    ld t4, 16(t3)
    ld a5, 24(t3)
    lwu t0, {ctx_flags}(t6)
    andi t3, t0, 3
    beqz t3, .Lexpress_rust_from_scratch
    andi t3, t0, 0x400
    bnez t3, .Lexpress_rust_from_scratch
    lbu t0, {ctx_mtime_synced}(t6)
    beqz t0, .Lexpress_rust_from_scratch
    beqz a5, .Lexpress_rust_from_scratch
    andi t0, a5, 127
    bnez t0, .Lexpress_rust_from_scratch
    addi t0, a5, -1
    srli t0, t0, 12
    bnez t0, .Lexpress_rust_from_scratch
    ld t0, {ctx_desc_offset_ptr}(t6)
    ld t3, 0(t0)
    add a6, t3, a5
    bltu a6, t3, .Lexpress_rust_from_scratch
    bltz a6, .Lexpress_rust_from_scratch
    ld t5, {ctx_fsize_limit}(t6)
    bgtu a6, t5, .Lexpress_rust_from_scratch
    or t5, t4, t3
    andi t5, t5, 7
    bnez t5, .Lexpress_rust_from_scratch
    slli t5, t4, 52
    srli t5, t5, 52
    add t0, t5, a5
    addi t0, t0, -1
    srli t0, t0, 12
    bnez t0, .Lexpress_rust_from_scratch
    sub t4, t4, t5
    ld t0, {ctx_user_va_page}(t6)
    bne t4, t0, .Lexpress_rust_from_scratch
    slli t4, t3, 52
    srli t4, t4, 52
    add t0, t4, a5
    addi t0, t0, -1
    srli t0, t0, 12
    bnez t0, .Lexpress_rust_from_scratch
    ld t0, {ctx_file_len_ptr}(t6)
    ld t4, 0(t0)
    bleu a6, t4, 1f
    bne t3, t4, .Lexpress_rust_from_scratch
    ld t4, {ctx_file_cap}(t6)
    bgtu a6, t4, .Lexpress_rust_from_scratch
    sd a6, 0(t0)
1:
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    sb zero, {ctx_stat_valid}(t6)
    ld t1, {ctx_desc_offset_ptr}(t6)
    sd a6, 0(t1)
    srli t0, t3, 12
    slli t0, t0, 3
    ld t1, {ctx_file_ptrs}(t6)
    add t1, t1, t0
    ld t1, 0(t1)
    slli t0, t3, 52
    srli t0, t0, 52
    add t4, t1, t0
    ld a6, {ctx_user_pa_rw}(t6)
    andi a6, a6, -2
    add t3, a6, t5
    j .Lasm_copy_aligned_128

.Lasm_readv:
    # Pure-asm musl stdio readv(fd, iov, 2) fast lane when iov[0].len == 0
    # and iov[1] is a single-page 8B-aligned 128B-multiple regular-RAM read
    # (supports both 8B-aligned and odd file offsets via shift-merge copy).
    sext.w t0, a2
    li t3, 2
    bne t0, t3, .Lexpress_rust_from_scratch
    andi t0, a1, 7
    bnez t0, .Lexpress_rust_from_scratch
    slli t5, a1, 52
    srli t5, t5, 52
    li t0, 4064
    bgtu t5, t0, .Lexpress_rust_from_scratch
    sub t0, a1, t5
    ld t3, {ctx_iov_va_page}(t6)
    bne t0, t3, .Lexpress_rust_from_scratch
    ld t3, {ctx_iov_pa}(t6)
    add t3, t3, t5
    ld t0, 8(t3)
    bnez t0, .Lexpress_rust_from_scratch
    ld t4, 16(t3)
    ld a5, 24(t3)
    lwu t0, {ctx_flags}(t6)
    andi t0, t0, 3
    li t3, 1
    beq t0, t3, .Lexpress_rust_from_scratch
    beqz a5, .Lexpress_rust_from_scratch
    andi t0, a5, 127
    bnez t0, .Lexpress_rust_from_scratch
    addi t0, a5, -1
    srli t0, t0, 12
    bnez t0, .Lexpress_rust_from_scratch
    andi t0, t4, 7
    bnez t0, .Lexpress_rust_from_scratch
    slli t5, t4, 52
    srli t5, t5, 52
    add t0, t5, a5
    addi t0, t0, -1
    srli t0, t0, 12
    bnez t0, .Lexpress_rust_from_scratch
    sub t4, t4, t5
    ld t0, {ctx_user_va_page}(t6)
    bne t4, t0, .Lexpress_rust_from_scratch
    ld t4, {ctx_user_pa_rw}(t6)
    andi t0, t4, 1
    beqz t0, .Lexpress_rust_from_scratch
    ld t0, {ctx_desc_offset_ptr}(t6)
    ld t3, 0(t0)
    add a6, t3, a5
    bltu a6, t3, .Lexpress_rust_from_scratch
    ld t0, {ctx_file_len_ptr}(t6)
    ld t0, 0(t0)
    bgtu a6, t0, .Lexpress_rust_from_scratch
    slli t0, t3, 52
    srli t0, t0, 52
    add t0, t0, a5
    addi t0, t0, -1
    srli t0, t0, 12
    bnez t0, .Lexpress_rust_from_scratch
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    ld t1, {ctx_desc_offset_ptr}(t6)
    sd a6, 0(t1)
    addi t4, t4, -1
    add t4, t4, t5
    srli t0, t3, 12
    slli t0, t0, 3
    ld t1, {ctx_file_ptrs}(t6)
    add t1, t1, t0
    ld t1, 0(t1)
    slli t0, t3, 52
    srli t0, t0, 52
    add t3, t1, t0
    andi t0, t3, 7
    beqz t0, .Lasm_copy_aligned_128
    # Strictly 8B-aligned shift-merge 64B copy for unaligned src -> 8B-aligned dst.
    # Because `s_off in 1..=7`, `a5 % 64 == 0`, and `(src & 4095) + a5 <= 4096`,
    # `s_base + a5 + 8 <= 4096` so every aligned 8B load stays within the page.
    sub t3, t3, t0
    slli t0, t0, 3
    li t1, 64
    sub t1, t1, t0
    add a6, t4, a5
    ld t5, 0(t3)
3:
    ld t2, 8(t3)
    srl t5, t5, t0
    sll t6, t2, t1
    or t5, t5, t6
    sd t5, 0(t4)
    ld t5, 16(t3)
    srl t2, t2, t0
    sll t6, t5, t1
    or t2, t2, t6
    sd t2, 8(t4)
    ld t2, 24(t3)
    srl t5, t5, t0
    sll t6, t2, t1
    or t5, t5, t6
    sd t5, 16(t4)
    ld t5, 32(t3)
    srl t2, t2, t0
    sll t6, t5, t1
    or t2, t2, t6
    sd t2, 24(t4)
    ld t2, 40(t3)
    srl t5, t5, t0
    sll t6, t2, t1
    or t5, t5, t6
    sd t5, 32(t4)
    ld t5, 48(t3)
    srl t2, t2, t0
    sll t6, t5, t1
    or t2, t2, t6
    sd t2, 40(t4)
    ld t2, 56(t3)
    srl t5, t5, t0
    sll t6, t2, t1
    or t5, t5, t6
    sd t5, 48(t4)
    ld t5, 64(t3)
    srl t2, t2, t0
    sll t6, t5, t1
    or t2, t2, t6
    sd t2, 56(t4)
    addi t3, t3, 64
    addi t4, t4, 64
    bltu t4, a6, 3b
    j .Lasm_copy_done

.Lcheck_id_sys:
    # Unlink runs still check the full syscall number and enter
    # the same cause, flag and budget guards as the LUT path.
    li t1, 35
    li t0, 9
    beq a7, t1, .Ltry_express_fs_leaf
    # Keep 3-insn identity check (172..=178) first so `Simple syscall` stays minimal,
    # then O(1) LUT dispatch for non-I/O syscalls (< 296): 0 = full trap,
    # 1 = Rust express, 2 = pure-asm rt_sigprocmask(135),
    # 3 = pure-asm guarded futex(98), 4 = pure-asm clock_gettime/gettimeofday,
    # 5 = pure-asm cached fstat/newfstatat/statx,
    # 6 = pure-asm cached single-set all-regular pselect6(72),
    # 7 = pure-asm single-threaded caught-handler rt_sigaction(134).
    addi t1, a7, -172
    li t2, 6
    bleu t1, t2, .Ltry_id_sys
    li t0, 296
    bgeu a7, t0, .Luser_full_from_scratch
    la t0, EXPRESS_NON_IO_LUT
    add t0, t0, a7
    lbu t0, 0(t0)
    beqz t0, .Luser_full_from_scratch
    li t1, 9
    bgeu t0, t1, .Ltry_express_fs_leaf
    li t1, 1
    beq t0, t1, .Ltry_fs_meta
    li t1, 4
    beq t0, t1, .Ltry_asm_clock
    li t1, 5
    beq t0, t1, .Ltry_asm_stat
    li t1, 6
    beq t0, t1, .Ltry_asm_pselect6
    li t1, 7
    beq t0, t1, .Ltry_asm_sigaction
    li t1, 2
    beq t0, t1, .Ltry_asm_sigprocmask
    li t1, 8
    beq t0, t1, .Ltry_fast_sig_trap
    j .Ltry_futex_guard
.Ltry_express_fs_leaf:
    # Direct 1-hop caller-saved Rust express leaves for unlinkat(35, flags==0 -> 9),
    # openat(56 -> 10), and close(57 -> 11). `budget` bounds calls (<= 4096) and
    # each Rust leaf checks `watchdog::has_fatal_alarm()`, so skipping `ctx_stride`
    # avoids wiping `SliceCache::parent_dir` every 256 calls.
    mv t2, t0
    csrr t0, scause
    li t1, 8
    bne t0, t1, .Luser_full_from_scratch
    la t6, EXPRESS_ASM_CTX
    li t0, 9
    bne t2, t0, .Lfs_leaf_check_enabled
    slli t0, a2, 32
    bnez t0, .Lfs_leaf_check_enabled
    la t5, UNLINK_RUN_CTX
    ld t1, {ur_limit}(t5)
    bnez t1, .Lasm_unlink_run
.Lfs_leaf_check_enabled:
    lbu t1, {ctx_enabled}(t6)
    beqz t1, .Luser_full_from_scratch
    ld t1, {ctx_budget}(t6)
    beqz t1, .Luser_full_from_scratch
.Lfs_leaf_save_and_call:
    sd ra, 1*8(sp)
    sd gp, 3*8(sp)
    sd tp, 4*8(sp)
    sd a0, 10*8(sp)
    sd a1, 11*8(sp)
    sd a2, 12*8(sp)
    sd a3, 13*8(sp)
    sd a4, 14*8(sp)
    sd a7, 17*8(sp)
    csrr t1, sscratch
    sd t1, 2*8(sp)
    csrw sscratch, zero
    .if {per_cpu}
    addi t1, sp, {frame_size}+{cpu_entry}
    .else
    la t1, RISCV64_USER_ENTRY_CONTEXT
    .endif
    ld t1, 0(t1)
    ld gp, {kernel_gp}(t1)
    ld tp, {kernel_tp}(t1)
    li t0, 9
    bne t2, t0, 1f
    slli t0, a2, 32
    bnez t0, 2f
    mv a0, a1
    call riscv64_express_unlink
    bnez a1, .Lexpress_rust_hit
    j .Lexpress_fs_leaf_miss
1:
    li t0, 10
    bne t2, t0, 3f
    andi t0, a2, 0x40
    beqz t0, 2f
    mv a0, a1
    mv a1, a2
    mv a2, a3
    call riscv64_express_openat
    bnez a1, .Lexpress_rust_hit
    j .Lexpress_fs_leaf_miss
3:
    call riscv64_express_close
    bnez a1, .Lexpress_rust_hit
.Lexpress_fs_leaf_miss:
    ld a0, 10*8(sp)
    ld a1, 11*8(sp)
    ld a2, 12*8(sp)
    ld a3, 13*8(sp)
    ld a4, 14*8(sp)
    ld a5, 15*8(sp)
    ld a6, 17*8(sp)
    call riscv64_express_io
    j .Lexpress_rust_done
2:
    ld a5, 15*8(sp)
    mv a6, a7
    call riscv64_express_io
    j .Lexpress_rust_done

.Lasm_unlink_run:
    # t1 holds the nonzero limit. Only done advances after a verified
    # syscall, including the final one. The next full entry commits it.
    # Unsigned subtraction excludes addresses below the page as well as
    # offsets lacking room for the prefix and both aligned tail loads.
    ld t0, {ur_done}(t5)
    bgeu t0, t1, .Lfs_leaf_save_and_call
    ld t1, {ctx_budget}(t6)
    ld t3, {ctx_heavy_step}(t6)
    bleu t1, t3, .Luser_full_from_scratch
    ld a5, {ur_va_page}(t5)
    sub t4, a1, a5
    ld t3, {ur_max_offset}(t5)
    bgtu t4, t3, .Lfs_leaf_save_and_call
    ld a5, {ur_prefix_len}(t5)
    ld a6, {ur_pa_page}(t5)
    add t4, a6, t4
    addi a6, t5, {ur_prefix}
    andi t3, t4, 7
    bnez t3, .Lur_rv_merge
    # Four aligned comparisons per 32-byte block. Each mismatch
    # still falls through to a full path lookup with the original args.
    li t3, 32
    bltu a5, t3, .Lur_rv_short
.Lur_rv_block:
    .irp off, 0, 8, 16, 24
    ld t3, \off(t4)
    ld t1, \off(a6)
    bne t3, t1, .Lfs_leaf_save_and_call
    .endr
    addi t4, t4, 32
    addi a6, a6, 32
    addi a5, a5, -32
    li t3, 32
    bgeu a5, t3, .Lur_rv_block
    beqz a5, .Lur_rv_tail
    li t3, 8
    bltu a5, t3, .Lur_rv_partial
.Lur_rv_short:
    # Compare complete pairs before the last 0..15 prefix bytes.
    # Both pointers are aligned; t2 and the user argument slots stay intact.
    li t3, 16
    bltu a5, t3, .Lur_rv_pref_qword
    ld t3, 0(t4)
    ld t1, 0(a6)
    bne t3, t1, .Lfs_leaf_save_and_call
    ld t3, 8(t4)
    ld t1, 8(a6)
    bne t3, t1, .Lfs_leaf_save_and_call
    addi t4, t4, 16
    addi a6, a6, 16
    addi a5, a5, -16
    beqz a5, .Lur_rv_tail
    li t3, 8
    bltu a5, t3, .Lur_rv_partial
.Lur_rv_pref_qword:
    ld t3, 0(t4)
    ld t1, 0(a6)
    bne t3, t1, .Lfs_leaf_save_and_call
    addi t4, t4, 8
    addi a6, a6, 8
    addi a5, a5, -8
    beqz a5, .Lur_rv_tail
.Lur_rv_partial:
    # Both pointers are still aligned. The page check covers an extra
    # 16 bytes and the 128-byte prefix buffer ends on a word boundary.
    # Compare the remaining 1..7 bytes, excluding all filename bytes.
    ld t3, 0(t4)
    ld t1, 0(a6)
    xor t1, t1, t3
    slli a6, a5, 3
    neg a6, a6
    sll t1, t1, a6
    bnez t1, .Lfs_leaf_save_and_call
    add t4, t4, a5
    j .Lur_rv_tail
    # For an unaligned absolute path merge consecutive aligned words.
    # Both loads stay on the checked page (16 bytes beyond prefix).
    # t2 still denotes unlink, so every mismatch preserves Rust fallback.
.Lur_rv_merge:
    andi t0, t4, -8
    ld t1, 0(t0)
    ld t0, 8(t0)
    andi t3, t4, 7
    slli t3, t3, 3
    srl t1, t1, t3
    neg t3, t3
    sll t0, t0, t3
    or t1, t1, t0
    ld t0, 0(a6)
    bne t1, t0, .Lfs_leaf_save_and_call
    addi t4, t4, 8
    addi a6, a6, 8
    addi a5, a5, -8
    li t3, 8
    bgeu a5, t3, .Lur_rv_merge
    ld t0, {ur_done}(t5)
    beqz a5, .Lur_rv_tail
    # Merge the remaining 1..7 prefix bytes as above. The page
    # guard covers two words; mask off the leaf before comparing.
    andi t0, t4, -8
    ld t1, 0(t0)
    ld t0, 8(t0)
    andi t3, t4, 7
    slli t3, t3, 3
    srl t1, t1, t3
    neg t3, t3
    sll t0, t0, t3
    or t1, t1, t0
    ld t0, 0(a6)
    xor t1, t1, t0
    slli t3, a5, 3
    neg t3, t3
    sll t1, t1, t3
    bnez t1, .Lfs_leaf_save_and_call
    add t4, t4, a5
    ld t0, {ur_done}(t5)
.Lur_rv_tail:
    andi a5, t4, 7
    andi a6, t4, -8
    ld t3, 0(a6)
    beqz a5, .Lur_rv_tail_cmp
    slli a5, a5, 3
    srl t3, t3, a5
    ld t1, 8(a6)
    li a6, 64
    sub a6, a6, a5
    sll t1, t1, a6
    or t3, t3, t1
.Lur_rv_tail_cmp:
    slli a5, t0, 4
    add a6, t5, a5
    ld a5, {ur_table}(a6)
    ld a6, {ur_table}+8(a6)
    xor t3, t3, a5
    and t3, t3, a6
    bnez t3, .Lfs_leaf_save_and_call
    addi t0, t0, 1
    sd t0, {ur_done}(t5)
    ld t1, {ctx_budget}(t6)
    ld t3, {ctx_heavy_step}(t6)
    sub t1, t1, t3
    sd t1, {ctx_budget}(t6)
    li a0, 0
    j .Lasm_express_done
.Ltry_fs_meta:
    csrr t0, scause
    li t1, 8
    bne t0, t1, .Luser_full_from_scratch
    la t6, EXPRESS_ASM_CTX
    lbu t1, {ctx_enabled}(t6)
    beqz t1, .Luser_full_from_scratch
    ld t1, {ctx_budget}(t6)
    beqz t1, .Luser_full_from_scratch
    j .Lexpress_rust_from_scratch
.Ltry_asm_stat:
    # Pure-assembly cached stat lane for fstat(80), newfstatat(79), statx(291).
    csrr t0, scause
    li t1, 8
    bne t0, t1, .Luser_full_from_scratch
    la t6, EXPRESS_ASM_CTX
    lbu t1, {ctx_enabled}(t6)
    beqz t1, .Luser_full_from_scratch
    ld t1, {ctx_budget}(t6)
    ld t2, {ctx_stat_step}(t6)
    bleu t1, t2, .Luser_full_from_scratch
    lbu t0, {ctx_stat_valid}(t6)
    beqz t0, .Lexpress_rust_from_scratch
    la t3, STAT_ASM_CTX
    li t4, 80
    beq a7, t4, .Lasm_stat_fstat
    # Try Slot 1 (cached absolute path for newfstatat/statx).
    andi t4, t0, 2
    beqz t4, .Lasm_stat_try_empty_fd
    ld t4, {st_path_nr}(t3)
    bne t4, a7, .Lasm_stat_try_empty_fd
    ld t4, {st_path_va}(t3)
    bne t4, a1, .Lasm_stat_try_empty_fd
    sext.w t4, a0
    ld t5, {st_path_dirfd}(t3)
    bne t4, t5, .Lasm_stat_try_empty_fd
    li t4, 79
    beq a7, t4, .Lasm_stat_path_79
    slli t4, a2, 32
    srli t4, t4, 32
    lwu t5, {st_path_flags}(t3)
    bne t4, t5, .Lasm_stat_try_empty_fd
    slli t4, a3, 32
    srli t4, t4, 32
    lwu t5, {st_path_mask}(t3)
    bne t4, t5, .Lasm_stat_try_empty_fd
    mv a6, a4
    li a5, 256
    j .Lasm_stat_verify_path
.Lasm_stat_path_79:
    slli t4, a3, 32
    srli t4, t4, 32
    lwu t5, {st_path_flags}(t3)
    bne t4, t5, .Lasm_stat_try_empty_fd
    mv a6, a2
    li a5, 128
.Lasm_stat_verify_path:
    # Verify every byte of the cached path (including NUL) in live user RAM.
    ld t5, {st_path_pa_aligned}(t3)
    ld t0, 0(t5)
    ld t4, {st_path_mask0}(t3)
    and t0, t0, t4
    ld t4, {st_path_exp0}(t3)
    bne t0, t4, .Lexpress_rust_from_scratch
    ld t0, 8(t5)
    ld t4, {st_path_mask1}(t3)
    and t0, t0, t4
    ld t4, {st_path_exp1}(t3)
    bne t0, t4, .Lexpress_rust_from_scratch
    ld t0, 16(t5)
    ld t4, {st_path_mask2}(t3)
    and t0, t0, t4
    ld t4, {st_path_exp2}(t3)
    bne t0, t4, .Lexpress_rust_from_scratch
    ld t4, {st_path_mask3}(t3)
    beqz t4, 6f
    ld t0, 24(t5)
    and t0, t0, t4
    ld t4, {st_path_exp3}(t3)
    bne t0, t4, .Lexpress_rust_from_scratch
    ld t4, {st_path_mask4}(t3)
    beqz t4, 6f
    ld t0, 32(t5)
    and t0, t0, t4
    ld t4, {st_path_exp4}(t3)
    bne t0, t4, .Lexpress_rust_from_scratch
    ld t4, {st_path_mask5}(t3)
    beqz t4, 6f
    ld t0, 40(t5)
    and t0, t0, t4
    ld t4, {st_path_exp5}(t3)
    bne t0, t4, .Lexpress_rust_from_scratch
6:
    addi t3, t3, {st_path_buf}
    j .Lasm_stat_resolve_dst
.Lasm_stat_fstat:
    andi t4, t0, 1
    beqz t4, .Lexpress_rust_from_scratch
    ld t4, {st_fd_nr}(t3)
    bne t4, a7, .Lexpress_rust_from_scratch
    sext.w t4, a0
    ld t5, {st_fd_cached}(t3)
    bne t4, t5, .Lexpress_rust_from_scratch
    mv a6, a1
    li a5, 128
    addi t3, t3, {st_fd_buf}
    j .Lasm_stat_resolve_dst
.Lasm_stat_try_empty_fd:
    andi t4, t0, 1
    beqz t4, .Lexpress_rust_from_scratch
    ld t4, {st_fd_nr}(t3)
    bne t4, a7, .Lexpress_rust_from_scratch
    sext.w t4, a0
    ld t5, {st_fd_cached}(t3)
    bne t4, t5, .Lexpress_rust_from_scratch
    ld t4, {st_fd_empty_va}(t3)
    bne t4, a1, .Lexpress_rust_from_scratch
    ld t5, {st_fd_empty_pa}(t3)
    lbu t4, 0(t5)
    bnez t4, .Lexpress_rust_from_scratch
    li t4, 79
    beq a7, t4, .Lasm_stat_empty_79
    slli t4, a2, 32
    srli t4, t4, 32
    lwu t5, {st_fd_flags}(t3)
    bne t4, t5, .Lexpress_rust_from_scratch
    slli t4, a3, 32
    srli t4, t4, 32
    lwu t5, {st_fd_mask}(t3)
    bne t4, t5, .Lexpress_rust_from_scratch
    mv a6, a4
    li a5, 256
    addi t3, t3, {st_fd_buf}
    j .Lasm_stat_resolve_dst
.Lasm_stat_empty_79:
    slli t4, a3, 32
    srli t4, t4, 32
    lwu t5, {st_fd_flags}(t3)
    bne t4, t5, .Lexpress_rust_from_scratch
    mv a6, a2
    li a5, 128
    addi t3, t3, {st_fd_buf}
.Lasm_stat_resolve_dst:
    beqz a6, .Lexpress_rust_from_scratch
    andi t0, a6, 7
    bnez t0, .Lexpress_rust_from_scratch
    slli t5, a6, 52
    srli t5, t5, 52
    add t0, t5, a5
    li t4, 4096
    bgtu t0, t4, .Lexpress_rust_from_scratch
    sub t0, a6, t5
    ld t4, {ctx_user_va_page}(t6)
    bne t0, t4, 3f
    ld t4, {ctx_user_pa_rw}(t6)
    j 4f
3:
    ld t4, {ctx_user2_va_page}(t6)
    bne t0, t4, .Lexpress_rust_from_scratch
    ld t4, {ctx_user2_pa_rw}(t6)
4:
    andi t0, t4, 1
    beqz t0, .Lexpress_rust_from_scratch
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    addi t4, t4, -1
    add t4, t4, t5
    add a6, t4, a5
5:
    ld t0, 0(t3)
    ld t1, 8(t3)
    ld t2, 16(t3)
    ld t5, 24(t3)
    sd t0, 0(t4)
    sd t1, 8(t4)
    sd t2, 16(t4)
    sd t5, 24(t4)
    ld t0, 32(t3)
    ld t1, 40(t3)
    ld t2, 48(t3)
    ld t5, 56(t3)
    sd t0, 32(t4)
    sd t1, 40(t4)
    sd t2, 48(t4)
    sd t5, 56(t4)
    addi t3, t3, 64
    addi t4, t4, 64
    bltu t4, a6, 5b
    li a0, 0
    j .Lasm_express_done
.Ltry_asm_pselect6:
    # Pure-assembly express lane for repeated single-set all-regular pselect6(72).
    csrr t0, scause
    li t1, 8
    bne t0, t1, .Luser_full_from_scratch
    la t6, EXPRESS_ASM_CTX
    lbu t1, {ctx_enabled}(t6)
    beqz t1, .Luser_full_from_scratch
    ld t1, {ctx_budget}(t6)
    ld t2, {ctx_stat_step}(t6)
    bleu t1, t2, .Luser_full_from_scratch
    lbu t0, {ctx_stat_valid}(t6)
    andi t0, t0, 4
    beqz t0, .Lexpress_rust_from_scratch
    bnez a3, .Lexpress_rust_from_scratch
    la t3, SELECT_ASM_CTX
    sext.w t0, a0
    ld t4, {sel_nfds}(t3)
    bne t0, t4, .Lexpress_rust_from_scratch
    ld t4, {sel_ts_va}(t3)
    bne a4, t4, .Lexpress_rust_from_scratch
    ld t4, {sel_sig_va}(t3)
    bne a5, t4, .Lexpress_rust_from_scratch
    beqz a5, 1f
    ld t5, {sel_sig_pa}(t3)
    ld t0, 0(t5)
    bnez t0, .Lexpress_rust_from_scratch
1:
    beqz a4, 2f
    ld t5, {sel_ts_pa}(t3)
    ld t0, 0(t5)
    bltz t0, .Lexpress_rust_from_scratch
    ld t0, 8(t5)
    li t4, 1000000000
    bgeu t0, t4, .Lexpress_rust_from_scratch
2:
    lbu t0, {sel_set_is_write}(t3)
    bnez t0, 3f
    bnez a2, .Lexpress_rust_from_scratch
    mv t4, a1
    j 4f
3:
    bnez a1, .Lexpress_rust_from_scratch
    mv t4, a2
4:
    ld t5, {sel_set_va}(t3)
    bne t4, t5, .Lexpress_rust_from_scratch
    ld t5, {sel_set_pa}(t3)
    ld t0, 0(t5)
    ld t4, {sel_w0}(t3)
    bne t0, t4, .Lexpress_rust_from_scratch
    lbu t0, {sel_two_words}(t3)
    beqz t0, 5f
    ld t0, 8(t5)
    ld t4, {sel_w1}(t3)
    bne t0, t4, .Lexpress_rust_from_scratch
    ld t4, {sel_w1_out}(t3)
    sd t4, 8(t5)
    j 6f
5:
    ld t4, {sel_w0_out}(t3)
    sd t4, 0(t5)
6:
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    ld a0, {sel_ready_count}(t3)
    j .Lasm_express_done
.Ltry_asm_sigaction:
    # Pure-assembly express lane for single-threaded rt_sigaction(134)
    # installing a caught handler (handler >= 2) or querying oldact only.
    csrr t0, scause
    li t1, 8
    bne t0, t1, .Luser_full_from_scratch
    la t6, EXPRESS_ASM_CTX
    lbu t1, {ctx_enabled}(t6)
    beqz t1, .Luser_full_from_scratch
    ld t1, {ctx_budget}(t6)
    ld t2, {ctx_stat_step}(t6)
    bleu t1, t2, .Luser_full_from_scratch
    li t0, 8
    bne a3, t0, .Lexpress_rust_from_scratch
    ld t5, {ctx_sig_actions_ptr}(t6)
    beqz t5, .Lexpress_rust_from_scratch
    sext.w t0, a0
    addi t3, t0, -1
    li t4, 64
    bgeu t3, t4, .Lexpress_rust_from_scratch
    # `t5 = sig_actions_ptr + (signum - 1) * 24` (size_of::<SigAction>() == 24).
    slli t4, t3, 3
    add t5, t5, t4
    slli t4, t4, 1
    add t5, t5, t4
    li a5, 0
    beqz a1, .Lasm_sa_check_old
    li t4, 9
    beq t0, t4, .Lexpress_rust_from_scratch
    li t4, 19
    beq t0, t4, .Lexpress_rust_from_scratch
    andi t0, a1, 7
    bnez t0, .Lexpress_rust_from_scratch
    slli t4, a1, 52
    srli t4, t4, 52
    li t0, 4072
    bgtu t4, t0, .Lexpress_rust_from_scratch
    sub t0, a1, t4
    ld a5, {ctx_user_va_page}(t6)
    bne t0, a5, 1f
    ld a5, {ctx_user_pa_rw}(t6)
    j 2f
1:
    ld a5, {ctx_user2_va_page}(t6)
    bne t0, a5, .Lexpress_rust_from_scratch
    ld a5, {ctx_user2_pa_rw}(t6)
2:
    andi a5, a5, -2
    add a5, a5, t4
    ld t0, 0(a5)
    li t4, 2
    bltu t0, t4, .Lexpress_rust_from_scratch
.Lasm_sa_check_old:
    li a6, 0
    beqz a2, .Lasm_sa_commit
    andi t0, a2, 7
    bnez t0, .Lexpress_rust_from_scratch
    slli t4, a2, 52
    srli t4, t4, 52
    li t0, 4072
    bgtu t4, t0, .Lexpress_rust_from_scratch
    sub t0, a2, t4
    ld a6, {ctx_user_va_page}(t6)
    bne t0, a6, 3f
    ld a6, {ctx_user_pa_rw}(t6)
    j 4f
3:
    ld a6, {ctx_user2_va_page}(t6)
    bne t0, a6, .Lexpress_rust_from_scratch
    ld a6, {ctx_user2_pa_rw}(t6)
4:
    andi t0, a6, 1
    beqz t0, .Lexpress_rust_from_scratch
    addi a6, a6, -1
    add a6, a6, t4
.Lasm_sa_commit:
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    # Load incoming action before writing oldact so a1 == a2 aliasing is safe.
    beqz a5, 5f
    ld t1, 0(a5)
    ld t2, 8(a5)
    ld t3, 16(a5)
    li t4, {unmaskable_sig_mask}
    not t4, t4
    and t3, t3, t4
5:
    beqz a6, 6f
    ld t0, 0(t5)
    ld t4, 8(t5)
    ld t6, 16(t5)
    sd t0, 0(a6)
    sd t4, 8(a6)
    sd t6, 16(a6)
6:
    beqz a5, 7f
    sd t1, 0(t5)
    sd t2, 8(t5)
    sd t3, 16(t5)
7:
    li a0, 0
    j .Lasm_express_done
.Ltry_asm_sigprocmask:
    # Pure-assembly express lane for rt_sigprocmask(135) when no signals are
    # pending and 8B-aligned set/oldset hit the 2-slot user page cache.
    csrr t0, scause
    li t1, 8
    bne t0, t1, .Luser_full_from_scratch
    la t6, EXPRESS_ASM_CTX
    lbu t1, {ctx_enabled}(t6)
    beqz t1, .Luser_full_from_scratch
    ld t1, {ctx_budget}(t6)
    ld t2, {ctx_heavy_step}(t6)
    bleu t1, t2, .Luser_full_from_scratch
    li t0, 8
    bne a3, t0, .Lexpress_rust_from_scratch
    ld t0, {ctx_proc_sig_pending_ptr}(t6)
    beqz t0, .Lexpress_rust_from_scratch
    ld t0, 0(t0)
    bnez t0, .Lexpress_rust_from_scratch
    ld t0, {ctx_thread_sig_pending_ptr}(t6)
    beqz t0, .Lexpress_rust_from_scratch
    ld t0, 0(t0)
    bnez t0, .Lexpress_rust_from_scratch
    ld t5, {ctx_thread_sig_mask_ptr}(t6)
    beqz t5, .Lexpress_rust_from_scratch
    # Read `set` (a1) before writing `oldset` (a2) so a1 == a2 aliasing works.
    beqz a1, .Lasm_sig_check_old
    sext.w t0, a0
    li t4, 2
    bgtu t0, t4, .Lexpress_rust_from_scratch
    andi t0, a1, 7
    bnez t0, .Lexpress_rust_from_scratch
    slli t4, a1, 52
    srli t4, t4, 52
    sub t0, a1, t4
    ld t3, {ctx_user_va_page}(t6)
    bne t0, t3, 1f
    ld t3, {ctx_user_pa_rw}(t6)
    j 2f
1:
    ld t3, {ctx_user2_va_page}(t6)
    bne t0, t3, .Lexpress_rust_from_scratch
    ld t3, {ctx_user2_pa_rw}(t6)
2:
    andi t3, t3, -2
    add t3, t3, t4
    ld t3, 0(t3)
    li t4, {unmaskable_sig_mask}
    not t4, t4
    and t3, t3, t4
.Lasm_sig_check_old:
    li t4, 0
    beqz a2, .Lasm_sig_commit
    andi t0, a2, 7
    bnez t0, .Lexpress_rust_from_scratch
    slli a5, a2, 52
    srli a5, a5, 52
    sub t0, a2, a5
    ld t4, {ctx_user_va_page}(t6)
    bne t0, t4, 3f
    ld t4, {ctx_user_pa_rw}(t6)
    j 4f
3:
    ld t4, {ctx_user2_va_page}(t6)
    bne t0, t4, .Lexpress_rust_from_scratch
    ld t4, {ctx_user2_pa_rw}(t6)
4:
    andi t0, t4, 1
    beqz t0, .Lexpress_rust_from_scratch
    addi t4, t4, -1
    add t4, t4, a5
.Lasm_sig_commit:
    ld a5, 0(t5)
    beqz t4, 5f
    sd a5, 0(t4)
5:
    beqz a1, 7f
    sext.w t0, a0
    beqz t0, 6f
    addi t0, t0, -1
    beqz t0, 8f
    mv a5, t3
    j 9f
6:
    or a5, a5, t3
    j 9f
8:
    not t3, t3
    and a5, a5, t3
9:
    sd a5, 0(t5)
7:
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    li a0, 0
    j .Lasm_express_done
.Ltry_futex_guard:
    # Pure-assembly express lane for uncontended FUTEX_WAKE (op & !0x80 == 1),
    # caller-saved Rust express wake for contended FUTEX_WAKE_PRIVATE,
    # and mismatched FUTEX_WAIT (op & !0x80 == 0, timeout == NULL, *uaddr != val).
    andi t0, a0, 3
    bnez t0, .Luser_full_from_scratch
    slli t0, a1, 32
    srli t0, t0, 32
    andi t0, t0, -129
    beqz t0, .Ltry_asm_futex_wait
    addi t0, t0, -1
    bnez t0, .Luser_full_from_scratch
    sext.w t0, a2
    bltz t0, .Luser_full_from_scratch
    csrr t0, scause
    li t1, 8
    bne t0, t1, .Luser_full_from_scratch
    la t6, EXPRESS_ASM_CTX
    lbu t1, {ctx_enabled}(t6)
    beqz t1, .Luser_full_from_scratch
    ld t1, {ctx_budget}(t6)
    ld t2, {ctx_heavy_step}(t6)
    bleu t1, t2, .Luser_full_from_scratch
    ld t3, {ctx_futex_waiter_bloom}(t6)
    beqz t3, 1f
    srli t0, a0, 2
    srli t4, a0, 8
    xor t0, t0, t4
    srl t3, t3, t0
    andi t3, t3, 1
    beqz t3, 1f
    j .Lexpress_rust_from_scratch
1:
    slli t5, a0, 52
    srli t5, t5, 52
    sub t0, a0, t5
    ld t4, {ctx_user_va_page}(t6)
    beq t0, t4, 2f
    ld t4, {ctx_user2_va_page}(t6)
    bne t0, t4, .Lexpress_rust_from_scratch
2:
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    li a0, 0
    j .Lasm_express_done
.Ltry_asm_futex_wait:
    bnez a3, .Luser_full_from_scratch
    csrr t0, scause
    li t1, 8
    bne t0, t1, .Luser_full_from_scratch
    la t6, EXPRESS_ASM_CTX
    lbu t1, {ctx_enabled}(t6)
    beqz t1, .Luser_full_from_scratch
    ld t1, {ctx_budget}(t6)
    ld t2, {ctx_heavy_step}(t6)
    bleu t1, t2, .Luser_full_from_scratch
    slli t5, a0, 52
    srli t5, t5, 52
    sub t0, a0, t5
    ld t4, {ctx_user_va_page}(t6)
    bne t0, t4, 3f
    ld t4, {ctx_user_pa_rw}(t6)
    j 4f
3:
    ld t4, {ctx_user2_va_page}(t6)
    bne t0, t4, .Luser_full_from_scratch
    ld t4, {ctx_user2_pa_rw}(t6)
4:
    andi t4, t4, -2
    add t4, t4, t5
    lwu t0, 0(t4)
    slli t3, a2, 32
    srli t3, t3, 32
    beq t0, t3, .Luser_full_from_scratch
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    li a0, -11
    j .Lasm_express_done
.Ltry_asm_clock:
    .option push
    .option arch, +m
    # Pure-assembly express lane for clock_gettime(113) and gettimeofday(169)
    # when the 8B-aligned user output page hits `EXPRESS_ASM_CTX.clock_va_page`.
    # Falls back to `.Lexpress_rust_from_scratch` on first page miss or edge cases.
    csrr t0, scause
    li t1, 8
    bne t0, t1, .Luser_full_from_scratch
    la t6, EXPRESS_ASM_CTX
    lbu t1, {ctx_enabled}(t6)
    beqz t1, .Luser_full_from_scratch
    lbu t1, {ctx_stride}(t6)
    addi t1, t1, 1
    andi t1, t1, 255
    sb t1, {ctx_stride}(t6)
    beqz t1, .Luser_full_from_scratch
    la t3, CLOCK_ASM_CTX
    ld t4, {clk_tick_ns}(t3)
    beqz t4, .Lexpress_rust_from_scratch
    li t0, 113
    bne a7, t0, .Lasm_gtod_prep
    slli t0, a0, 32
    srli t0, t0, 32
    li t1, 9
    bgtu t0, t1, .Lexpress_rust_from_scratch
    mv t5, a1
    # Realtime clock IDs: 0, 5, 8 (bitmask 0x121).
    li t1, 0x121
    srl t1, t1, t0
    andi t2, t1, 1
    j .Lasm_clock_check_dst
.Lasm_gtod_prep:
    bnez a1, .Lexpress_rust_from_scratch
    mv t5, a0
    li t2, 1
.Lasm_clock_check_dst:
    andi t0, t5, 7
    bnez t0, .Lexpress_rust_from_scratch
    slli t0, t5, 52
    srli t0, t0, 52
    li t1, 4080
    bgtu t0, t1, .Lexpress_rust_from_scratch
    sub t1, t5, t0
    ld a5, {ctx_clock_va_page}(t6)
    bne t1, a5, .Lexpress_rust_from_scratch
    ld a5, {ctx_clock_pa_rw}(t6)
    andi t1, a5, 1
    beqz t1, .Lexpress_rust_from_scratch
    addi a5, a5, -1
    add t5, a5, t0
    rdtime t0
    ld a6, {clk_freq}(t3)
    beqz t2, .Lasm_clock_mono
    lbu t1, {clk_rt_valid}(t3)
    beqz t1, .Lasm_clock_mono
    ld t1, {clk_rt_tick}(t3)
    bltu t0, t1, .Lexpress_rust_from_scratch
    sub t0, t0, t1
    divu t1, t0, a6
    remu t0, t0, a6
    mul t0, t0, t4
    ld a5, {clk_rt_sec}(t3)
    add t1, t1, a5
    ld a5, {clk_rt_ns}(t3)
    add t0, t0, a5
    li a5, 1000000000
    bltu t0, a5, .Lasm_clock_store
    sub t0, t0, a5
    addi t1, t1, 1
    j .Lasm_clock_store
.Lasm_clock_mono:
    ld t1, {clk_origin}(t3)
    bltu t0, t1, .Lexpress_rust_from_scratch
    sub t0, t0, t1
    divu t1, t0, a6
    remu t0, t0, a6
    mul t0, t0, t4
.Lasm_clock_store:
    li a5, 169
    bne a7, a5, 1f
    li a5, 1000
    divu t0, t0, a5
1:
    sd t1, 0(t5)
    sd t0, 8(t5)
    li a0, 0
    j .Lasm_express_done
    .option pop
.Ltry_id_sys:
    csrr t0, scause
    li t1, 8
    bne t0, t1, .Luser_full_from_scratch
    la t6, EXPRESS_ASM_CTX
    lbu t1, {ctx_enabled}(t6)
    beqz t1, .Luser_full_from_scratch
    # Every 256th express call falls through to full trap for watchdog check.
    # Must not drain `ctx_budget`, because `try_fast_id_syscall` does not refill it.
    lbu t1, {ctx_stride}(t6)
    addi t1, t1, 1
    andi t1, t1, 255
    sb t1, {ctx_stride}(t6)
    beqz t1, .Luser_full_from_scratch
    li t0, 173
    beq a7, t0, .Lasm_getppid
    li t0, 172
    beq a7, t0, .Lasm_getpid
    li t0, 178
    bne a7, t0, .Luser_full_from_scratch
    lwu a0, {ctx_cached_tid}(t6)
    j .Lasm_express_done
.Lasm_getppid:
    lwu a0, {ctx_cached_ppid}(t6)
    j .Lasm_express_done
.Lasm_getpid:
    lwu a0, {ctx_cached_pid}(t6)
    j .Lasm_express_done

.Lasm_fd_miss:
    # Fast-path hot 1..=8 byte empty-pipe writes (`lat_ctx` / `pipe_latency`)
    # and cached blocking pipe reads (supporting fd >= 64 in `lat_ctx 64/96`),
    # plus `/dev/null` write(64) and `/dev/zero` 1B read(63).
    li t0, 64
    beq a7, t0, .Lasm_check_pipe_write
    li t0, 63
    beq a7, t0, .Lasm_check_pipe_read
    li t0, 64
    bgeu t3, t0, .Lexpress_rust_from_scratch
    j .Lasm_check_non_ram
.Lasm_check_pipe_read:
    ld t4, {ctx_pipe_r_fd}(t6)
    beq t3, t4, .Luser_full_from_scratch
    li t0, 64
    bgeu t3, t0, .Lexpress_rust_from_scratch
    j .Lasm_check_zero_read
.Lasm_check_pipe_write:
    ld t4, {ctx_pipe_w_fd}(t6)
    bne t3, t4, 9f
    # Matched hot small-pipe write fd: require count in 1..=8, budget > pipe_w_cost,
    # single-page cached readable user buffer, live readers, empty non-COW ring.
    beqz a2, .Lexpress_rust_from_scratch
    li t0, 8
    bgtu a2, t0, .Lexpress_rust_from_scratch
    ld t4, {ctx_pipe_w_cost}(t6)
    bleu t1, t4, .Luser_full_from_scratch
    slli t5, a1, 52
    srli t5, t5, 52
    add a5, t5, a2
    li a6, 4096
    bgtu a5, a6, .Lexpress_rust_from_scratch
    sub t0, a1, t5
    ld a6, {ctx_user_va_page}(t6)
    bne t0, a6, 1f
    ld a6, {ctx_user_pa_rw}(t6)
    j 2f
1:
    ld a6, {ctx_user2_va_page}(t6)
    bne t0, a6, .Lexpress_rust_from_scratch
    ld a6, {ctx_user2_pa_rw}(t6)
2:
    ld t0, {ctx_pipe_w_readers_ptr}(t6)
    ld t0, 0(t0)
    beqz t0, .Lexpress_rust_from_scratch
    ld t0, {ctx_pipe_w_cow_ptr}(t6)
    ld t0, 0(t0)
    bnez t0, .Lexpress_rust_from_scratch
    ld t0, {ctx_pipe_w_len_ptr}(t6)
    ld a5, 0(t0)
    bnez a5, .Lexpress_rust_from_scratch
    # Commit point: copy 1..=8 bytes from `(a6 & !1) + t5` into `pipe_w_buf`.
    andi a6, a6, -2
    add t3, a6, t5
    ld a5, {ctx_pipe_w_buf}(t6)
    li t5, 4
    bne a2, t5, 3f
    andi t5, t3, 3
    bnez t5, 4f
    lwu t5, 0(t3)
    sw t5, 0(a5)
    j 6f
3:
    li t5, 1
    bne a2, t5, 4f
    lbu t5, 0(t3)
    sb t5, 0(a5)
    j 6f
4:
    mv t5, a2
5:
    lbu a6, 0(t3)
    sb a6, 0(a5)
    addi t3, t3, 1
    addi a5, a5, 1
    addi t5, t5, -1
    bnez t5, 5b
6:
    ld a5, {ctx_pipe_w_head_ptr}(t6)
    sd zero, 0(a5)
    sd a2, 0(t0)
    # Swap `read_waiter` with NO_WAITER (0xffff); record wakeup if `< 0x8000`.
    ld a5, {ctx_pipe_w_waiter_ptr}(t6)
    lhu t5, 0(a5)
    li a6, 0xffff
    sh a6, 0(a5)
    sub t1, t1, t4
    li a6, 0x8000
    bgeu t5, a6, 7f
    la a5, IO_WAKE_HINT
    sh t5, 0(a5)
    lbu t5, {ctx_pipe_w_single_waiter}(t6)
    beqz t5, 7f
    li a6, 63
    bleu t1, a6, 7f
    mv t1, a6
7:
    sd t1, {ctx_budget}(t6)
    mv a0, a2
    j .Lasm_express_done
9:
    li t0, 64
    bgeu t3, t0, .Lexpress_rust_from_scratch
    j .Lasm_check_null_write
.Lasm_check_non_ram:
    ld t4, {ctx_non_ram_fd_mask}(t6)
    srl t4, t4, t3
    andi t4, t4, 1
    bnez t4, .Luser_full_from_scratch
    j .Lexpress_rust_from_scratch
.Lasm_check_null_write:
    ld t4, {ctx_null_write_fd_mask}(t6)
    srl t4, t4, t3
    andi t4, t4, 1
    beqz t4, .Lasm_check_non_ram
    beqz a2, .Luser_full_from_scratch
    li t0, 4096
    bgtu a2, t0, .Luser_full_from_scratch
    slli t5, a1, 52
    srli t5, t5, 52
    add a5, t5, a2
    bgtu a5, t0, .Luser_full_from_scratch
    sub t0, a1, t5
    ld a6, {ctx_user_va_page}(t6)
    bne t0, a6, .Lexpress_rust_from_scratch
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    mv a0, a2
    j .Lasm_express_done
.Lasm_check_zero_read:
    ld t4, {ctx_zero_read_fd_mask}(t6)
    srl t4, t4, t3
    andi t4, t4, 1
    beqz t4, .Lasm_check_non_ram
    li t0, 1
    bne a2, t0, .Luser_full_from_scratch
    slli t5, a1, 52
    srli t5, t5, 52
    sub t0, a1, t5
    ld a6, {ctx_user_va_page}(t6)
    bne t0, a6, 3f
    ld a6, {ctx_user_pa_rw}(t6)
    j 4f
3:
    ld a6, {ctx_user2_va_page}(t6)
    bne t0, a6, .Lexpress_rust_from_scratch
    ld a6, {ctx_user2_pa_rw}(t6)
4:
    andi t0, a6, 1
    beqz t0, .Lexpress_rust_from_scratch
    addi a6, a6, -1
    add a6, a6, t5
    sb zero, 0(a6)
    sub t1, t1, t2
    sd t1, {ctx_budget}(t6)
    li a0, 1
    j .Lasm_express_done

.Lexpress_rust_from_scratch:
    # Rust express fallback for 62..=70: 9 scratch regs are saved; save the
    # remaining 9 caller-saved/gp/tp regs + user sp, clear sscratch=0, restore
    # kernel gp/tp, and call `riscv64_express_io(a0..a3, nr)`.
    sd ra, 1*8(sp)
    sd gp, 3*8(sp)
    sd tp, 4*8(sp)
    sd a0, 10*8(sp)
    sd a1, 11*8(sp)
    sd a2, 12*8(sp)
    sd a3, 13*8(sp)
    sd a4, 14*8(sp)
    sd a7, 17*8(sp)
    csrr t1, sscratch
    sd t1, 2*8(sp)
    csrw sscratch, zero
    .if {per_cpu}
    addi t1, sp, {frame_size}+{cpu_entry}
    .else
    la t1, RISCV64_USER_ENTRY_CONTEXT
    .endif
    ld t1, 0(t1)
    ld gp, {kernel_gp}(t1)
    ld tp, {kernel_tp}(t1)
    ld a5, 15*8(sp)
    mv a6, a7
    call riscv64_express_io
.Lexpress_rust_done:
    beqz a1, .Lexpress_fallback
.Lexpress_rust_hit:
    # Rust express HIT: advance sepc by 4, re-arm sscratch from sp+frame_size,
    # restore caller-saved regs (keeping a0 = syscall return value), and sret.
    csrr t0, sepc
    addi t0, t0, 4
    csrw sepc, t0
    addi t2, sp, {frame_size}
    csrw sscratch, t2
    ld ra, 1*8(sp)
    ld gp, 3*8(sp)
    ld tp, 4*8(sp)
    ld t0, 5*8(sp)
    ld t1, 6*8(sp)
    ld t2, 7*8(sp)
    ld a1, 11*8(sp)
    ld a2, 12*8(sp)
    ld a3, 13*8(sp)
    ld a4, 14*8(sp)
    ld a5, 15*8(sp)
    ld a6, 16*8(sp)
    ld a7, 17*8(sp)
    ld t3, 28*8(sp)
    ld t4, 29*8(sp)
    ld t5, 30*8(sp)
    ld t6, 31*8(sp)
    ld sp, 2*8(sp)
    sret
.Lexpress_fallback:
    # Express fallback: callee-saved s0..s11 are untouched (preserved by C ABI),
    # user sp and caller-saved regs are already in TrapFrame, sscratch is 0,
    # and kernel gp/tp are already installed. Complete TrapFrame and dispatch.
    sd zero, 0*8(sp)
    sd s0, 8*8(sp)
    sd s1, 9*8(sp)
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
    csrr t0, sstatus
    sd t0, {sstatus}(sp)
    csrr t0, sepc
    sd t0, {sepc}(sp)
    csrr t0, scause
    sd t0, {scause}(sp)
    csrr t0, stval
    sd t0, {stval}(sp)
    j .Lcall_handler
.Luser_full_from_scratch:
    # Non-express user trap (or watchdog stride / budget exhaustion): 9 scratch
    # regs are saved; save all remaining GPRs and CSRs and enter full handler.
    sd zero, 0*8(sp)
    sd ra, 1*8(sp)
    sd gp, 3*8(sp)
    sd tp, 4*8(sp)
    sd s0, 8*8(sp)
    sd s1, 9*8(sp)
    sd a0, 10*8(sp)
    sd a1, 11*8(sp)
    sd a2, 12*8(sp)
    sd a3, 13*8(sp)
    sd a4, 14*8(sp)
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
    csrr t0, scause
    sd t0, {scause}(sp)
    csrr t0, sstatus
    sd t0, {sstatus}(sp)
    csrr t0, sepc
    sd t0, {sepc}(sp)
    csrr t0, stval
    sd t0, {stval}(sp)
    csrr t0, sscratch
    sd t0, 2*8(sp)
    .if {per_cpu}
    addi t1, sp, {frame_size}+{cpu_entry}
    .else
    la t1, RISCV64_USER_ENTRY_CONTEXT
    .endif
    ld t1, 0(t1)
    ld gp, {kernel_gp}(t1)
    ld tp, {kernel_tp}(t1)
    csrw sscratch, zero
    j .Lcall_handler
.Lsupervisor_stack:
    # Supervisor mode: undo the swap, so the frame is built below the current
    # kernel stack pointer. A nested trap therefore never reuses the frame
    # region of a trap that is still live.
    csrrw sp, sscratch, sp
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
    csrr t0, sstatus
    sd t0, {sstatus}(sp)
    csrr t0, sepc
    sd t0, {sepc}(sp)
    csrr t0, scause
    sd t0, {scause}(sp)
    csrr t0, stval
    sd t0, {stval}(sp)
    addi t0, sp, {frame_size}
    sd t0, 2*8(sp)
    csrw sscratch, zero
    j .Lcall_handler
.Ltry_fast_sig_trap:
    # Direct full-frame fast signal trap for kill(129), tgkill(131), and
    # rt_sigreturn(139): saves the identical TrapFrame as `.Luser_full_from_scratch`
    # and calls `riscv64_fast_sig_trap` directly, bypassing `riscv64_trap_handler`.
    csrr t0, scause
    li t1, 8
    bne t0, t1, .Luser_full_from_scratch
    sd zero, 0*8(sp)
    sd ra, 1*8(sp)
    sd gp, 3*8(sp)
    sd tp, 4*8(sp)
    sd s0, 8*8(sp)
    sd s1, 9*8(sp)
    sd a0, 10*8(sp)
    sd a1, 11*8(sp)
    sd a2, 12*8(sp)
    sd a3, 13*8(sp)
    sd a4, 14*8(sp)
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
    sd t0, {scause}(sp)
    csrr t0, sstatus
    sd t0, {sstatus}(sp)
    csrr t0, sepc
    sd t0, {sepc}(sp)
    csrr t0, stval
    sd t0, {stval}(sp)
    csrr t0, sscratch
    sd t0, 2*8(sp)
    .if {per_cpu}
    addi t1, sp, {frame_size}+{cpu_entry}
    .else
    la t1, RISCV64_USER_ENTRY_CONTEXT
    .endif
    ld t1, 0(t1)
    ld gp, {kernel_gp}(t1)
    ld tp, {kernel_tp}(t1)
    csrw sscratch, zero
    mv a0, sp
    call riscv64_fast_sig_trap
    beqz a0, .Lresume_no_sstatus
    addi a0, a0, -1
    beqz a0, .Lterminate
    addi a0, a0, -1
    beqz a0, .Lresume_with_sstatus
    j .Lcall_handler
.Lcall_handler:
    mv a0, sp
    call riscv64_trap_handler
    # a0 selects the outcome: 0 resumes with unchanged sstatus, 1 terminates and
    # unwinds to kernel, 2 resumes after updating sstatus (lazy FP activation).
    beqz a0, .Lresume_no_sstatus
    addi a0, a0, -1
    beqz a0, .Lterminate
.Lresume_with_sstatus:
    ld t1, {sstatus}(sp)
    csrw sstatus, t1
.Lresume_no_sstatus:
    # Resume: restore sepc, re-arm user trap stack from sp+frame_size, restore GPRs, and sret.
    ld t1, {sepc}(sp)
    csrw sepc, t1
    addi t2, sp, {frame_size}
    csrw sscratch, t2
    ld ra, 1*8(sp)
    ld gp, 3*8(sp)
    ld tp, 4*8(sp)
    ld t0, 5*8(sp)
    ld t1, 6*8(sp)
    ld t2, 7*8(sp)
    ld s0, 8*8(sp)
    ld s1, 9*8(sp)
    ld a0, 10*8(sp)
    ld a1, 11*8(sp)
    ld a2, 12*8(sp)
    ld a3, 13*8(sp)
    ld a4, 14*8(sp)
    ld a5, 15*8(sp)
    ld a6, 16*8(sp)
    ld a7, 17*8(sp)
    ld s2, 18*8(sp)
    ld s3, 19*8(sp)
    ld s4, 20*8(sp)
    ld s5, 21*8(sp)
    ld s6, 22*8(sp)
    ld s7, 23*8(sp)
    ld s8, 24*8(sp)
    ld s9, 25*8(sp)
    ld s10, 26*8(sp)
    ld s11, 27*8(sp)
    ld t3, 28*8(sp)
    ld t4, 29*8(sp)
    ld t5, 30*8(sp)
    ld t6, 31*8(sp)
    # The stack pointer is restored last, because it is the frame base itself.
    ld sp, 2*8(sp)
    sret
.Lterminate:
    # The user program ended: restore the kernel context and continue in the
    # kernel, so the caller can reclaim the user mappings.
    j riscv64_unwind_to_kernel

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
