# SMP: trusted stack top = sp + frame_size. Never index by user tp.
.section .text.trap, "ax"
.balign 4096
.globl loongarch64_trap_entry
.type loongarch64_trap_entry, @function
# Contract: CSR_SAVE0 (0x30) is zero while executing in PLV0 (kernel), and holds
# the top of the active CPU trap stack while executing in PLV3 (user mode). Swapping
# $sp with SAVE0 distinguishes kernel traps ($sp becomes 0 -> restore $sp) from
# user traps ($sp switches to the private kernel trap stack without trusting $sp).
loongarch64_trap_entry:
    csrwr $sp, 0x30
    beqz $sp, .Lsupervisor_stack
    # PLV3 user origin: allocate TrapFrame on private trap stack and save ONLY 9
    # scratch registers ($r12..$r20 = $t0..$t8) first so the pure-assembly express
    # lane for hot regular RAM-file syscalls (`lseek`, single-page aligned `read`/
    # `pread64`/`write`/`pwrite64`) completes with zero callee-saved spills,
    # zero Rust calls, and zero `$tp`/`$r21`/`SAVE0` reload overhead.
    # Kernel code compiles soft-float, so EUEN stays untouched across RESUME traps.
    addi.d $sp, $sp, -{frame_size}
    st.d $r12, $sp, 12*8
    st.d $r13, $sp, 13*8
    st.d $r14, $sp, 14*8
    st.d $r15, $sp, 15*8
    st.d $r16, $sp, 16*8
    st.d $r17, $sp, 17*8
    st.d $r18, $sp, 18*8
    st.d $r19, $sp, 19*8
    st.d $r20, $sp, 20*8
    # Check syscall nr ($a7 = $r11) in 62..=70 FIRST (3 ALU insns, zero CSR read);
    # outside 62..=70 check identity syscalls (172/173/178) in 3 more ALU insns
    # before jumping to `.Luser_full_from_scratch` without reading `ESTAT`.
    addi.d $t1, $r11, -62
    li.d $t2, 8
    bltu $t2, $t1, .Lcheck_id_sys
    csrrd $t0, 0x5
    # Check Ecode == 11 (SYS) and no latched TI pending (ESTAT.IS[11] == 0).
    bstrpick.d $t1, $t0, 21, 16
    addi.d $t1, $t1, -11
    bnez $t1, .Luser_full_from_scratch
    andi $t1, $t0, 0x800
    bnez $t1, .Luser_full_from_scratch
    # Try pure-assembly express lane when armed.
    # Budget decrement (`budget_step >= 1` / `pipe_w_cost >= 1`) strictly bounds
    # every pure-asm return before a full-trap watchdog check; Rust fallbacks
    # check `watchdog::has_fatal_alarm()` directly.
    la.local $t6, EXPRESS_ASM_CTX
    ld.bu $t1, $t6, {ctx_enabled}
    beqz $t1, .Lexpress_rust_from_scratch
    # Enforce per-slice fairness budget before mutating state (`budget > step`).
    ld.d $t1, $t6, {ctx_budget}
    ld.d $t2, $t6, {ctx_budget_step}
    bgeu $t2, $t1, .Luser_full_from_scratch
    # Match 32-bit sign-extended fd ($r4) against hot cached regular RAM-file fd.
    slli.w $t3, $r4, 0
    ld.d $t4, $t6, {ctx_cached_fd}
    bne $t3, $t4, .Lasm_fd_miss
    # Direct ordered dispatch (zero indirect jump table / TB exit).
    li.d $t0, 63
    beq $r11, $t0, .Lasm_read
    li.d $t0, 64
    beq $r11, $t0, .Lasm_write
    li.d $t0, 62
    beq $r11, $t0, .Lasm_lseek
    li.d $t0, 66
    beq $r11, $t0, .Lasm_writev
    li.d $t0, 65
    beq $r11, $t0, .Lasm_readv
    li.d $t0, 67
    beq $r11, $t0, .Lasm_pread
    li.d $t0, 68
    beq $r11, $t0, .Lasm_pwrite
    b .Lexpress_rust_from_scratch

.Lasm_lseek:
    # lseek(fd=$r4, offset=$r5, whence=$r6): handle SEEK_SET(0) and SEEK_CUR(1).
    slli.w $t3, $r6, 0
    beqz $t3, .Lasm_lseek_set
    li.d $t4, 1
    bne $t3, $t4, .Lexpress_rust_from_scratch
    ld.d $t4, $t6, {ctx_desc_offset_ptr}
    ld.d $t3, $t4, 0
    blt $t3, $zero, .Lexpress_rust_from_scratch
    # For cur in [0, i64::MAX] and any i64 off, `next < 0` iff overflow or < 0.
    add.d $t0, $t3, $r5
    blt $t0, $zero, .Lexpress_rust_from_scratch
    st.d $t0, $t4, 0
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    move $r4, $t0
    b .Lasm_express_done
.Lasm_lseek_set:
    blt $r5, $zero, .Lexpress_rust_from_scratch
    ld.d $t4, $t6, {ctx_desc_offset_ptr}
    st.d $r5, $t4, 0
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    move $r4, $r5
    b .Lasm_express_done

.Lasm_pread:
    move $t3, $r7
    blt $t3, $zero, .Lexpress_rust_from_scratch
    b .Lasm_read_common
.Lasm_read:
    ld.d $t4, $t6, {ctx_desc_offset_ptr}
    ld.d $t3, $t4, 0
.Lasm_read_common:
    # Require readable fd (flags & 3 != O_WRONLY), non-zero 128B-multiple count,
    # 8B-aligned single-page user & file range wholly within current file_len.
    ld.wu $t0, $t6, {ctx_flags}
    andi $t0, $t0, 3
    li.d $t4, 1
    beq $t0, $t4, .Lexpress_rust_from_scratch
    beqz $r6, .Lexpress_rust_from_scratch
    andi $t0, $r6, 127
    bnez $t0, .Lexpress_rust_from_scratch
    add.d $t4, $t3, $r6
    bltu $t4, $t3, .Lexpress_rust_from_scratch
    ld.d $t5, $t6, {ctx_file_len_ptr}
    ld.d $t5, $t5, 0
    bltu $t5, $t4, .Lexpress_rust_from_scratch
    or $t5, $r5, $t3
    andi $t5, $t5, 7
    bnez $t5, .Lexpress_rust_from_scratch
    bstrpick.d $t5, $r5, 11, 0
    add.d $t7, $t5, $r6
    li.d $t8, 4096
    bltu $t8, $t7, .Lexpress_rust_from_scratch
    bstrpick.d $t7, $t3, 11, 0
    add.d $t0, $t7, $r6
    bltu $t8, $t0, .Lexpress_rust_from_scratch
    sub.d $t0, $r5, $t5
    ld.d $t8, $t6, {ctx_user_va_page}
    bne $t0, $t8, 3f
    ld.d $t8, $t6, {ctx_user_pa_rw}
    b 4f
3:
    ld.d $t8, $t6, {ctx_user2_va_page}
    bne $t0, $t8, .Lexpress_rust_from_scratch
    ld.d $t8, $t6, {ctx_user2_pa_rw}
4:
    andi $t0, $t8, 1
    beqz $t0, .Lexpress_rust_from_scratch
    # Committed read hit: charge budget, advance fd offset if `read`, copy inline.
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    li.d $t0, 63
    bne $r11, $t0, 1f
    ld.d $t1, $t6, {ctx_desc_offset_ptr}
    st.d $t4, $t1, 0
1:
    addi.d $t8, $t8, -1
    add.d $t4, $t8, $t5
    srli.d $t0, $t3, 12
    slli.d $t0, $t0, 3
    ld.d $t1, $t6, {ctx_file_ptrs}
    add.d $t1, $t1, $t0
    ld.d $t1, $t1, 0
    add.d $t3, $t1, $t7
    move $t7, $r6
    b .Lasm_copy_aligned_128

.Lasm_pwrite:
    move $t3, $r7
    blt $t3, $zero, .Lexpress_rust_from_scratch
    b .Lasm_write_common
.Lasm_write:
    ld.d $t4, $t6, {ctx_desc_offset_ptr}
    ld.d $t3, $t4, 0
.Lasm_write_common:
    # Require writable non-O_APPEND fd, mtime already synced for this slice,
    # non-zero 128B-multiple 8B-aligned single-page overwrite or in-page append.
    ld.wu $t0, $t6, {ctx_flags}
    andi $t4, $t0, 3
    beqz $t4, .Lexpress_rust_from_scratch
    andi $t4, $t0, 0x400
    bnez $t4, .Lexpress_rust_from_scratch
    ld.bu $t0, $t6, {ctx_mtime_synced}
    beqz $t0, .Lexpress_rust_from_scratch
    beqz $r6, .Lexpress_rust_from_scratch
    add.d $t4, $t3, $r6
    bltu $t4, $t3, .Lexpress_rust_from_scratch
    blt $t4, $zero, .Lexpress_rust_from_scratch
    ld.d $t5, $t6, {ctx_fsize_limit}
    bltu $t5, $t4, .Lexpress_rust_from_scratch
    andi $t0, $r6, 127
    bnez $t0, .Lasm_write_cap_miss
    or $t5, $r5, $t3
    andi $t5, $t5, 7
    bnez $t5, .Lasm_write_cap_miss
    bstrpick.d $t5, $r5, 11, 0
    add.d $t7, $t5, $r6
    li.d $t8, 4096
    bltu $t8, $t7, .Lasm_write_check_8k
    bstrpick.d $t7, $t3, 11, 0
    add.d $t0, $t7, $r6
    bltu $t8, $t0, .Lasm_write_cap_miss
    # Validate file_len/file_cap read-only before matching user page slots.
    ld.d $t0, $t6, {ctx_file_len_ptr}
    ld.d $t8, $t0, 0
    bgeu $t8, $t4, 2f
    bne $t3, $t8, .Lexpress_rust_from_scratch
    ld.d $t8, $t6, {ctx_file_cap}
    bltu $t8, $t4, .Lasm_write_cap_miss
2:
    sub.d $t0, $r5, $t5
    ld.d $t8, $t6, {ctx_user_va_page}
    bne $t0, $t8, 3f
    ld.d $t8, $t6, {ctx_user_pa_rw}
    b .Lasm_write_commit
3:
    ld.d $t8, $t6, {ctx_user2_va_page}
    bne $t0, $t8, .Lexpress_rust_from_scratch
    ld.d $t8, $t6, {ctx_user2_pa_rw}
.Lasm_write_commit:
    # Committed write hit: charge budget, invalidate stat cache, grow file_len if appending, advance fd offset if `write`.
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    st.b $zero, $t6, {ctx_stat_valid}
    ld.d $t0, $t6, {ctx_file_len_ptr}
    ld.d $t1, $t0, 0
    bgeu $t1, $t4, 1f
    st.d $t4, $t0, 0
1:
    li.d $t0, 64
    bne $r11, $t0, 1f
    ld.d $t1, $t6, {ctx_desc_offset_ptr}
    st.d $t4, $t1, 0
1:
    srli.d $t0, $t3, 12
    slli.d $t0, $t0, 3
    ld.d $t1, $t6, {ctx_file_ptrs}
    add.d $t1, $t1, $t0
    ld.d $t1, $t1, 0
    add.d $t4, $t1, $t7
    bstrins.d $t8, $zero, 0, 0
    add.d $t3, $t8, $t5
    move $t7, $r6
    b .Lasm_copy_aligned_128

.Lasm_write_check_8k:
    # Pure-asm fast lane for page-aligned 8 KiB writes (`lmbench lmdd bs=8k`)
    # when both user pages hit the 2-slot user page cache (in either order).
    li.d $t0, 8192
    bne $r6, $t0, .Lasm_write_cap_miss
    bnez $t5, .Lasm_write_cap_miss
    bstrpick.d $t0, $t3, 11, 0
    bnez $t0, .Lasm_write_cap_miss
    ld.d $t0, $t6, {ctx_file_len_ptr}
    ld.d $t7, $t0, 0
    bgeu $t7, $t4, 1f
    bne $t3, $t7, .Lexpress_rust_from_scratch
    ld.d $t7, $t6, {ctx_file_cap}
    bltu $t7, $t4, .Lasm_write_cap_miss
