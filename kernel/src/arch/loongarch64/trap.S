.section .text.trap, "ax"
.balign 4096
.globl loongarch64_trap_entry
.type loongarch64_trap_entry, @function
# Contract: CSR_SAVE0 (0x30) is zero while executing in PLV0 (kernel), and holds
# the top of LOONGARCH64_TRAP_STACK while executing in PLV3 (user mode). Swapping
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
    la.local $t6, EXPRESS_ASM_CTX
    ld.bu $t1, $t6, {ctx_enabled}
    beqz $t1, .Lexpress_rust_from_scratch
    # Every 256th express call falls through to full trap for watchdog check.
    ld.bu $t1, $t6, {ctx_stride}
    addi.d $t1, $t1, 1
    andi $t1, $t1, 255
    st.b $t1, $t6, {ctx_stride}
    beqz $t1, .Luser_full_from_scratch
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
    andi $t0, $r6, 127
    bnez $t0, .Lexpress_rust_from_scratch
    add.d $t4, $t3, $r6
    bltu $t4, $t3, .Lexpress_rust_from_scratch
    blt $t4, $zero, .Lexpress_rust_from_scratch
    ld.d $t5, $t6, {ctx_fsize_limit}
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
    # Validate file_len/file_cap read-only before matching user page slots.
    ld.d $t0, $t6, {ctx_file_len_ptr}
    ld.d $t8, $t0, 0
    bgeu $t8, $t4, 2f
    bne $t3, $t8, .Lexpress_rust_from_scratch
    ld.d $t8, $t6, {ctx_file_cap}
    bltu $t8, $t4, .Lexpress_rust_from_scratch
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
    # Committed write hit: charge budget, grow file_len if appending, advance fd offset if `write`.
    sub.d $t1, $t1, $t2
    st.d $t1, $t6, {ctx_budget}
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

.Lasm_copy_aligned_128:
    # Inline 256B + optional 128B non-overlapping copy:
    # $t3 = src, $t4 = dst, $t7 = len (>= 128, % 128 == 0; LA64 natively handles unaligned ld.d/st.d).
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
    # Keep 3-insn identity check (172..=178) first so `Simple syscall` stays minimal,
    # then O(1) LUT dispatch for non-I/O syscalls (< 296): 0 = full trap,
    # 1 = Rust express, 3 = guarded futex(98), 4 = pure-asm clock_gettime/gettimeofday.
    addi.d $t1, $r11, -172
    li.d $t2, 6
    bgeu $t2, $t1, .Ltry_id_sys
    li.d $t0, 296
    bgeu $r11, $t0, .Luser_full_from_scratch
    la.local $t0, EXPRESS_NON_IO_LUT
    ldx.bu $t0, $t0, $r11
    beqz $t0, .Luser_full_from_scratch
    li.d $t1, 3
    beq $t0, $t1, .Ltry_futex_guard
    bltu $t1, $t0, .Ltry_asm_clock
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
    # Every 256th express call falls through to full trap for watchdog check.
    ld.bu $t1, $t6, {ctx_stride}
    addi.d $t1, $t1, 1
    andi $t1, $t1, 255
    st.b $t1, $t6, {ctx_stride}
    beqz $t1, .Luser_full_from_scratch
    ld.d $t1, $t6, {ctx_budget}
    beqz $t1, .Luser_full_from_scratch
    b .Lexpress_rust_from_scratch
.Ltry_futex_guard:
    # Route uncontended FUTEX_WAKE ((op as u32) & !0x80 == 1) when the 64-bit
    # waiter bloom filter guarantees zero waiters on `uaddr` (`$r4`). Blocking
    # FUTEX_WAIT or matching bloom bits bypass Rust express directly.
    bstrpick.d $t0, $r5, 31, 0
    bstrins.d $t0, $zero, 7, 7
    addi.d $t0, $t0, -1
    bnez $t0, .Luser_full_from_scratch
    la.local $t6, EXPRESS_ASM_CTX
    ld.d $t1, $t6, {ctx_futex_waiter_bloom}
    beqz $t1, .Ltry_fs_meta
    srli.d $t0, $r4, 2
    srli.d $t2, $r4, 8
    xor $t0, $t0, $t2
    srl.d $t1, $t1, $t0
    andi $t1, $t1, 1
    bnez $t1, .Luser_full_from_scratch
    b .Ltry_fs_meta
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
    # Fast-path known `/dev/null` write(64) and `/dev/zero` 1B read(63) in pure
    # assembly; other known non-RAM fds (pipes, sockets) bypass Rust express
    # probing so `lmbench`/`netperf`/`iperf` pay zero lookup tax.
    li.d $t0, 64
    bgeu $t3, $t0, .Lexpress_rust_from_scratch
    li.d $t0, 64
    beq $r11, $t0, .Lasm_check_null_write
    li.d $t0, 63
    beq $r11, $t0, .Lasm_check_zero_read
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
    la.local $t1, LOONGARCH64_USER_ENTRY_CONTEXT
    ld.d $t1, $t1, 0
    ld.d $r21, $t1, {kernel_r21}
    ld.d $r2, $t1, {kernel_tp}
    move $r10, $r11
    bl loongarch64_express_io
    beqz $r5, .Lexpress_fallback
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
    la.local $t1, LOONGARCH64_USER_ENTRY_CONTEXT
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
.Lcall_handler:
    move $a0, $sp
    bl loongarch64_trap_handler
    bnez $a0, .Lterminate
    # Resume PLV3 user mode: restore ERA, reinstall user PRMD only if changed,
    # re-arm SAVE0, and restore GPRs ($sp last). EUEN already matches active FP.
    ld.d $t0, $sp, {era}
    csrwr $t0, 0x6
    ld.d $t1, $sp, {prmd}
    la.local $t0, LOONGARCH64_USER_PRMD
    ld.d $t0, $t0, 0
    beq $t0, $t1, 3f
    csrwr $t0, 0x1
3:
    la.local $t0, LOONGARCH64_TRAP_STACK
    li.d $t1, {trap_stack_size}
    add.d $t0, $t0, $t1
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