1:
    add.d $t7, $r5, $t8
    ld.d $t0, $t6, {ctx_user_va_page}
    ld.d $t5, $t6, {ctx_user2_va_page}
    bne $r5, $t0, 2f
    bne $t7, $t5, .Lexpress_rust_from_scratch
    ld.d $t5, $t6, {ctx_user_pa_rw}
    ld.d $t7, $t6, {ctx_user2_pa_rw}
    b 3f
2:
    bne $r5, $t5, .Lexpress_rust_from_scratch
    bne $t7, $t0, .Lexpress_rust_from_scratch
    ld.d $t5, $t6, {ctx_user2_pa_rw}
    ld.d $t7, $t6, {ctx_user_pa_rw}
3:
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    st.b $zero, $t6, {ctx_stat_valid}
    ld.d $t0, $t6, {ctx_file_len_ptr}
    ld.d $t1, $t0, 0
    bgeu $t1, $t4, 4f
    st.d $t4, $t0, 0
4:
    li.d $t0, 64
    bne $r11, $t0, 5f
    ld.d $t1, $t6, {ctx_desc_offset_ptr}
    st.d $t4, $t1, 0
5:
    bstrins.d $t5, $zero, 0, 0
    bstrins.d $t7, $zero, 0, 0
    srli.d $t0, $t3, 12
    slli.d $t0, $t0, 3
    ld.d $t1, $t6, {ctx_file_ptrs}
    add.d $t1, $t1, $t0
    ld.d $t4, $t1, 0
    ld.d $t0, $t1, 8
    # Post-commit: {badv}/{estat} TrapFrame slots are dead on pure-asm return.
    st.d $t7, $sp, {badv}
    st.d $t0, $sp, {estat}
    move $t3, $t5
    li.d $t6, 2
    la.local $t0, LOONGARCH64_LASX_ENABLED
    ld.bu $t0, $t0, 0
    beqz $t0, 6f
    csrrd $t0, 0x2
    li.d $t1, 7
    csrwr $t1, 0x2
    beqz $t0, 10f
    movfr2gr.d $t1, $f0
10:
    li.d $t8, 4096
    add.d $t8, $t4, $t8
11:
    xvld $xr0, $t3, 0
    xvst $xr0, $t4, 0
    xvld $xr0, $t3, 32
    xvst $xr0, $t4, 32
    xvld $xr0, $t3, 64
    xvst $xr0, $t4, 64
    xvld $xr0, $t3, 96
    xvst $xr0, $t4, 96
    xvld $xr0, $t3, 128
    xvst $xr0, $t4, 128
    xvld $xr0, $t3, 160
    xvst $xr0, $t4, 160
    xvld $xr0, $t3, 192
    xvst $xr0, $t4, 192
    xvld $xr0, $t3, 224
    xvst $xr0, $t4, 224
    addi.d $t3, $t3, 256
    addi.d $t4, $t4, 256
    bltu $t4, $t8, 11b
    addi.d $t6, $t6, -1
    beqz $t6, 12f
    ld.d $t3, $sp, {badv}
    ld.d $t4, $sp, {estat}
    b 10b
12:
    beqz $t0, 13f
    movgr2fr.d $f0, $t1
13:
    csrwr $t0, 0x2
    b 8f
6:
    li.d $t8, 4096
    add.d $t8, $t4, $t8
7:
    ld.d $t0, $t3, 0
    ld.d $t1, $t3, 8
    ld.d $t2, $t3, 16
    ld.d $t5, $t3, 24
    st.d $t0, $t4, 0
    st.d $t1, $t4, 8
    st.d $t2, $t4, 16
    st.d $t5, $t4, 24
    ld.d $t0, $t3, 32
    ld.d $t1, $t3, 40
    ld.d $t2, $t3, 48
    ld.d $t5, $t3, 56
    st.d $t0, $t4, 32
    st.d $t1, $t4, 40
    st.d $t2, $t4, 48
    st.d $t5, $t4, 56
    ld.d $t0, $t3, 64
    ld.d $t1, $t3, 72
    ld.d $t2, $t3, 80
    ld.d $t5, $t3, 88
    st.d $t0, $t4, 64
    st.d $t1, $t4, 72
    st.d $t2, $t4, 80
    st.d $t5, $t4, 88
    ld.d $t0, $t3, 96
    ld.d $t1, $t3, 104
    ld.d $t2, $t3, 112
    ld.d $t5, $t3, 120
    st.d $t0, $t4, 96
    st.d $t1, $t4, 104
    st.d $t2, $t4, 112
    st.d $t5, $t4, 120
    ld.d $t0, $t3, 128
    ld.d $t1, $t3, 136
    ld.d $t2, $t3, 144
    ld.d $t5, $t3, 152
    st.d $t0, $t4, 128
    st.d $t1, $t4, 136
    st.d $t2, $t4, 144
    st.d $t5, $t4, 152
    ld.d $t0, $t3, 160
    ld.d $t1, $t3, 168
    ld.d $t2, $t3, 176
    ld.d $t5, $t3, 184
    st.d $t0, $t4, 160
    st.d $t1, $t4, 168
    st.d $t2, $t4, 176
    st.d $t5, $t4, 184
    ld.d $t0, $t3, 192
    ld.d $t1, $t3, 200
    ld.d $t2, $t3, 208
    ld.d $t5, $t3, 216
    st.d $t0, $t4, 192
    st.d $t1, $t4, 200
    st.d $t2, $t4, 208
    st.d $t5, $t4, 216
    ld.d $t0, $t3, 224
    ld.d $t1, $t3, 232
    ld.d $t2, $t3, 240
    ld.d $t5, $t3, 248
    st.d $t0, $t4, 224
    st.d $t1, $t4, 232
    st.d $t2, $t4, 240
    st.d $t5, $t4, 248
    addi.d $t3, $t3, 256
    addi.d $t4, $t4, 256
    bltu $t4, $t8, 7b
    addi.d $t6, $t6, -1
    beqz $t6, 8f
    ld.d $t3, $sp, {badv}
    ld.d $t4, $sp, {estat}
    b 6b
8:
    li.d $r4, 8192
    b .Lasm_express_done

.Lasm_write_cap_miss:
    # Pure-assembly fast lane for `pos == 0` writes (`lat_fs 1k/4k/10k`) into a
    # freshly created RAMFS file with pre-promoted `Inline` frames:
    # - Case A (`page_off + $r6 <= 4096`): single-page 128B-aligned copy from page 0.
    # - Case B (`page_off + $r6 > 4096`): copies real head page 0 (`c0 = 4096 - page_off`),
    #   zeroes page 0 tail (`min($r6, 4096) - c0`), and skips file pages 1..2 when
    #   `[va1, $r5+$r6) ⊆ [dz_va_lo, dz_va_hi)` and `file_zero_mask` proves them zeroed.
    bnez $t3, .Lexpress_rust_from_scratch
    ld.d $t0, $t6, {ctx_file_zero_cap}
    bltu $t0, $r6, .Lexpress_rust_from_scratch
    andi $t0, $r5, 7
    bnez $t0, .Lexpress_rust_from_scratch
    andi $t0, $r6, 127
    bnez $t0, .Lexpress_rust_from_scratch
    ld.d $t0, $t6, {ctx_file_len_ptr}
    ld.d $t5, $t0, 0
    bnez $t5, .Lexpress_rust_from_scratch
    bstrpick.d $t5, $r5, 11, 0
    sub.d $t4, $r5, $t5
    ld.d $t8, $t6, {ctx_user_va_page}
    bne $t4, $t8, 1f
    ld.d $t8, $t6, {ctx_user_pa_rw}
    b 2f
1:
    ld.d $t8, $t6, {ctx_user2_va_page}
    bne $t4, $t8, .Lexpress_rust_from_scratch
    ld.d $t8, $t6, {ctx_user2_pa_rw}
2:
    add.d $t7, $t5, $r6
    li.d $t3, 4096
    bltu $t3, $t7, .Lasm_write_zero_cross
    st.d $r6, $t0, 0
    st.d $zero, $t6, {ctx_file_zero_cap}
    st.b $zero, $t6, {ctx_stat_valid}
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    li.d $t0, 64
    bne $r11, $t0, 3f
    ld.d $t1, $t6, {ctx_desc_offset_ptr}
    st.d $r6, $t1, 0
3:
    ld.d $t1, $t6, {ctx_file_ptrs}
    ld.d $t4, $t1, 0
    bstrins.d $t8, $zero, 0, 0
    add.d $t3, $t8, $t5
    move $t7, $r6
    b .Lasm_copy_aligned_128

.Lasm_write_zero_cross:
    add.d $t7, $t4, $t3
    ld.d $t3, $t6, {ctx_dz_va_lo}
    bltu $t7, $t3, .Lexpress_rust_from_scratch
    add.d $t4, $r5, $r6
    bltu $t4, $r5, .Lexpress_rust_from_scratch
    ld.d $t3, $t6, {ctx_dz_va_hi}
    bltu $t3, $t4, .Lexpress_rust_from_scratch
    li.d $t3, 4096
    bgeu $t3, $r6, 4f
    li.d $t4, 8192
    li.d $t3, 2
    bgeu $t4, $r6, 3f
    li.d $t3, 6
3:
    ld.bu $t4, $t6, {ctx_file_zero_mask}
    and $t4, $t4, $t3
    bne $t4, $t3, .Lexpress_rust_from_scratch
4:
    st.d $r6, $t0, 0
    st.d $zero, $t6, {ctx_file_zero_cap}
    st.b $zero, $t6, {ctx_stat_valid}
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    li.d $t0, 64
    bne $r11, $t0, 5f
    ld.d $t1, $t6, {ctx_desc_offset_ptr}
    st.d $r6, $t1, 0
5:
    ld.d $t1, $t6, {ctx_file_ptrs}
    ld.d $t4, $t1, 0
    bstrins.d $t8, $zero, 0, 0
    add.d $t3, $t8, $t5
    li.d $t0, 4096
    sub.d $t5, $t0, $t5
    move $t7, $r6
    bgeu $t0, $t7, 6f
    move $t7, $t0
6:
    add.d $t8, $t4, $t7
    add.d $t7, $t4, $t5
    la.local $t0, LOONGARCH64_LASX_ENABLED
    ld.bu $t0, $t0, 0
    beqz $t0, 13f
    # Boot-probed LASX path: save/restore EUEN ($t0) and $f0 ($t1) iff EUEN != 0,
    # then copy head page 0 (`$t5` bytes) and zero tail (`$t4..$t8`) at 256 bits.
    csrrd $t0, 0x2
    li.d $t1, 7
    csrwr $t1, 0x2
    beqz $t0, 20f
    movfr2gr.d $t1, $f0
20:
    srli.d $t6, $t5, 7
    slli.d $t6, $t6, 7
    beqz $t6, 22f
    add.d $t2, $t4, $t6
21:
    xvld $xr0, $t3, 0
    xvst $xr0, $t4, 0
    xvld $xr0, $t3, 32
    xvst $xr0, $t4, 32
    xvld $xr0, $t3, 64
    xvst $xr0, $t4, 64
    xvld $xr0, $t3, 96
    xvst $xr0, $t4, 96
    addi.d $t3, $t3, 128
    addi.d $t4, $t4, 128
    bltu $t4, $t2, 21b
22:
    andi $t6, $t5, 96
    beqz $t6, 24f
    add.d $t2, $t4, $t6
23:
    xvld $xr0, $t3, 0
    xvst $xr0, $t4, 0
    addi.d $t3, $t3, 32
    addi.d $t4, $t4, 32
    bltu $t4, $t2, 23b
24:
    bgeu $t4, $t7, 25f
    ld.d $t2, $t3, 0
    st.d $t2, $t4, 0
    addi.d $t3, $t3, 8
    addi.d $t4, $t4, 8
    bltu $t4, $t7, 24b
25:
    xvxor.v $xr0, $xr0, $xr0
    sub.d $t5, $t8, $t4
    srli.d $t6, $t5, 7
    slli.d $t6, $t6, 7
    beqz $t6, 27f
    add.d $t2, $t4, $t6
26:
    xvst $xr0, $t4, 0
    xvst $xr0, $t4, 32
    xvst $xr0, $t4, 64
    xvst $xr0, $t4, 96
    addi.d $t4, $t4, 128
    bltu $t4, $t2, 26b
27:
    andi $t6, $t5, 96
    beqz $t6, 29f
    add.d $t2, $t4, $t6
28:
    xvst $xr0, $t4, 0
    addi.d $t4, $t4, 32
    bltu $t4, $t2, 28b
29:
    bgeu $t4, $t8, 30f
    st.d $zero, $t4, 0
    addi.d $t4, $t4, 8
    bltu $t4, $t8, 29b
30:
    beqz $t0, 31f
    movgr2fr.d $f0, $t1
31:
    csrwr $t0, 0x2
    b 12f
13:
    srli.d $t0, $t5, 5
    slli.d $t0, $t0, 5
    beqz $t0, 8f
    add.d $t2, $t4, $t0
7:
    ld.d $t0, $t3, 0
    ld.d $t1, $t3, 8
    ld.d $t5, $t3, 16
    ld.d $t6, $t3, 24
    st.d $t0, $t4, 0
    st.d $t1, $t4, 8
    st.d $t5, $t4, 16
    st.d $t6, $t4, 24
    addi.d $t3, $t3, 32
    addi.d $t4, $t4, 32
    bltu $t4, $t2, 7b
8:
    bgeu $t4, $t7, 9f
    ld.d $t0, $t3, 0
    st.d $t0, $t4, 0
    addi.d $t3, $t3, 8
    addi.d $t4, $t4, 8
    bltu $t4, $t7, 8b
9:
    sub.d $t5, $t8, $t4
    srli.d $t0, $t5, 6
    slli.d $t0, $t0, 6
    beqz $t0, 11f
    add.d $t2, $t4, $t0
10:
    st.d $zero, $t4, 0
    st.d $zero, $t4, 8
    st.d $zero, $t4, 16
    st.d $zero, $t4, 24
    st.d $zero, $t4, 32
    st.d $zero, $t4, 40
    st.d $zero, $t4, 48
    st.d $zero, $t4, 56
    addi.d $t4, $t4, 64
    bltu $t4, $t2, 10b
11:
    bgeu $t4, $t8, 12f
    st.d $zero, $t4, 0
    addi.d $t4, $t4, 8
    bltu $t4, $t8, 11b
12:
    move $r4, $r6
    b .Lasm_express_done

.Lasm_copy_aligned_128:
    # Inline 256B + optional 128B non-overlapping copy:
    # $t3 = src, $t4 = dst, $t7 = len (>= 128, % 128 == 0).
    # When boot-probed LASX is active, uses 256-bit `$xr0` (`xvld`/`xvst`) while
    # preserving `$f0` and `EUEN` when user scalar FP is live.
    la.local $t0, LOONGARCH64_LASX_ENABLED
    ld.bu $t0, $t0, 0
    beqz $t0, .Lasm_copy_scalar_128
    csrrd $t0, 0x2
    li.d $t1, 7
    csrwr $t1, 0x2
    beqz $t0, 1f
    movfr2gr.d $t1, $f0
1:
    srli.d $t6, $t7, 8
    slli.d $t6, $t6, 8
    beqz $t6, 3f
    add.d $t8, $t4, $t6
2:
    xvld $xr0, $t3, 0
    xvst $xr0, $t4, 0
    xvld $xr0, $t3, 32
    xvst $xr0, $t4, 32
    xvld $xr0, $t3, 64
    xvst $xr0, $t4, 64
    xvld $xr0, $t3, 96
    xvst $xr0, $t4, 96
    xvld $xr0, $t3, 128
    xvst $xr0, $t4, 128
    xvld $xr0, $t3, 160
    xvst $xr0, $t4, 160
    xvld $xr0, $t3, 192
    xvst $xr0, $t4, 192
    xvld $xr0, $t3, 224
    xvst $xr0, $t4, 224
    addi.d $t3, $t3, 256
    addi.d $t4, $t4, 256
    bltu $t4, $t8, 2b
3:
    andi $t6, $t7, 128
    beqz $t6, 4f
    xvld $xr0, $t3, 0
    xvst $xr0, $t4, 0
    xvld $xr0, $t3, 32
    xvst $xr0, $t4, 32
    xvld $xr0, $t3, 64
    xvst $xr0, $t4, 64
    xvld $xr0, $t3, 96
    xvst $xr0, $t4, 96
4:
    beqz $t0, 5f
    movgr2fr.d $f0, $t1
5:
    csrwr $t0, 0x2
    b .Lasm_copy_done
.Lasm_copy_scalar_128:
    srli.d $t6, $t7, 8
    slli.d $t6, $t6, 8
    beqz $t6, .Lasm_copy_128_tail
    add.d $t8, $t4, $t6
2:
    ld.d $t0, $t3, 0
    ld.d $t1, $t3, 8
    ld.d $t2, $t3, 16
    ld.d $t5, $t3, 24
    st.d $t0, $t4, 0
    st.d $t1, $t4, 8
    st.d $t2, $t4, 16
    st.d $t5, $t4, 24
    ld.d $t0, $t3, 32
    ld.d $t1, $t3, 40
    ld.d $t2, $t3, 48
    ld.d $t5, $t3, 56
    st.d $t0, $t4, 32
    st.d $t1, $t4, 40
    st.d $t2, $t4, 48
    st.d $t5, $t4, 56
    ld.d $t0, $t3, 64
    ld.d $t1, $t3, 72
    ld.d $t2, $t3, 80
    ld.d $t5, $t3, 88
    st.d $t0, $t4, 64
    st.d $t1, $t4, 72
    st.d $t2, $t4, 80
    st.d $t5, $t4, 88
    ld.d $t0, $t3, 96
    ld.d $t1, $t3, 104
    ld.d $t2, $t3, 112
    ld.d $t5, $t3, 120
    st.d $t0, $t4, 96
    st.d $t1, $t4, 104
    st.d $t2, $t4, 112
    st.d $t5, $t4, 120
    ld.d $t0, $t3, 128
    ld.d $t1, $t3, 136
    ld.d $t2, $t3, 144
    ld.d $t5, $t3, 152
    st.d $t0, $t4, 128
    st.d $t1, $t4, 136
    st.d $t2, $t4, 144
    st.d $t5, $t4, 152
    ld.d $t0, $t3, 160
    ld.d $t1, $t3, 168
    ld.d $t2, $t3, 176
    ld.d $t5, $t3, 184
    st.d $t0, $t4, 160
    st.d $t1, $t4, 168
    st.d $t2, $t4, 176
    st.d $t5, $t4, 184
    ld.d $t0, $t3, 192
    ld.d $t1, $t3, 200
    ld.d $t2, $t3, 208
    ld.d $t5, $t3, 216
    st.d $t0, $t4, 192
    st.d $t1, $t4, 200
    st.d $t2, $t4, 208
    st.d $t5, $t4, 216
    ld.d $t0, $t3, 224
    ld.d $t1, $t3, 232
    ld.d $t2, $t3, 240
    ld.d $t5, $t3, 248
    st.d $t0, $t4, 224
    st.d $t1, $t4, 232
    st.d $t2, $t4, 240
    st.d $t5, $t4, 248
    addi.d $t3, $t3, 256
    addi.d $t4, $t4, 256
    bltu $t4, $t8, 2b
.Lasm_copy_128_tail:
    andi $t6, $t7, 128
    beqz $t6, .Lasm_copy_done
    ld.d $t0, $t3, 0
    ld.d $t1, $t3, 8
    ld.d $t2, $t3, 16
    ld.d $t5, $t3, 24
    st.d $t0, $t4, 0
    st.d $t1, $t4, 8
    st.d $t2, $t4, 16
    st.d $t5, $t4, 24
    ld.d $t0, $t3, 32
    ld.d $t1, $t3, 40
    ld.d $t2, $t3, 48
    ld.d $t5, $t3, 56
    st.d $t0, $t4, 32
    st.d $t1, $t4, 40
    st.d $t2, $t4, 48
    st.d $t5, $t4, 56
    ld.d $t0, $t3, 64
    ld.d $t1, $t3, 72
    ld.d $t2, $t3, 80
    ld.d $t5, $t3, 88
    st.d $t0, $t4, 64
    st.d $t1, $t4, 72
    st.d $t2, $t4, 80
    st.d $t5, $t4, 88
    ld.d $t0, $t3, 96
    ld.d $t1, $t3, 104
    ld.d $t2, $t3, 112
    ld.d $t5, $t3, 120
    st.d $t0, $t4, 96
    st.d $t1, $t4, 104
    st.d $t2, $t4, 112
    st.d $t5, $t4, 120
.Lasm_copy_done:
    move $r4, $t7

.Lasm_express_done:
    # Pure-asm HIT: advance ERA by 4, restore 9 scratch regs, swap $sp back with
    # SAVE0 (which still holds user $sp -> re-arms trap stack top), and ertn.
    csrrd $t0, 0x6
    addi.d $t0, $t0, 4
    csrwr $t0, 0x6
    ld.d $r12, $sp, 12*8
    ld.d $r13, $sp, 13*8
    ld.d $r14, $sp, 14*8
    ld.d $r15, $sp, 15*8
    ld.d $r16, $sp, 16*8
    ld.d $r17, $sp, 17*8
    ld.d $r18, $sp, 18*8
    ld.d $r19, $sp, 19*8
    ld.d $r20, $sp, 20*8
    addi.d $sp, $sp, {frame_size}
    csrwr $sp, 0x30
    ertn

.Lasm_writev:
    # Pure-asm musl stdio writev(fd, iov, 2) fast lane when iov[0].len == 0
    # and iov[1] is a single-page 128B-multiple regular-RAM write.
    slli.w $t0, $r6, 0
    li.d $t3, 2
    bne $t0, $t3, .Lexpress_rust_from_scratch
    andi $t0, $r5, 7
    bnez $t0, .Lexpress_rust_from_scratch
    bstrpick.d $t5, $r5, 11, 0
    li.d $t0, 4064
    bltu $t0, $t5, .Lexpress_rust_from_scratch
    sub.d $t0, $r5, $t5
    ld.d $t3, $t6, {ctx_iov_va_page}
    bne $t0, $t3, .Lexpress_rust_from_scratch
    ld.d $t3, $t6, {ctx_iov_pa}
    add.d $t3, $t3, $t5
    ld.d $t0, $t3, 8
    bnez $t0, .Lexpress_rust_from_scratch
    ld.d $t4, $t3, 16
    ld.d $t7, $t3, 24
    ld.wu $t0, $t6, {ctx_flags}
    andi $t3, $t0, 3
    beqz $t3, .Lexpress_rust_from_scratch
    andi $t3, $t0, 0x400
    bnez $t3, .Lexpress_rust_from_scratch
    ld.bu $t0, $t6, {ctx_mtime_synced}
    beqz $t0, .Lexpress_rust_from_scratch
    beqz $t7, .Lexpress_rust_from_scratch
    andi $t0, $t7, 127
    bnez $t0, .Lexpress_rust_from_scratch
    addi.d $t0, $t7, -1
    srli.d $t0, $t0, 12
    bnez $t0, .Lexpress_rust_from_scratch
    ld.d $t0, $t6, {ctx_desc_offset_ptr}
    ld.d $t3, $t0, 0
    add.d $t8, $t3, $t7
    bltu $t8, $t3, .Lexpress_rust_from_scratch
    blt $t8, $zero, .Lexpress_rust_from_scratch
    ld.d $t5, $t6, {ctx_fsize_limit}
    bltu $t5, $t8, .Lexpress_rust_from_scratch
    bstrpick.d $t5, $t4, 11, 0
    add.d $t0, $t5, $t7
    addi.d $t0, $t0, -1
    srli.d $t0, $t0, 12
    bnez $t0, .Lexpress_rust_from_scratch
    sub.d $t4, $t4, $t5
    ld.d $t0, $t6, {ctx_user_va_page}
    bne $t4, $t0, .Lexpress_rust_from_scratch
    bstrpick.d $t4, $t3, 11, 0
    add.d $t0, $t4, $t7
    addi.d $t0, $t0, -1
    srli.d $t0, $t0, 12
    bnez $t0, .Lexpress_rust_from_scratch
    ld.d $t0, $t6, {ctx_file_len_ptr}
    ld.d $t4, $t0, 0
    bgeu $t4, $t8, 1f
    bne $t3, $t4, .Lexpress_rust_from_scratch
    ld.d $t4, $t6, {ctx_file_cap}
    bltu $t4, $t8, .Lexpress_rust_from_scratch
    st.d $t8, $t0, 0
1:
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    st.b $zero, $t6, {ctx_stat_valid}
    ld.d $t1, $t6, {ctx_desc_offset_ptr}
    st.d $t8, $t1, 0
    srli.d $t0, $t3, 12
    slli.d $t0, $t0, 3
    ld.d $t1, $t6, {ctx_file_ptrs}
    add.d $t1, $t1, $t0
    ld.d $t1, $t1, 0
    bstrpick.d $t0, $t3, 11, 0
    add.d $t4, $t1, $t0
    ld.d $t8, $t6, {ctx_user_pa_rw}
    bstrins.d $t8, $zero, 0, 0
    add.d $t3, $t8, $t5
    b .Lasm_copy_aligned_128

.Lasm_readv:
    # Pure-asm musl stdio readv(fd, iov, 2) fast lane when iov[0].len == 0
    # and iov[1] is a single-page 128B-multiple regular-RAM read (LA64 supports
    # unaligned ld.d/st.d natively, so odd musl file offsets reuse the 256B loop).
    slli.w $t0, $r6, 0
    li.d $t3, 2
    bne $t0, $t3, .Lexpress_rust_from_scratch
    andi $t0, $r5, 7
    bnez $t0, .Lexpress_rust_from_scratch
    bstrpick.d $t5, $r5, 11, 0
    li.d $t0, 4064
    bltu $t0, $t5, .Lexpress_rust_from_scratch
    sub.d $t0, $r5, $t5
    ld.d $t3, $t6, {ctx_iov_va_page}
    bne $t0, $t3, .Lexpress_rust_from_scratch
    ld.d $t3, $t6, {ctx_iov_pa}
    add.d $t3, $t3, $t5
    ld.d $t0, $t3, 8
    bnez $t0, .Lexpress_rust_from_scratch
    ld.d $t4, $t3, 16
    ld.d $t7, $t3, 24
    ld.wu $t0, $t6, {ctx_flags}
    andi $t0, $t0, 3
    li.d $t3, 1
    beq $t0, $t3, .Lexpress_rust_from_scratch
    beqz $t7, .Lexpress_rust_from_scratch
    andi $t0, $t7, 127
    bnez $t0, .Lexpress_rust_from_scratch
    addi.d $t0, $t7, -1
    srli.d $t0, $t0, 12
    bnez $t0, .Lexpress_rust_from_scratch
    bstrpick.d $t5, $t4, 11, 0
    add.d $t0, $t5, $t7
    addi.d $t0, $t0, -1
    srli.d $t0, $t0, 12
    bnez $t0, .Lexpress_rust_from_scratch
    sub.d $t4, $t4, $t5
    ld.d $t0, $t6, {ctx_user_va_page}
    bne $t4, $t0, .Lexpress_rust_from_scratch
    ld.d $t4, $t6, {ctx_user_pa_rw}
    andi $t0, $t4, 1
    beqz $t0, .Lexpress_rust_from_scratch
    ld.d $t0, $t6, {ctx_desc_offset_ptr}
    ld.d $t3, $t0, 0
    add.d $t8, $t3, $t7
    bltu $t8, $t3, .Lexpress_rust_from_scratch
    ld.d $t0, $t6, {ctx_file_len_ptr}
    ld.d $t0, $t0, 0
    bltu $t0, $t8, .Lexpress_rust_from_scratch
    bstrpick.d $t0, $t3, 11, 0
    add.d $t0, $t0, $t7
    addi.d $t0, $t0, -1
    srli.d $t0, $t0, 12
    bnez $t0, .Lexpress_rust_from_scratch
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    ld.d $t1, $t6, {ctx_desc_offset_ptr}
    st.d $t8, $t1, 0
    addi.d $t4, $t4, -1
    add.d $t4, $t4, $t5
    srli.d $t0, $t3, 12
    slli.d $t0, $t0, 3
    ld.d $t1, $t6, {ctx_file_ptrs}
    add.d $t1, $t1, $t0
    ld.d $t1, $t1, 0
    bstrpick.d $t0, $t3, 11, 0
    add.d $t3, $t1, $t0
    b .Lasm_copy_aligned_128

.Lcheck_id_sys:
    # Unlink runs still check the full syscall number and enter
    # the same cause, flag and budget guards as the LUT path.
    li.d $t1, 35
    li.d $t0, 9
    beq $r11, $t1, .Ltry_express_fs_leaf
    # Keep 3-insn identity check (172..=178) first so `Simple syscall` stays minimal,
    # then O(1) LUT dispatch for non-I/O syscalls (< 296): 0 = full trap,
    # 1 = Rust express, 2 = pure-asm rt_sigprocmask(135),
    # 3 = pure-asm guarded futex(98), 4 = pure-asm clock_gettime/gettimeofday,
    # 5 = pure-asm cached fstat/newfstatat/statx,
    # 6 = pure-asm cached single-set all-regular pselect6(72).
    addi.d $t1, $r11, -172
    li.d $t2, 6
    bgeu $t2, $t1, .Ltry_id_sys
    li.d $t0, 296
    bgeu $r11, $t0, .Luser_full_from_scratch
    la.local $t0, EXPRESS_NON_IO_LUT
    ldx.bu $t0, $t0, $r11
    beqz $t0, .Luser_full_from_scratch
    li.d $t1, 9
    bgeu $t0, $t1, .Ltry_express_fs_leaf
    li.d $t1, 1
    beq $t0, $t1, .Ltry_fs_meta
    li.d $t1, 4
    beq $t0, $t1, .Ltry_asm_clock
    li.d $t1, 5
    beq $t0, $t1, .Ltry_asm_stat
    li.d $t1, 6
    beq $t0, $t1, .Ltry_asm_pselect6
    li.d $t1, 7
    beq $t0, $t1, .Ltry_asm_sigaction
    li.d $t1, 2
    beq $t0, $t1, .Ltry_asm_sigprocmask
    li.d $t1, 8
    beq $t0, $t1, .Ltry_fast_sig_trap
    b .Ltry_futex_guard
.Ltry_express_fs_leaf:
    # Direct 1-hop caller-saved Rust express leaves for unlinkat(35, flags==0 -> 9),
    # openat(56 -> 10), and close(57 -> 11). `budget` bounds calls (<= 4096) and
    # each Rust leaf checks `watchdog::has_fatal_alarm()`, so skipping `ctx_stride`
    # avoids wiping `SliceCache::parent_dir` every 256 calls.
    move $t2, $t0
    csrrd $t0, 0x5
    bstrpick.d $t1, $t0, 21, 16
    addi.d $t1, $t1, -11
    bnez $t1, .Luser_full_from_scratch
    andi $t1, $t0, 0x800
    bnez $t1, .Luser_full_from_scratch
    la.local $t6, EXPRESS_ASM_CTX
    li.d $t0, 9
    bne $t2, $t0, .Lfs_leaf_check_enabled
    bstrpick.d $t0, $r6, 31, 0
    bnez $t0, .Lfs_leaf_check_enabled
    la.local $t5, UNLINK_RUN_CTX
    ld.d $t1, $t5, {ur_limit}
    bnez $t1, .Lasm_unlink_run
.Lfs_leaf_check_enabled:
    ld.bu $t1, $t6, {ctx_enabled}
    beqz $t1, .Luser_full_from_scratch
    ld.d $t1, $t6, {ctx_budget}
    beqz $t1, .Luser_full_from_scratch
.Lfs_leaf_save_and_call:
    st.d $r1, $sp, 1*8
    st.d $r2, $sp, 2*8
    st.d $r4, $sp, 4*8
    st.d $r5, $sp, 5*8
    st.d $r6, $sp, 6*8
    st.d $r7, $sp, 7*8
    st.d $r8, $sp, 8*8
    st.d $r9, $sp, 9*8
    st.d $r10, $sp, 10*8
    st.d $r11, $sp, 11*8
    st.d $r21, $sp, 21*8
    csrrd $t1, 0x30
    st.d $t1, $sp, 3*8
    csrwr $zero, 0x30
    .if {per_cpu}
    addi.d $t1, $sp, {frame_size}+{cpu_entry}
    .else
    la.local $t1, LOONGARCH64_USER_ENTRY_CONTEXT
    .endif
    ld.d $t1, $t1, 0
    ld.d $r21, $t1, {kernel_r21}
    ld.d $r2, $t1, {kernel_tp}
    li.d $t0, 9
    bne $t2, $t0, 1f
    bstrpick.d $t0, $r6, 31, 0
    bnez $t0, 2f
    move $r4, $r5
    bl loongarch64_express_unlink
    bnez $r5, .Lexpress_rust_hit
    b .Lexpress_fs_leaf_miss
1:
    li.d $t0, 10
    bne $t2, $t0, 3f
    andi $t0, $r6, 0x40
    beqz $t0, 2f
    move $r4, $r5
    move $r5, $r6
    move $r6, $r7
    bl loongarch64_express_openat
    bnez $r5, .Lexpress_rust_hit
    b .Lexpress_fs_leaf_miss
3:
    bl loongarch64_express_close
    bnez $r5, .Lexpress_rust_hit
.Lexpress_fs_leaf_miss:
    ld.d $r4, $sp, 4*8
    ld.d $r5, $sp, 5*8
    ld.d $r6, $sp, 6*8
    ld.d $r7, $sp, 7*8
    ld.d $r8, $sp, 8*8
    ld.d $r9, $sp, 9*8
    ld.d $r10, $sp, 11*8
    bl loongarch64_express_io
    b .Lexpress_rust_done
2:
    move $r10, $r11
    bl loongarch64_express_io
    b .Lexpress_rust_done

.Lasm_unlink_run:
    # t1 holds the nonzero limit. Only done advances after a verified
    # syscall, including the final one. The next full entry commits it.
    # Unsigned subtraction excludes addresses below the page as well as
    # offsets lacking room for the prefix and both aligned tail loads.
    ld.d $t0, $t5, {ur_done}
    bgeu $t0, $t1, .Lfs_leaf_save_and_call
    ld.d $t1, $t6, {ctx_budget}
    ld.d $t3, $t6, {ctx_heavy_step}
    bgeu $t3, $t1, .Luser_full_from_scratch
    ld.d $t7, $t5, {ur_va_page}
    sub.d $t4, $r5, $t7
    ld.d $t8, $t5, {ur_max_offset}
    bltu $t8, $t4, .Lfs_leaf_save_and_call
    ld.d $t7, $t5, {ur_prefix_len}
    ld.d $t8, $t5, {ur_pa_page}
    add.d $t4, $t8, $t4
    addi.d $t8, $t5, {ur_prefix}
    # Compare four words at a time inside the same checked span.
    li.d $t3, 32
    bltu $t7, $t3, .Lur_la_short
.Lur_la_block:
    .irp off, 0, 8, 16, 24
    ld.d $t3, $t4, \off
    ld.d $t1, $t8, \off
    bne $t3, $t1, .Lfs_leaf_save_and_call
    .endr
    addi.d $t4, $t4, 32
    addi.d $t8, $t8, 32
    addi.d $t7, $t7, -32
    li.d $t3, 32
    bgeu $t7, $t3, .Lur_la_block
    beqz $t7, .Lur_la_tail
.Lur_la_short:
    # Compare 16 bytes per iteration. For a short last block the
    # final overlapping word ends exactly at the slash. Initial length
    # >= 8 and the two validated ranges both cover this word.
    li.d $t3, 16
    bltu $t7, $t3, .Lur_la_last
    ld.d $t3, $t4, 0
    ld.d $t1, $t8, 0
    bne $t3, $t1, .Lfs_leaf_save_and_call
    ld.d $t3, $t4, 8
    ld.d $t1, $t8, 8
    bne $t3, $t1, .Lfs_leaf_save_and_call
    addi.d $t4, $t4, 16
    addi.d $t8, $t8, 16
    addi.d $t7, $t7, -16
    beqz $t7, .Lur_la_tail
.Lur_la_last:
    li.d $t3, 8
    bgeu $t3, $t7, .Lur_la_overlap
    ld.d $t3, $t4, 0
    ld.d $t1, $t8, 0
    bne $t3, $t1, .Lfs_leaf_save_and_call
.Lur_la_overlap:
    add.d $t4, $t4, $t7
    add.d $t8, $t8, $t7
    ld.d $t3, $t4, -8
    ld.d $t1, $t8, -8
    bne $t3, $t1, .Lfs_leaf_save_and_call
.Lur_la_tail:
    ld.d $t3, $t4, 0
    slli.d $t7, $t0, 4
    add.d $t8, $t5, $t7
    ld.d $t7, $t8, {ur_table}
    ld.d $t8, $t8, {ur_table}+8
    xor $t3, $t3, $t7
    and $t3, $t3, $t8
    bnez $t3, .Lfs_leaf_save_and_call
    addi.d $t0, $t0, 1
    st.d $t0, $t5, {ur_done}
    ld.d $t1, $t6, {ctx_budget}
    ld.d $t3, $t6, {ctx_heavy_step}
    sub.d $t1, $t1, $t3
    st.d $t1, $t6, {ctx_budget}
    move $r4, $zero
    b .Lasm_express_done
.Ltry_fs_meta:
    csrrd $t0, 0x5
    # Check Ecode == 11 (SYS) and no latched TI pending (ESTAT.IS[11] == 0).
    bstrpick.d $t1, $t0, 21, 16
    addi.d $t1, $t1, -11
    bnez $t1, .Luser_full_from_scratch
    andi $t1, $t0, 0x800
    bnez $t1, .Luser_full_from_scratch
    la.local $t6, EXPRESS_ASM_CTX
    ld.bu $t1, $t6, {ctx_enabled}
    beqz $t1, .Luser_full_from_scratch
    ld.d $t1, $t6, {ctx_budget}
    beqz $t1, .Luser_full_from_scratch
    b .Lexpress_rust_from_scratch
.Ltry_asm_stat:
    # Pure-assembly cached stat lane for fstat(80), newfstatat(79), statx(291).
    csrrd $t0, 0x5
    bstrpick.d $t1, $t0, 21, 16
    addi.d $t1, $t1, -11
    bnez $t1, .Luser_full_from_scratch
    andi $t1, $t0, 0x800
    bnez $t1, .Luser_full_from_scratch
    la.local $t6, EXPRESS_ASM_CTX
    ld.bu $t1, $t6, {ctx_enabled}
    beqz $t1, .Luser_full_from_scratch
    ld.d $t1, $t6, {ctx_budget}
    ld.d $t2, $t6, {ctx_stat_step}
    bgeu $t2, $t1, .Luser_full_from_scratch
    ld.bu $t0, $t6, {ctx_stat_valid}
    beqz $t0, .Lexpress_rust_from_scratch
    la.local $t3, STAT_ASM_CTX
    li.d $t4, 80
    beq $r11, $t4, .Lasm_stat_fstat
    # Try Slot 1 (cached absolute path for newfstatat/statx).
    andi $t4, $t0, 2
    beqz $t4, .Lasm_stat_try_empty_fd
    ld.d $t4, $t3, {st_path_nr}
    bne $t4, $r11, .Lasm_stat_try_empty_fd
    ld.d $t4, $t3, {st_path_va}
    bne $t4, $r5, .Lasm_stat_try_empty_fd
    slli.w $t4, $r4, 0
    ld.d $t5, $t3, {st_path_dirfd}
    bne $t4, $t5, .Lasm_stat_try_empty_fd
    li.d $t4, 79
    beq $r11, $t4, .Lasm_stat_path_79
    bstrpick.d $t4, $r6, 31, 0
    ld.wu $t5, $t3, {st_path_flags}
    bne $t4, $t5, .Lasm_stat_try_empty_fd
    bstrpick.d $t4, $r7, 31, 0
    ld.wu $t5, $t3, {st_path_mask}
    bne $t4, $t5, .Lasm_stat_try_empty_fd
    move $t8, $r8
    li.d $t7, 256
    b .Lasm_stat_verify_path
.Lasm_stat_path_79:
    bstrpick.d $t4, $r7, 31, 0
    ld.wu $t5, $t3, {st_path_flags}
    bne $t4, $t5, .Lasm_stat_try_empty_fd
    move $t8, $r6
    li.d $t7, 128
.Lasm_stat_verify_path:
    # Verify every byte of the cached path (including NUL) in live user RAM.
    ld.d $t5, $t3, {st_path_pa_aligned}
    ld.d $t0, $t5, 0
    ld.d $t4, $t3, {st_path_mask0}
    and $t0, $t0, $t4
    ld.d $t4, $t3, {st_path_exp0}
    bne $t0, $t4, .Lexpress_rust_from_scratch
    ld.d $t0, $t5, 8
    ld.d $t4, $t3, {st_path_mask1}
    and $t0, $t0, $t4
    ld.d $t4, $t3, {st_path_exp1}
    bne $t0, $t4, .Lexpress_rust_from_scratch
    ld.d $t0, $t5, 16
    ld.d $t4, $t3, {st_path_mask2}
    and $t0, $t0, $t4
    ld.d $t4, $t3, {st_path_exp2}
    bne $t0, $t4, .Lexpress_rust_from_scratch
    ld.d $t4, $t3, {st_path_mask3}
    beqz $t4, 6f
    ld.d $t0, $t5, 24
    and $t0, $t0, $t4
    ld.d $t4, $t3, {st_path_exp3}
    bne $t0, $t4, .Lexpress_rust_from_scratch
    ld.d $t4, $t3, {st_path_mask4}
    beqz $t4, 6f
    ld.d $t0, $t5, 32
    and $t0, $t0, $t4
    ld.d $t4, $t3, {st_path_exp4}
    bne $t0, $t4, .Lexpress_rust_from_scratch
    ld.d $t4, $t3, {st_path_mask5}
    beqz $t4, 6f
    ld.d $t0, $t5, 40
    and $t0, $t0, $t4
    ld.d $t4, $t3, {st_path_exp5}
    bne $t0, $t4, .Lexpress_rust_from_scratch
6:
    addi.d $t3, $t3, {st_path_buf}
    b .Lasm_stat_resolve_dst
.Lasm_stat_fstat:
    andi $t4, $t0, 1
    beqz $t4, .Lexpress_rust_from_scratch
    ld.d $t4, $t3, {st_fd_nr}
    bne $t4, $r11, .Lexpress_rust_from_scratch
    slli.w $t4, $r4, 0
    ld.d $t5, $t3, {st_fd_cached}
    bne $t4, $t5, .Lexpress_rust_from_scratch
    move $t8, $r5
    li.d $t7, 128
    addi.d $t3, $t3, {st_fd_buf}
    b .Lasm_stat_resolve_dst
.Lasm_stat_try_empty_fd:
    andi $t4, $t0, 1
    beqz $t4, .Lexpress_rust_from_scratch
    ld.d $t4, $t3, {st_fd_nr}
    bne $t4, $r11, .Lexpress_rust_from_scratch
    slli.w $t4, $r4, 0
    ld.d $t5, $t3, {st_fd_cached}
    bne $t4, $t5, .Lexpress_rust_from_scratch
    ld.d $t4, $t3, {st_fd_empty_va}
    bne $t4, $r5, .Lexpress_rust_from_scratch
    ld.d $t5, $t3, {st_fd_empty_pa}
    ld.bu $t4, $t5, 0
    bnez $t4, .Lexpress_rust_from_scratch
    li.d $t4, 79
    beq $r11, $t4, .Lasm_stat_empty_79
    bstrpick.d $t4, $r6, 31, 0
    ld.wu $t5, $t3, {st_fd_flags}
    bne $t4, $t5, .Lexpress_rust_from_scratch
    bstrpick.d $t4, $r7, 31, 0
    ld.wu $t5, $t3, {st_fd_mask}
    bne $t4, $t5, .Lexpress_rust_from_scratch
    move $t8, $r8
    li.d $t7, 256
    addi.d $t3, $t3, {st_fd_buf}
    b .Lasm_stat_resolve_dst
.Lasm_stat_empty_79:
    bstrpick.d $t4, $r7, 31, 0
    ld.wu $t5, $t3, {st_fd_flags}
    bne $t4, $t5, .Lexpress_rust_from_scratch
    move $t8, $r6
    li.d $t7, 128
    addi.d $t3, $t3, {st_fd_buf}
.Lasm_stat_resolve_dst:
    beqz $t8, .Lexpress_rust_from_scratch
    andi $t0, $t8, 7
    bnez $t0, .Lexpress_rust_from_scratch
    bstrpick.d $t5, $t8, 11, 0
    add.d $t0, $t5, $t7
    li.d $t4, 4096
    bltu $t4, $t0, .Lexpress_rust_from_scratch
    sub.d $t0, $t8, $t5
    ld.d $t4, $t6, {ctx_user_va_page}
    bne $t0, $t4, 3f
    ld.d $t4, $t6, {ctx_user_pa_rw}
    b 4f
3:
    ld.d $t4, $t6, {ctx_user2_va_page}
    bne $t0, $t4, .Lexpress_rust_from_scratch
    ld.d $t4, $t6, {ctx_user2_pa_rw}
4:
    andi $t0, $t4, 1
    beqz $t0, .Lexpress_rust_from_scratch
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    addi.d $t4, $t4, -1
    add.d $t4, $t4, $t5
    add.d $t8, $t4, $t7
5:
    ld.d $t0, $t3, 0
    ld.d $t1, $t3, 8
    ld.d $t2, $t3, 16
    ld.d $t5, $t3, 24
    st.d $t0, $t4, 0
    st.d $t1, $t4, 8
    st.d $t2, $t4, 16
    st.d $t5, $t4, 24
    ld.d $t0, $t3, 32
    ld.d $t1, $t3, 40
    ld.d $t2, $t3, 48
    ld.d $t5, $t3, 56
    st.d $t0, $t4, 32
    st.d $t1, $t4, 40
    st.d $t2, $t4, 48
    st.d $t5, $t4, 56
    addi.d $t3, $t3, 64
    addi.d $t4, $t4, 64
    bltu $t4, $t8, 5b
    move $r4, $zero
    b .Lasm_express_done
.Ltry_asm_pselect6:
    # Pure-assembly express lane for repeated single-set all-regular pselect6(72).
    csrrd $t0, 0x5
    bstrpick.d $t1, $t0, 21, 16
    addi.d $t1, $t1, -11
    bnez $t1, .Luser_full_from_scratch
    andi $t1, $t0, 0x800
    bnez $t1, .Luser_full_from_scratch
    la.local $t6, EXPRESS_ASM_CTX
    ld.bu $t1, $t6, {ctx_enabled}
    beqz $t1, .Luser_full_from_scratch
    ld.d $t1, $t6, {ctx_budget}
    ld.d $t2, $t6, {ctx_stat_step}
    bgeu $t2, $t1, .Luser_full_from_scratch
    ld.bu $t0, $t6, {ctx_stat_valid}
    andi $t0, $t0, 4
    beqz $t0, .Lexpress_rust_from_scratch
    bnez $r7, .Lexpress_rust_from_scratch
    la.local $t3, SELECT_ASM_CTX
    slli.w $t0, $r4, 0
    ld.d $t4, $t3, {sel_nfds}
    bne $t0, $t4, .Lexpress_rust_from_scratch
    ld.d $t4, $t3, {sel_ts_va}
    bne $r8, $t4, .Lexpress_rust_from_scratch
    ld.d $t4, $t3, {sel_sig_va}
    bne $r9, $t4, .Lexpress_rust_from_scratch
    beqz $r9, 1f
    ld.d $t5, $t3, {sel_sig_pa}
    ld.d $t0, $t5, 0
    bnez $t0, .Lexpress_rust_from_scratch
1:
    beqz $r8, 2f
    ld.d $t5, $t3, {sel_ts_pa}
    ld.d $t0, $t5, 0
    blt $t0, $zero, .Lexpress_rust_from_scratch
    ld.d $t0, $t5, 8
    li.d $t4, 1000000000
    bgeu $t0, $t4, .Lexpress_rust_from_scratch
2:
    ld.bu $t0, $t3, {sel_set_is_write}
    bnez $t0, 3f
    bnez $r6, .Lexpress_rust_from_scratch
    move $t4, $r5
    b 4f
3:
    bnez $r5, .Lexpress_rust_from_scratch
    move $t4, $r6
4:
    ld.d $t5, $t3, {sel_set_va}
    bne $t4, $t5, .Lexpress_rust_from_scratch
    ld.d $t5, $t3, {sel_set_pa}
    ld.d $t0, $t5, 0
    ld.d $t4, $t3, {sel_w0}
    bne $t0, $t4, .Lexpress_rust_from_scratch
    ld.bu $t0, $t3, {sel_two_words}
    beqz $t0, 5f
    ld.d $t0, $t5, 8
    ld.d $t4, $t3, {sel_w1}
    bne $t0, $t4, .Lexpress_rust_from_scratch
    ld.d $t4, $t3, {sel_w1_out}
    st.d $t4, $t5, 8
    b 6f
5:
    ld.d $t4, $t3, {sel_w0_out}
    st.d $t4, $t5, 0
6:
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    ld.d $r4, $t3, {sel_ready_count}
    b .Lasm_express_done
.Ltry_asm_sigaction:
    # Pure-assembly express lane for single-threaded rt_sigaction(134)
    # installing a caught handler (handler >= 2) or querying oldact only.
    csrrd $t0, 0x5
    bstrpick.d $t1, $t0, 21, 16
    addi.d $t1, $t1, -11
    bnez $t1, .Luser_full_from_scratch
    andi $t1, $t0, 0x800
    bnez $t1, .Luser_full_from_scratch
    la.local $t6, EXPRESS_ASM_CTX
    ld.bu $t1, $t6, {ctx_enabled}
    beqz $t1, .Luser_full_from_scratch
    ld.d $t1, $t6, {ctx_budget}
    ld.d $t2, $t6, {ctx_stat_step}
    bgeu $t2, $t1, .Luser_full_from_scratch
    li.d $t0, 8
    bne $r7, $t0, .Lexpress_rust_from_scratch
    ld.d $t5, $t6, {ctx_sig_actions_ptr}
    beqz $t5, .Lexpress_rust_from_scratch
    slli.w $t0, $r4, 0
    addi.d $t3, $t0, -1
    li.d $t4, 64
    bgeu $t3, $t4, .Lexpress_rust_from_scratch
    # `$t5 = sig_actions_ptr + (signum - 1) * 24` (size_of::<SigAction>() == 24).
    slli.d $t4, $t3, 3
    add.d $t5, $t5, $t4
    slli.d $t4, $t4, 1
    add.d $t5, $t5, $t4
    move $t7, $zero
    beqz $r5, .Lasm_sa_check_old
    li.d $t4, 9
    beq $t0, $t4, .Lexpress_rust_from_scratch
    li.d $t4, 19
    beq $t0, $t4, .Lexpress_rust_from_scratch
    andi $t0, $r5, 7
    bnez $t0, .Lexpress_rust_from_scratch
    bstrpick.d $t4, $r5, 11, 0
    li.d $t0, 4072
    bltu $t0, $t4, .Lexpress_rust_from_scratch
    sub.d $t0, $r5, $t4
    ld.d $t7, $t6, {ctx_user_va_page}
    bne $t0, $t7, 1f
    ld.d $t7, $t6, {ctx_user_pa_rw}
    b 2f
1:
    ld.d $t7, $t6, {ctx_user2_va_page}
    bne $t0, $t7, .Lexpress_rust_from_scratch
    ld.d $t7, $t6, {ctx_user2_pa_rw}
2:
    bstrins.d $t7, $zero, 0, 0
    add.d $t7, $t7, $t4
    ld.d $t0, $t7, 0
    li.d $t4, 2
    bltu $t0, $t4, .Lexpress_rust_from_scratch
.Lasm_sa_check_old:
    move $t8, $zero
    beqz $r6, .Lasm_sa_commit
    andi $t0, $r6, 7
    bnez $t0, .Lexpress_rust_from_scratch
    bstrpick.d $t4, $r6, 11, 0
    li.d $t0, 4072
    bltu $t0, $t4, .Lexpress_rust_from_scratch
    sub.d $t0, $r6, $t4
    ld.d $t8, $t6, {ctx_user_va_page}
    bne $t0, $t8, 3f
    ld.d $t8, $t6, {ctx_user_pa_rw}
    b 4f
3:
    ld.d $t8, $t6, {ctx_user2_va_page}
    bne $t0, $t8, .Lexpress_rust_from_scratch
    ld.d $t8, $t6, {ctx_user2_pa_rw}
4:
    andi $t0, $t8, 1
    beqz $t0, .Lexpress_rust_from_scratch
    addi.d $t8, $t8, -1
    add.d $t8, $t8, $t4
.Lasm_sa_commit:
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    # Load incoming action before writing oldact so $r5 == $r6 aliasing is safe.
    beqz $t7, 5f
    ld.d $t1, $t7, 0
    ld.d $t2, $t7, 8
    ld.d $t3, $t7, 16
    li.d $t4, {unmaskable_sig_mask}
    andn $t3, $t3, $t4
5:
    beqz $t8, 6f
    ld.d $t0, $t5, 0
    ld.d $t4, $t5, 8
    ld.d $t6, $t5, 16
    st.d $t0, $t8, 0
    st.d $t4, $t8, 8
    st.d $t6, $t8, 16
6:
    beqz $t7, 7f
    st.d $t1, $t5, 0
    st.d $t2, $t5, 8
    st.d $t3, $t5, 16
7:
    move $r4, $zero
    b .Lasm_express_done
.Ltry_asm_sigprocmask:
    # Pure-assembly express lane for rt_sigprocmask(135) when no signals are
    # pending and 8B-aligned set/oldset hit the 2-slot user page cache.
    csrrd $t0, 0x5
    bstrpick.d $t1, $t0, 21, 16
    addi.d $t1, $t1, -11
    bnez $t1, .Luser_full_from_scratch
    andi $t1, $t0, 0x800
    bnez $t1, .Luser_full_from_scratch
    la.local $t6, EXPRESS_ASM_CTX
    ld.bu $t1, $t6, {ctx_enabled}
    beqz $t1, .Luser_full_from_scratch
    ld.d $t1, $t6, {ctx_budget}
    ld.d $t2, $t6, {ctx_heavy_step}
    bgeu $t2, $t1, .Luser_full_from_scratch
    li.d $t0, 8
    bne $r7, $t0, .Lexpress_rust_from_scratch
    ld.d $t0, $t6, {ctx_proc_sig_pending_ptr}
    beqz $t0, .Lexpress_rust_from_scratch
    ld.d $t0, $t0, 0
    bnez $t0, .Lexpress_rust_from_scratch
    ld.d $t0, $t6, {ctx_thread_sig_pending_ptr}
    beqz $t0, .Lexpress_rust_from_scratch
    ld.d $t0, $t0, 0
    bnez $t0, .Lexpress_rust_from_scratch
    ld.d $t5, $t6, {ctx_thread_sig_mask_ptr}
    beqz $t5, .Lexpress_rust_from_scratch
    # Read `set` ($r5) before writing `oldset` ($r6) so $r5 == $r6 aliasing works.
    beqz $r5, .Lasm_sig_check_old
    slli.w $t0, $r4, 0
    li.d $t4, 2
    bltu $t4, $t0, .Lexpress_rust_from_scratch
    andi $t0, $r5, 7
    bnez $t0, .Lexpress_rust_from_scratch
    bstrpick.d $t4, $r5, 11, 0
    sub.d $t0, $r5, $t4
    ld.d $t3, $t6, {ctx_user_va_page}
    bne $t0, $t3, 1f
    ld.d $t3, $t6, {ctx_user_pa_rw}
    b 2f
1:
    ld.d $t3, $t6, {ctx_user2_va_page}
    bne $t0, $t3, .Lexpress_rust_from_scratch
    ld.d $t3, $t6, {ctx_user2_pa_rw}
2:
    bstrins.d $t3, $zero, 0, 0
    add.d $t3, $t3, $t4
    ld.d $t3, $t3, 0
    li.d $t4, {unmaskable_sig_mask}
    andn $t3, $t3, $t4
.Lasm_sig_check_old:
    move $t4, $zero
    beqz $r6, .Lasm_sig_commit
    andi $t0, $r6, 7
    bnez $t0, .Lexpress_rust_from_scratch
    bstrpick.d $t7, $r6, 11, 0
    sub.d $t0, $r6, $t7
    ld.d $t4, $t6, {ctx_user_va_page}
    bne $t0, $t4, 3f
    ld.d $t4, $t6, {ctx_user_pa_rw}
    b 4f
3:
    ld.d $t4, $t6, {ctx_user2_va_page}
    bne $t0, $t4, .Lexpress_rust_from_scratch
    ld.d $t4, $t6, {ctx_user2_pa_rw}
4:
    andi $t0, $t4, 1
    beqz $t0, .Lexpress_rust_from_scratch
    addi.d $t4, $t4, -1
    add.d $t4, $t4, $t7
.Lasm_sig_commit:
    ld.d $t7, $t5, 0
    beqz $t4, 5f
    st.d $t7, $t4, 0
5:
    beqz $r5, 7f
    slli.w $t0, $r4, 0
    beqz $t0, 6f
    addi.d $t0, $t0, -1
    beqz $t0, 8f
    move $t7, $t3
    b 9f
6:
    or $t7, $t7, $t3
    b 9f
8:
    andn $t7, $t7, $t3
9:
    st.d $t7, $t5, 0
7:
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    move $r4, $zero
    b .Lasm_express_done
.Ltry_futex_guard:
    # Pure-assembly express lane for uncontended FUTEX_WAKE (op & !0x80 == 1),
    # caller-saved Rust express wake for contended FUTEX_WAKE_PRIVATE,
    # and mismatched FUTEX_WAIT (op & !0x80 == 0, timeout == NULL, *uaddr != val).
    andi $t0, $r4, 3
    bnez $t0, .Luser_full_from_scratch
    bstrpick.d $t0, $r5, 31, 0
    bstrins.d $t0, $zero, 7, 7
    beqz $t0, .Ltry_asm_futex_wait
    addi.d $t0, $t0, -1
    bnez $t0, .Luser_full_from_scratch
    slli.w $t0, $r6, 0
    blt $t0, $zero, .Luser_full_from_scratch
    csrrd $t0, 0x5
    bstrpick.d $t1, $t0, 21, 16
    addi.d $t1, $t1, -11
    bnez $t1, .Luser_full_from_scratch
    andi $t1, $t0, 0x800
    bnez $t1, .Luser_full_from_scratch
    la.local $t6, EXPRESS_ASM_CTX
    ld.bu $t1, $t6, {ctx_enabled}
    beqz $t1, .Luser_full_from_scratch
    ld.d $t1, $t6, {ctx_budget}
    ld.d $t2, $t6, {ctx_heavy_step}
    bgeu $t2, $t1, .Luser_full_from_scratch
    ld.d $t3, $t6, {ctx_futex_waiter_bloom}
    beqz $t3, 1f
    srli.d $t0, $r4, 2
    srli.d $t4, $r4, 8
    xor $t0, $t0, $t4
    srl.d $t3, $t3, $t0
    andi $t3, $t3, 1
    beqz $t3, 1f
    b .Lexpress_rust_from_scratch
1:
    bstrpick.d $t5, $r4, 11, 0
    sub.d $t0, $r4, $t5
    ld.d $t4, $t6, {ctx_user_va_page}
    beq $t0, $t4, 2f
    ld.d $t4, $t6, {ctx_user2_va_page}
    bne $t0, $t4, .Lexpress_rust_from_scratch
2:
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    move $r4, $zero
    b .Lasm_express_done
.Ltry_asm_futex_wait:
    bnez $r7, .Luser_full_from_scratch
    csrrd $t0, 0x5
    bstrpick.d $t1, $t0, 21, 16
    addi.d $t1, $t1, -11
    bnez $t1, .Luser_full_from_scratch
    andi $t1, $t0, 0x800
    bnez $t1, .Luser_full_from_scratch
    la.local $t6, EXPRESS_ASM_CTX
    ld.bu $t1, $t6, {ctx_enabled}
    beqz $t1, .Luser_full_from_scratch
    ld.d $t1, $t6, {ctx_budget}
    ld.d $t2, $t6, {ctx_heavy_step}
    bgeu $t2, $t1, .Luser_full_from_scratch
    bstrpick.d $t5, $r4, 11, 0
    sub.d $t0, $r4, $t5
    ld.d $t4, $t6, {ctx_user_va_page}
    bne $t0, $t4, 3f
    ld.d $t4, $t6, {ctx_user_pa_rw}
    b 4f
3:
    ld.d $t4, $t6, {ctx_user2_va_page}
    bne $t0, $t4, .Luser_full_from_scratch
    ld.d $t4, $t6, {ctx_user2_pa_rw}
4:
    bstrins.d $t4, $zero, 0, 0
    add.d $t4, $t4, $t5
    ld.wu $t0, $t4, 0
    bstrpick.d $t3, $r6, 31, 0
    beq $t0, $t3, .Luser_full_from_scratch
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    addi.d $r4, $zero, -11
    b .Lasm_express_done
.Ltry_asm_clock:
    # Pure-assembly express lane for clock_gettime(113) and gettimeofday(169)
    # when the user output page hits `EXPRESS_ASM_CTX.clock_va_page`.
    csrrd $t0, 0x5
    bstrpick.d $t1, $t0, 21, 16
    addi.d $t1, $t1, -11
    bnez $t1, .Luser_full_from_scratch
    andi $t1, $t0, 0x800
    bnez $t1, .Luser_full_from_scratch
    la.local $t6, EXPRESS_ASM_CTX
    ld.bu $t1, $t6, {ctx_enabled}
    beqz $t1, .Luser_full_from_scratch
    ld.bu $t1, $t6, {ctx_stride}
    addi.d $t1, $t1, 1
    andi $t1, $t1, 255
    st.b $t1, $t6, {ctx_stride}
    beqz $t1, .Luser_full_from_scratch
    la.local $t3, CLOCK_ASM_CTX
    ld.d $t4, $t3, {clk_tick_ns}
    beqz $t4, .Lexpress_rust_from_scratch
    li.d $t0, 113
    bne $r11, $t0, .Lasm_gtod_prep
    bstrpick.d $t0, $r4, 31, 0
    li.d $t1, 9
    bltu $t1, $t0, .Lexpress_rust_from_scratch
    move $t5, $r5
    li.d $t1, 0x121
    srl.d $t1, $t1, $t0
    andi $t2, $t1, 1
    b .Lasm_clock_check_dst
.Lasm_gtod_prep:
    bnez $r5, .Lexpress_rust_from_scratch
    move $t5, $r4
    li.d $t2, 1
.Lasm_clock_check_dst:
    bstrpick.d $t0, $t5, 11, 0
    li.d $t1, 4080
    bltu $t1, $t0, .Lexpress_rust_from_scratch
    sub.d $t1, $t5, $t0
    ld.d $t8, $t6, {ctx_clock_va_page}
    bne $t1, $t8, .Lexpress_rust_from_scratch
    ld.d $t8, $t6, {ctx_clock_pa_rw}
    andi $t1, $t8, 1
    beqz $t1, .Lexpress_rust_from_scratch
    addi.d $t8, $t8, -1
    add.d $t5, $t8, $t0
    rdtime.d $t0, $zero
    ld.d $t7, $t3, {clk_freq}
    beqz $t2, .Lasm_clock_mono
    ld.bu $t1, $t3, {clk_rt_valid}
    beqz $t1, .Lasm_clock_mono
    ld.d $t1, $t3, {clk_rt_tick}
    bltu $t0, $t1, .Lexpress_rust_from_scratch
    sub.d $t0, $t0, $t1
    div.du $t1, $t0, $t7
    mod.du $t0, $t0, $t7
    mul.d $t0, $t0, $t4
    ld.d $t8, $t3, {clk_rt_sec}
    add.d $t1, $t1, $t8
    ld.d $t8, $t3, {clk_rt_ns}
    add.d $t0, $t0, $t8
    li.d $t8, 1000000000
    bltu $t0, $t8, .Lasm_clock_store
    sub.d $t0, $t0, $t8
    addi.d $t1, $t1, 1
    b .Lasm_clock_store
.Lasm_clock_mono:
    ld.d $t1, $t3, {clk_origin}
    bltu $t0, $t1, .Lexpress_rust_from_scratch
    sub.d $t0, $t0, $t1
    div.du $t1, $t0, $t7
    mod.du $t0, $t0, $t7
    mul.d $t0, $t0, $t4
.Lasm_clock_store:
    li.d $t8, 169
    bne $r11, $t8, 1f
    li.d $t8, 1000
    div.du $t0, $t0, $t8
1:
    st.d $t1, $t5, 0
    st.d $t0, $t5, 8
    move $r4, $zero
    b .Lasm_express_done
.Ltry_id_sys:
    csrrd $t0, 0x5
    # Check Ecode == 11 (SYS) and no latched TI pending (ESTAT.IS[11] == 0).
    bstrpick.d $t1, $t0, 21, 16
    addi.d $t1, $t1, -11
    bnez $t1, .Luser_full_from_scratch
    andi $t1, $t0, 0x800
    bnez $t1, .Luser_full_from_scratch
    la.local $t6, EXPRESS_ASM_CTX
    ld.bu $t1, $t6, {ctx_enabled}
    beqz $t1, .Luser_full_from_scratch
    # Every 256th express call falls through to full trap for watchdog check.
    # Must not drain `ctx_budget`, because `try_fast_id_syscall` does not refill it.
    ld.bu $t1, $t6, {ctx_stride}
    addi.d $t1, $t1, 1
    andi $t1, $t1, 255
    st.b $t1, $t6, {ctx_stride}
    beqz $t1, .Luser_full_from_scratch
    li.d $t0, 173
    beq $r11, $t0, .Lasm_getppid
    li.d $t0, 172
    beq $r11, $t0, .Lasm_getpid
    li.d $t0, 178
    bne $r11, $t0, .Luser_full_from_scratch
    ld.wu $r4, $t6, {ctx_cached_tid}
    b .Lasm_express_done
.Lasm_getppid:
    ld.wu $r4, $t6, {ctx_cached_ppid}
    b .Lasm_express_done
.Lasm_getpid:
    ld.wu $r4, $t6, {ctx_cached_pid}
    b .Lasm_express_done

.Lasm_fd_miss:
    # Fast-path hot 1..=8 byte empty-pipe writes (`lat_ctx` / `pipe_latency`)
    # and cached blocking pipe reads (supporting fd >= 64 in `lat_ctx 64/96`),
    # plus `/dev/null` write(64) and `/dev/zero` 1B read(63).
    li.d $t0, 64
    beq $r11, $t0, .Lasm_check_pipe_write
    li.d $t0, 63
    beq $r11, $t0, .Lasm_check_pipe_read
    li.d $t0, 64
    bgeu $t3, $t0, .Lexpress_rust_from_scratch
    b .Lasm_check_non_ram
.Lasm_check_pipe_read:
    ld.d $t4, $t6, {ctx_pipe_r_fd}
    beq $t3, $t4, .Luser_full_from_scratch
    li.d $t0, 64
    bgeu $t3, $t0, .Lexpress_rust_from_scratch
    b .Lasm_check_zero_read
.Lasm_check_pipe_write:
    ld.d $t4, $t6, {ctx_pipe_w_fd}
    bne $t3, $t4, 9f
    # Matched hot small-pipe write fd: require count in 1..=8, budget > pipe_w_cost,
    # single-page cached readable user buffer, live readers, empty non-COW ring.
    beqz $r6, .Lexpress_rust_from_scratch
    li.d $t0, 8
    bltu $t0, $r6, .Lexpress_rust_from_scratch
    ld.d $t4, $t6, {ctx_pipe_w_cost}
    bgeu $t4, $t1, .Luser_full_from_scratch
    bstrpick.d $t5, $r5, 11, 0
    add.d $t7, $t5, $r6
    li.d $t8, 4096
    bltu $t8, $t7, .Lexpress_rust_from_scratch
    sub.d $t0, $r5, $t5
    ld.d $t8, $t6, {ctx_user_va_page}
    bne $t0, $t8, 1f
    ld.d $t8, $t6, {ctx_user_pa_rw}
    b 2f
1:
    ld.d $t8, $t6, {ctx_user2_va_page}
    bne $t0, $t8, .Lexpress_rust_from_scratch
    ld.d $t8, $t6, {ctx_user2_pa_rw}
2:
    ld.d $t0, $t6, {ctx_pipe_w_readers_ptr}
    ld.d $t0, $t0, 0
    beqz $t0, .Lexpress_rust_from_scratch
    ld.d $t0, $t6, {ctx_pipe_w_cow_ptr}
    ld.d $t0, $t0, 0
    bnez $t0, .Lexpress_rust_from_scratch
    ld.d $t0, $t6, {ctx_pipe_w_len_ptr}
    ld.d $t7, $t0, 0
    bnez $t7, .Lexpress_rust_from_scratch
    # Commit point: copy 1..=8 bytes from `($t8 & !1) + $t5` into `pipe_w_buf`.
    bstrins.d $t8, $zero, 0, 0
    add.d $t3, $t8, $t5
    ld.d $t7, $t6, {ctx_pipe_w_buf}
    li.d $t5, 4
    bne $r6, $t5, 3f
    ld.wu $t5, $t3, 0
    st.w $t5, $t7, 0
    b 6f
3:
    li.d $t5, 1
    bne $r6, $t5, 4f
    ld.bu $t5, $t3, 0
    st.b $t5, $t7, 0
    b 6f
4:
    move $t5, $r6
5:
    ld.bu $t8, $t3, 0
    st.b $t8, $t7, 0
    addi.d $t3, $t3, 1
    addi.d $t7, $t7, 1
    addi.d $t5, $t5, -1
    bnez $t5, 5b
6:
    ld.d $t7, $t6, {ctx_pipe_w_head_ptr}
    st.d $zero, $t7, 0
    st.d $r6, $t0, 0
    # Swap `read_waiter` with NO_WAITER (0xffff); record wakeup if `< 0x8000`.
    ld.d $t7, $t6, {ctx_pipe_w_waiter_ptr}
    ld.hu $t5, $t7, 0
    li.d $t8, 0xffff
    st.h $t8, $t7, 0
    sub.d $t1, $t1, $t4
    li.d $t8, 0x8000
    bgeu $t5, $t8, 7f
    la.local $t7, IO_WAKE_HINT
    st.h $t5, $t7, 0
    ld.bu $t5, $t6, {ctx_pipe_w_single_waiter}
    beqz $t5, 7f
    li.d $t8, 63
    bgeu $t8, $t1, 7f
    move $t1, $t8
7:
    st.d $t1, $t6, {ctx_budget}
    move $r4, $r6
    b .Lasm_express_done
9:
    li.d $t0, 64
    bgeu $t3, $t0, .Lexpress_rust_from_scratch
    b .Lasm_check_null_write
.Lasm_check_non_ram:
    ld.d $t4, $t6, {ctx_non_ram_fd_mask}
    srl.d $t4, $t4, $t3
    andi $t4, $t4, 1
    bnez $t4, .Luser_full_from_scratch
    b .Lexpress_rust_from_scratch
.Lasm_check_null_write:
    ld.d $t4, $t6, {ctx_null_write_fd_mask}
    srl.d $t4, $t4, $t3
    andi $t4, $t4, 1
    beqz $t4, .Lasm_check_non_ram
    beqz $r6, .Luser_full_from_scratch
    li.d $t0, 4096
    bltu $t0, $r6, .Luser_full_from_scratch
    bstrpick.d $t5, $r5, 11, 0
    add.d $t7, $t5, $r6
    bltu $t0, $t7, .Luser_full_from_scratch
    sub.d $t0, $r5, $t5
    ld.d $t8, $t6, {ctx_user_va_page}
    bne $t0, $t8, .Lexpress_rust_from_scratch
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    move $r4, $r6
    b .Lasm_express_done
.Lasm_check_zero_read:
    ld.d $t4, $t6, {ctx_zero_read_fd_mask}
    srl.d $t4, $t4, $t3
    andi $t4, $t4, 1
    beqz $t4, .Lasm_check_non_ram
    li.d $t0, 1
    bne $r6, $t0, .Luser_full_from_scratch
    bstrpick.d $t5, $r5, 11, 0
    sub.d $t0, $r5, $t5
    ld.d $t8, $t6, {ctx_user_va_page}
    bne $t0, $t8, 3f
    ld.d $t8, $t6, {ctx_user_pa_rw}
    b 4f
3:
    ld.d $t8, $t6, {ctx_user2_va_page}
    bne $t0, $t8, .Lexpress_rust_from_scratch
    ld.d $t8, $t6, {ctx_user2_pa_rw}
4:
    andi $t0, $t8, 1
    beqz $t0, .Lexpress_rust_from_scratch
    addi.d $t8, $t8, -1
    add.d $t8, $t8, $t5
    st.b $zero, $t8, 0
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
    li.d $r4, 1
    b .Lasm_express_done

.Lexpress_rust_from_scratch:
    # Rust express fallback for 62..=70: $r12..$r20 are saved; save remaining
    # caller-saved/$tp/$r21 + user $sp, clear SAVE0=0, load kernel $r21/$tp,
    # and call `loongarch64_express_io($r4..$r7, nr)`.
    st.d $r1, $sp, 1*8
    st.d $r2, $sp, 2*8
    st.d $r4, $sp, 4*8
    st.d $r5, $sp, 5*8
    st.d $r6, $sp, 6*8
    st.d $r7, $sp, 7*8
    st.d $r8, $sp, 8*8
    st.d $r9, $sp, 9*8
    st.d $r10, $sp, 10*8
    st.d $r11, $sp, 11*8
    st.d $r21, $sp, 21*8
    csrrd $t1, 0x30
    st.d $t1, $sp, 3*8
    csrwr $zero, 0x30
    .if {per_cpu}
    addi.d $t1, $sp, {frame_size}+{cpu_entry}
    .else
    la.local $t1, LOONGARCH64_USER_ENTRY_CONTEXT
    .endif
    ld.d $t1, $t1, 0
    ld.d $r21, $t1, {kernel_r21}
    ld.d $r2, $t1, {kernel_tp}
    move $r10, $r11
    bl loongarch64_express_io
.Lexpress_rust_done:
    beqz $r5, .Lexpress_fallback
.Lexpress_rust_hit:
    # Rust express HIT: advance ERA by 4, re-arm SAVE0 from $sp+frame_size,
    # restore caller-saved regs (keeping $r4/$a0 = syscall return value), ertn.
    csrrd $t0, 0x6
    addi.d $t0, $t0, 4
    csrwr $t0, 0x6
    addi.d $t0, $sp, {frame_size}
    csrwr $t0, 0x30
    ld.d $r1, $sp, 1*8
    ld.d $r2, $sp, 2*8
    ld.d $r5, $sp, 5*8
    ld.d $r6, $sp, 6*8
    ld.d $r7, $sp, 7*8
    ld.d $r8, $sp, 8*8
    ld.d $r9, $sp, 9*8
    ld.d $r10, $sp, 10*8
    ld.d $r11, $sp, 11*8
    ld.d $r12, $sp, 12*8
    ld.d $r13, $sp, 13*8
    ld.d $r14, $sp, 14*8
    ld.d $r15, $sp, 15*8
    ld.d $r16, $sp, 16*8
    ld.d $r17, $sp, 17*8
    ld.d $r18, $sp, 18*8
    ld.d $r19, $sp, 19*8
    ld.d $r20, $sp, 20*8
    ld.d $r21, $sp, 21*8
    ld.d $r3, $sp, 3*8
    ertn
.Lexpress_fallback:
    # Express fallback: callee-saved $r22..$r31 were preserved by C ABI;
    # $r1..$r21 are already saved, SAVE0 is 0, and kernel $r21/$tp are loaded.
    st.d $zero, $sp, 0*8
    st.d $r22, $sp, 22*8
    st.d $r23, $sp, 23*8
    st.d $r24, $sp, 24*8
    st.d $r25, $sp, 25*8
    st.d $r26, $sp, 26*8
    st.d $r27, $sp, 27*8
    st.d $r28, $sp, 28*8
    st.d $r29, $sp, 29*8
    st.d $r30, $sp, 30*8
    st.d $r31, $sp, 31*8
    csrrd $t0, 0x6
    st.d $t0, $sp, {era}
    csrrd $t0, 0x5
    st.d $t0, $sp, {estat}
    csrrd $t0, 0x7
    st.d $t0, $sp, {badv}
    csrrd $t0, 0x1
    st.d $t0, $sp, {prmd}
    b .Lcall_handler
.Luser_full_from_scratch:
    # Non-express user trap (or watchdog stride / budget exhaustion): $r12..$r20
    # are saved; save all remaining GPRs and CSRs and enter full handler.
    st.d $zero, $sp, 0*8
    st.d $r1, $sp, 1*8
    st.d $r2, $sp, 2*8
    st.d $r4, $sp, 4*8
    st.d $r5, $sp, 5*8
    st.d $r6, $sp, 6*8
    st.d $r7, $sp, 7*8
    st.d $r8, $sp, 8*8
    st.d $r9, $sp, 9*8
    st.d $r10, $sp, 10*8
    st.d $r11, $sp, 11*8
    st.d $r21, $sp, 21*8
    st.d $r22, $sp, 22*8
    st.d $r23, $sp, 23*8
    st.d $r24, $sp, 24*8
    st.d $r25, $sp, 25*8
    st.d $r26, $sp, 26*8
    st.d $r27, $sp, 27*8
    st.d $r28, $sp, 28*8
    st.d $r29, $sp, 29*8
    st.d $r30, $sp, 30*8
    st.d $r31, $sp, 31*8
    csrrd $t0, 0x5
    st.d $t0, $sp, {estat}
    csrrd $t0, 0x6
    st.d $t0, $sp, {era}
    csrrd $t0, 0x7
    st.d $t0, $sp, {badv}
    csrrd $t0, 0x1
    st.d $t0, $sp, {prmd}
    csrrd $t0, 0x30
    st.d $t0, $sp, 3*8
    .if {per_cpu}
    addi.d $t1, $sp, {frame_size}+{cpu_entry}
    .else
    la.local $t1, LOONGARCH64_USER_ENTRY_CONTEXT
    .endif
    ld.d $t1, $t1, 0
    ld.d $r21, $t1, {kernel_r21}
    ld.d $r2, $t1, {kernel_tp}
    csrwr $zero, 0x30
    b .Lcall_handler
.Lsupervisor_stack:
    csrwr $sp, 0x30
    addi.d $sp, $sp, -{frame_size}
    st.d $zero, $sp, 0*8
    st.d $r1, $sp, 1*8
    st.d $r2, $sp, 2*8
    st.d $r4, $sp, 4*8
    st.d $r5, $sp, 5*8
    st.d $r6, $sp, 6*8
    st.d $r7, $sp, 7*8
    st.d $r8, $sp, 8*8
    st.d $r9, $sp, 9*8
    st.d $r10, $sp, 10*8
    st.d $r11, $sp, 11*8
    st.d $r12, $sp, 12*8
    st.d $r13, $sp, 13*8
    st.d $r14, $sp, 14*8
    st.d $r15, $sp, 15*8
    st.d $r16, $sp, 16*8
    st.d $r17, $sp, 17*8
    st.d $r18, $sp, 18*8
    st.d $r19, $sp, 19*8
    st.d $r20, $sp, 20*8
    st.d $r21, $sp, 21*8
    st.d $r22, $sp, 22*8
    st.d $r23, $sp, 23*8
    st.d $r24, $sp, 24*8
    st.d $r25, $sp, 25*8
    st.d $r26, $sp, 26*8
    st.d $r27, $sp, 27*8
    st.d $r28, $sp, 28*8
    st.d $r29, $sp, 29*8
    st.d $r30, $sp, 30*8
    st.d $r31, $sp, 31*8
    csrrd $t0, 0x6
    st.d $t0, $sp, {era}
    csrrd $t0, 0x5
    st.d $t0, $sp, {estat}
    csrrd $t0, 0x7
    st.d $t0, $sp, {badv}
    csrrd $t0, 0x1
    st.d $t0, $sp, {prmd}
    addi.d $t0, $sp, {frame_size}
    st.d $t0, $sp, 3*8
    csrrd $t0, 0x0
    st.d $t0, $sp, {crmd}
    csrrd $t0, 0x4
    st.d $t0, $sp, {ecfg}
    csrwr $zero, 0x30
    b .Lcall_handler
.Ltry_fast_sig_trap:
    # Direct full-frame fast signal trap for kill(129), tgkill(131), and
    # rt_sigreturn(139): saves the identical TrapFrame as `.Luser_full_from_scratch`
    # and calls `loongarch64_fast_sig_trap` directly, bypassing `loongarch64_trap_handler`.
    csrrd $t0, 0x5
    bstrpick.d $t1, $t0, 21, 16
    addi.d $t1, $t1, -11
    bnez $t1, .Luser_full_from_scratch
    andi $t1, $t0, 0x800
    bnez $t1, .Luser_full_from_scratch
    st.d $zero, $sp, 0*8
    st.d $r1, $sp, 1*8
    st.d $r2, $sp, 2*8
    st.d $r4, $sp, 4*8
    st.d $r5, $sp, 5*8
    st.d $r6, $sp, 6*8
    st.d $r7, $sp, 7*8
    st.d $r8, $sp, 8*8
    st.d $r9, $sp, 9*8
    st.d $r10, $sp, 10*8
    st.d $r11, $sp, 11*8
    st.d $r21, $sp, 21*8
    st.d $r22, $sp, 22*8
    st.d $r23, $sp, 23*8
    st.d $r24, $sp, 24*8
    st.d $r25, $sp, 25*8
    st.d $r26, $sp, 26*8
    st.d $r27, $sp, 27*8
    st.d $r28, $sp, 28*8
    st.d $r29, $sp, 29*8
    st.d $r30, $sp, 30*8
    st.d $r31, $sp, 31*8
    st.d $t0, $sp, {estat}
    csrrd $t0, 0x6
    st.d $t0, $sp, {era}
    csrrd $t0, 0x7
    st.d $t0, $sp, {badv}
    csrrd $t0, 0x1
    st.d $t0, $sp, {prmd}
    csrrd $t0, 0x30
    st.d $t0, $sp, 3*8
    .if {per_cpu}
    addi.d $t1, $sp, {frame_size}+{cpu_entry}
    .else
    la.local $t1, LOONGARCH64_USER_ENTRY_CONTEXT
    .endif
    ld.d $t1, $t1, 0
    ld.d $r21, $t1, {kernel_r21}
    ld.d $r2, $t1, {kernel_tp}
    csrwr $zero, 0x30
    move $a0, $sp
    bl loongarch64_fast_sig_trap
    beqz $a0, .Lresume_plv3
    addi.d $t0, $a0, -1
    beqz $t0, .Lterminate
    b .Lcall_handler
.Lcall_handler:
    move $a0, $sp
    bl loongarch64_trap_handler
    bnez $a0, .Lterminate
.Lresume_plv3:
    # Resume PLV3 user mode: restore ERA, reinstall user PRMD only if changed,
    # re-arm SAVE0 from $sp + frame_size, and restore GPRs ($sp last).
    ld.d $t0, $sp, {era}
    csrwr $t0, 0x6
    ld.d $t1, $sp, {prmd}
    .if {per_cpu}
    addi.d $t0, $sp, {frame_size}+{cpu_prmd}
    .else
    la.local $t0, LOONGARCH64_USER_PRMD
    .endif
    ld.d $t0, $t0, 0
    beq $t0, $t1, 3f
    csrwr $t0, 0x1
3:
    addi.d $t0, $sp, {frame_size}
    csrwr $t0, 0x30
    ld.d $r1, $sp, 1*8
    ld.d $r2, $sp, 2*8
    ld.d $r4, $sp, 4*8
    ld.d $r5, $sp, 5*8
    ld.d $r6, $sp, 6*8
    ld.d $r7, $sp, 7*8
    ld.d $r8, $sp, 8*8
    ld.d $r9, $sp, 9*8
    ld.d $r10, $sp, 10*8
    ld.d $r11, $sp, 11*8
    ld.d $r12, $sp, 12*8
    ld.d $r13, $sp, 13*8
    ld.d $r14, $sp, 14*8
    ld.d $r15, $sp, 15*8
    ld.d $r16, $sp, 16*8
    ld.d $r17, $sp, 17*8
    ld.d $r18, $sp, 18*8
    ld.d $r19, $sp, 19*8
    ld.d $r20, $sp, 20*8
    ld.d $r21, $sp, 21*8
    ld.d $r22, $sp, 22*8
    ld.d $r23, $sp, 23*8
    ld.d $r24, $sp, 24*8
    ld.d $r25, $sp, 25*8
    ld.d $r26, $sp, 26*8
    ld.d $r27, $sp, 27*8
    ld.d $r28, $sp, 28*8
    ld.d $r29, $sp, 29*8
    ld.d $r30, $sp, 30*8
    ld.d $r31, $sp, 31*8
    ld.d $r3, $sp, 3*8
    ertn
.Lterminate:
    b loongarch64_unwind_to_kernel

.section .text.trap_probes, "ax"
.balign 4
.globl loongarch64_probe_illegal
.type loongarch64_probe_illegal, @function
loongarch64_probe_illegal:
    li.d $t0, 0x13579
    li.d $t1, 0x2468a
    li.d $a0, 0x1122
    move $t2, $sp
.globl loongarch64_probe_illegal_pc
loongarch64_probe_illegal_pc:
    .word 0
1:  b 1b

.balign 4
.globl loongarch64_probe_breakpoint
.type loongarch64_probe_breakpoint, @function
loongarch64_probe_breakpoint:
    li.d $t0, 0x13579
    li.d $t1, 0x2468a
    li.d $a0, 0x1122
    move $t2, $sp
.globl loongarch64_probe_breakpoint_pc
loongarch64_probe_breakpoint_pc:
    break 0
2:  b 2b
