//! Pure hardware-ISA user-loop semantic offloading for scalar bulk loops.
//!
//! When a non-realtime user thread is preempted by a bounded kernel loop-probe
//! timer interrupt, this module inspects ONLY the resident, read-only executable
//! text page at the interrupted `pc` (never modifying user text, never trusting
//! binary names or hardcoded addresses) and strictly verifies compiler-emitted
//! scalar loop idioms:
//!
//! 1. **Contiguous 8-byte store fill loops** (`memset`): accelerated via LA64
//!    256-bit `LASX` (`xvst`) or RV64 `Zicboz` (`cbo.zero`, 64 B/insn) /
//!    32× unrolled `sd`.
//! 2. **Unrolled load-accumulate reduction loops** (`bread` 8-byte `u64` sum
//!    and `rd` 16-byte-strided `i32` sum on LA64): accelerated via LA64 256-bit
//!    `LASX` (`xvld` + `xvadd.d` / `xvadd.w`).
//! 3. **Word-at-a-time SWAR byte-scan loops** (`strlen`, `strchr`/`strchrnul`,
//!    `memchr` across both `glibc` and `musl` on RV64 & LA64): accelerated via
//!    LA64 256-bit `LASX` (`xvld` + `xvmin.bu` + `xvseqi.b` + `xvmskltz.b`) and
//!    RV64 `Zbb` (`orc.b` 16× unrolled).
//!
//! Every single byte in the offloaded range is genuinely read, written, or
//! computed by real hardware instructions over validated direct-map resident
//! physical pages (never faulting, never breaking COW, never modifying page
//! tables). Both architecture decoders are compiled unconditionally so host
//! unit tests verify every instruction encoding and mid-loop boundary state.

use crate::mm::paging::PAGE_SIZE;
use crate::mm::phys;
use crate::mm::user::{UserAddressSpace, USER_VA_END, USER_VA_START};

/// LoongArch64 fixed-address ELF code/data/heap window (`0x1_0000_0000..0x1_4000_0000`).
const LA64_EXTRA_START: usize = 0x1_0000_0000;
const LA64_EXTRA_END: usize = 0x1_4000_0000;

#[inline(always)]
fn is_la64_user_va(addr: usize) -> bool {
    (USER_VA_START..USER_VA_END).contains(&addr)
        || (LA64_EXTRA_START..LA64_EXTRA_END).contains(&addr)
}

#[inline(always)]
fn is_la64_user_bound(addr: usize) -> bool {
    (USER_VA_START..=USER_VA_END).contains(&addr)
        || (LA64_EXTRA_START..=LA64_EXTRA_END).contains(&addr)
}

/// Maximum user bytes processed in a single timer-interrupt offload slice so
/// the kernel stays strictly bounded and cooperative with the watchdog timer.
pub const MAX_OFFLOAD_BYTES: usize = 512 * 1024;

/// Maximum resident contiguous-physical runs collected per offload slice
/// (512 KiB / 4 KiB = 128 pages worst case).
const MAX_RUNS: usize = MAX_OFFLOAD_BYTES / PAGE_SIZE;

/// Outcome of attempting to offload an interrupted user loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffloadOutcome {
    /// Interrupted instruction did not match a verified scalar bulk loop or its
    /// target range was not resident/eligible; registers and `pc` are untouched.
    NotMatched,
    /// Completed the verified loop (or reached its exit condition).
    Done,
    /// Completed one bounded slice (`<= MAX_OFFLOAD_BYTES`) and the loop still
    /// has more iterations; caller may re-arm a short probe.
    Repeat,
}

/// Verified loop action decoded purely from a read-only user text page and GPRs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodedLoop {
    /// Contiguous 8-byte store fill over `[start, end)` in whole `step`-byte
    /// iterations, skipping `skip` bytes already stored in the interrupted iter.
    Fill {
        ptr_reg: usize,
        left_reg: Option<usize>,
        start: usize,
        end: usize,
        step: usize,
        skip: usize,
        byte: u8,
        head_pc: usize,
        done_pc: usize,
    },
    /// Unrolled contiguous 8-byte wrapping `u64` sum loop (LA64 `ld.d` + `add.d`).
    ReduceU64 {
        ptr_reg: usize,
        sum_reg: usize,
        tmp_reg: usize,
        dest_reg: usize,
        base: usize,
        bound: usize,
        off: isize,
        step: usize,
        pos_in_iter: usize,
        head_pc: usize,
        exit_pc: usize,
    },
    /// Unrolled 16-byte-strided wrapping `i32` sum loop (LA64 `ldptr.w`/`ld.w` + `add.w`).
    ReduceStrided16I32 {
        ptr_reg: usize,
        sum_reg: usize,
        tmp_reg: usize,
        dest_reg: usize,
        base: usize,
        bound: usize,
        off: isize,
        step: usize,
        pos_in_iter: usize,
        head_pc: usize,
        exit_pc: usize,
    },
    /// Word-at-a-time SWAR byte-scan loop (`strlen`, `strchr`/`strchrnul`, `memchr`).
    Scan {
        ptr_reg: usize,
        rem_reg: Option<usize>,
        rem_end_reg: Option<(usize, usize)>,
        start_addr: usize,
        max_bytes: usize,
        mode: phys::ScanMode,
        ptr_bias: usize,
        resume_pc: usize,
    },
}

#[inline(always)]
fn read_u16_le(page: &[u8; PAGE_SIZE], half_idx: usize) -> u16 {
    let off = half_idx * 2;
    u16::from_le_bytes([page[off], page[off + 1]])
}

#[inline(always)]
fn read_u32_le_half(page: &[u8; PAGE_SIZE], half_idx: usize) -> u32 {
    let off = half_idx * 2;
    u32::from_le_bytes([page[off], page[off + 1], page[off + 2], page[off + 3]])
}

#[inline(always)]
fn read_u32_le_word(page: &[u8; PAGE_SIZE], word_idx: usize) -> u32 {
    let off = word_idx * 4;
    u32::from_le_bytes([page[off], page[off + 1], page[off + 2], page[off + 3]])
}

#[inline(always)]
fn repeated_byte(word: usize) -> Option<u8> {
    let b = word as u8;
    let expected = (b as u64).wrapping_mul(0x0101_0101_0101_0101) as usize;
    (word == expected).then_some(b)
}

#[inline(always)]
fn distinct_nonzero_regs(regs: &[usize]) -> bool {
    let mut mask = 0u32;
    for &r in regs {
        if r == 0 || r >= 32 {
            return false;
        }
        let bit = 1u32 << r;
        if (mask & bit) != 0 {
            return false;
        }
        mask |= bit;
    }
    true
}

// ---------------------------------------------------------------------------
// RISC-V 64 instruction decoders (RVC + RV64I)
// ---------------------------------------------------------------------------

#[inline(always)]
fn rv_branch_offset(op: u32) -> i32 {
    let imm12 = ((op as i32) >> 31) * 4096;
    let imm4_1 = ((op >> 7) & 0x1e) as i32;
    let imm10_5 = ((op >> 20) & 0x7e0) as i32;
    let imm11 = ((op << 4) & 0x800) as i32;
    imm12 + imm11 + imm10_5 + imm4_1
}

#[inline(always)]
fn rv_jump_offset(op: u32) -> i32 {
    let imm20 = ((op as i32) >> 31) * 1_048_576;
    let imm19_12 = (op & 0xff000) as i32;
    let imm11 = ((op >> 9) & 0x800) as i32;
    let imm10_1 = ((op >> 20) & 0x7fe) as i32;
    imm20 + imm19_12 + imm11 + imm10_1
}

/// Decode RV64 `sd` or `c.sd` at halfword index `h_idx`.
/// Returns `(ptr_reg, val_reg, byte_off, halfword_len)`.
fn decode_rv_sd(page: &[u8; PAGE_SIZE], h_idx: usize) -> Option<(usize, usize, usize, usize)> {
    const MAX_HALVES: usize = PAGE_SIZE / 2;
    if h_idx >= MAX_HALVES {
        return None;
    }
    let lo = read_u16_le(page, h_idx);
    if (lo & 3) != 3 {
        // C.SD: funct3=111, op=00 -> mask 0xe003 == 0xe000.
        if (lo & 0xe003) != 0xe000 {
            return None;
        }
        let ptr = 8 + (((lo >> 7) & 7) as usize);
        let val = 8 + (((lo >> 2) & 7) as usize);
        let off = ((((lo >> 7) & 0x38) | ((lo << 1) & 0xc0)) as usize) & 0xff;
        return Some((ptr, val, off, 1));
    }
    if h_idx + 1 >= MAX_HALVES {
        return None;
    }
    let op = read_u32_le_half(page, h_idx);
    // SD: opcode=0x23, funct3=3 -> mask 0x707f == 0x3023.
    if (op & 0x707f) != 0x3023 {
        return None;
    }
    let simm = (((op & 0xfe00_0000) as i32) >> 20) | (((op >> 7) & 31) as i32);
    if simm < 0 {
        return None;
    }
    let ptr = ((op >> 15) & 31) as usize;
    let val = ((op >> 20) & 31) as usize;
    Some((ptr, val, simm as usize, 2))
}

/// Decode RV64 self-increment `addi reg, reg, imm` or `c.addi reg, imm`.
/// Returns `(reg, imm, halfword_len)`.
fn decode_rv_addi_self(page: &[u8; PAGE_SIZE], h_idx: usize) -> Option<(usize, i32, usize)> {
    const MAX_HALVES: usize = PAGE_SIZE / 2;
    if h_idx >= MAX_HALVES {
        return None;
    }
    let lo = read_u16_le(page, h_idx);
    if (lo & 3) != 3 {
        // C.ADDI: funct3=000, op=01 -> mask 0xe003 == 0x0001.
        if (lo & 0xe003) != 0x0001 {
            return None;
        }
        let rd = ((lo >> 7) & 31) as usize;
        if rd == 0 {
            return None;
        }
        let imm = (((lo >> 2) & 0x1f) as i32) - if (lo & 0x1000) != 0 { 32 } else { 0 };
        return Some((rd, imm, 1));
    }
    if h_idx + 1 >= MAX_HALVES {
        return None;
    }
    let op = read_u32_le_half(page, h_idx);
    if (op & 0x707f) != 0x0013 {
        return None;
    }
    let rd = ((op >> 7) & 31) as usize;
    let rs1 = ((op >> 15) & 31) as usize;
    if rd == 0 || rd != rs1 {
        return None;
    }
    let imm = (op as i32) >> 20;
    Some((rd, imm, 2))
}

/// Decode RV64 counted `bne` fill loop (`1..=32` `sd`/`c.sd` + `addi`/`c.addi` + `bne`).
fn decode_rv64_fill_bne(
    page: &[u8; PAGE_SIZE],
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    const MAX_HALVES: usize = PAGE_SIZE / 2;
    let page_base = pc & !(PAGE_SIZE - 1);
    let pos = (pc & (PAGE_SIZE - 1)) / 2;
    let mut cur = pos;
    let mut steps = 0usize;
    while cur + 1 < MAX_HALVES && steps <= 33 {
        let lo = read_u16_le(page, cur);
        if (lo & 3) == 3 {
            let op = read_u32_le_half(page, cur);
            if (op & 0x707f) == 0x1063 {
                break;
            }
            if decode_rv_sd(page, cur).is_none() && decode_rv_addi_self(page, cur).is_none() {
                return None;
            }
            cur += 2;
        } else {
            if decode_rv_sd(page, cur).is_none() && decode_rv_addi_self(page, cur).is_none() {
                return None;
            }
            cur += 1;
        }
        steps += 1;
    }
    if cur + 1 >= MAX_HALVES || steps > 33 {
        return None;
    }
    let branch = cur;
    let bne = read_u32_le_half(page, branch);
    if (bne & 0x707f) != 0x1063 {
        return None;
    }
    let delta = rv_branch_offset(bne);
    if delta >= 0 || (delta & 1) != 0 {
        return None;
    }
    let head_signed = (branch as isize) + (delta as isize) / 2;
    if head_signed < 0 || (head_signed as usize) > pos {
        return None;
    }
    let head = head_signed as usize;

    let mut idx = head;
    let mut count = 0usize;
    let mut ptr = 0usize;
    let mut val = 0usize;
    let mut skip: Option<usize> = None;
    while idx < branch && count < 32 {
        let Some((sp, sv, soff, slen)) = decode_rv_sd(page, idx) else {
            break;
        };
        if count == 0 {
            ptr = sp;
            val = sv;
        } else if sp != ptr || sv != val {
            return None;
        }
        if soff != count * 8 {
            return None;
        }
        if idx == pos {
            skip = Some(count * 8);
        }
        idx += slen;
        count += 1;
    }
    if count == 0 || ptr == 0 || ptr == val {
        return None;
    }
    let (areg, aimm, alen) = decode_rv_addi_self(page, idx)?;
    let step = count * 8;
    if idx + alen != branch || areg != ptr || aimm != step as i32 {
        return None;
    }
    if idx == pos {
        skip = Some(step);
    } else if branch == pos {
        skip = Some(0);
    }
    let skip = skip?;

    let rs1 = ((bne >> 15) & 31) as usize;
    let rs2 = ((bne >> 20) & 31) as usize;
    let limit = if rs1 == ptr {
        rs2
    } else if rs2 == ptr {
        rs1
    } else {
        return None;
    };
    if limit == 0 || limit == ptr {
        return None;
    }

    let byte = repeated_byte(regs[val])?;
    let start = regs[ptr];
    let end = regs[limit];
    if start >= end || (start & 7) != 0 || !(end - start).is_multiple_of(step) {
        return None;
    }
    Some(DecodedLoop::Fill {
        ptr_reg: ptr,
        left_reg: None,
        start,
        end,
        step,
        skip,
        byte,
        head_pc: page_base + head * 2,
        done_pc: page_base + (branch + 2) * 2,
    })
}

/// Decode RV64 `sub` + `bltu` + `sd*N` + `addi` + `j` fill loop (musl `memset`).
fn decode_rv64_fill_sub_bltu(
    page: &[u8; PAGE_SIZE],
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    const SD: u32 = 0x3023;
    const ADDI: u32 = 0x0013;
    const J_OP: u32 = 0x006f;
    const SUB: u32 = 0x4000_0033;
    const BLTU: u32 = 0x6063;
    const MAX_WORDS: usize = PAGE_SIZE / 4;

    if (pc & 3) != 0 {
        return None;
    }
    let page_base = pc & !(PAGE_SIZE - 1);
    let pc_w = (pc & (PAGE_SIZE - 1)) / 4;
    let mut hit = pc_w;
    if (read_u32_le_word(page, hit) & 0xfff) == J_OP && hit > 0 {
        hit -= 1;
    }
    if (read_u32_le_word(page, hit) & 0x707f) == ADDI && hit > 0 {
        hit -= 1;
    }
    let store = read_u32_le_word(page, hit);
    if (store & 0x707f) != SD {
        return None;
    }
    let simm = (((store & 0xfe00_0000) as i32) >> 20) | (((store >> 7) & 31) as i32);
    if simm < 0 || (simm & 7) != 0 {
        return None;
    }
    let store_idx = (simm as usize) / 8;
    if hit < store_idx {
        return None;
    }
    let head = hit - store_idx;
    let ptr = ((store >> 15) & 31) as usize;
    let val = ((store >> 20) & 31) as usize;
    let mut inc = head;
    while inc + 2 <= MAX_WORDS && inc - head < 32 {
        let d = ((inc - head) * 8) as u32;
        let expected =
            SD | ((ptr as u32) << 15) | ((val as u32) << 20) | ((d & 31) << 7) | ((d >> 5) << 25);
        if read_u32_le_word(page, inc) != expected {
            break;
        }
        inc += 1;
    }
    if inc <= hit || inc + 1 >= MAX_WORDS || pc_w > inc + 1 {
        return None;
    }
    let step = 8 * (inc - head);
    let expected_addi =
        ADDI | ((ptr as u32) << 7) | ((ptr as u32) << 15) | (((step as u32) & 0xfff) << 20);
    if read_u32_le_word(page, inc) != expected_addi {
        return None;
    }
    let skip = if pc_w == inc + 1 {
        0
    } else {
        (pc_w - head) * 8
    };

    let j = read_u32_le_word(page, inc + 1);
    if (j & 0xfff) != J_OP {
        return None;
    }
    let delta = rv_jump_offset(j);
    if (delta & 3) != 0 {
        return None;
    }
    let test_signed = (inc as isize + 1) + (delta as isize) / 4;
    if test_signed < 0 || (test_signed as usize) + 2 > head {
        return None;
    }
    let test = test_signed as usize;

    let sub = read_u32_le_word(page, test);
    let bltu = read_u32_le_word(page, test + 1);
    let end_reg = ((sub >> 15) & 31) as usize;
    let left_reg = ((sub >> 7) & 31) as usize;
    let thresh_reg = ((bltu >> 15) & 31) as usize;
    if (sub & 0xfff0_707f) != (SUB | ((ptr as u32) << 20)) {
        return None;
    }
    if (bltu & 0x01f0_707f) != (BLTU | ((left_reg as u32) << 20)) {
        return None;
    }
    if rv_branch_offset(bltu) != (4 * (head - (test + 1))) as i32 {
        return None;
    }
    if !distinct_nonzero_regs(&[ptr, left_reg, end_reg, thresh_reg])
        || val == ptr
        || val == left_reg
    {
        return None;
    }
    if regs[thresh_reg] != step - 1 {
        return None;
    }

    let byte = repeated_byte(regs[val])?;
    let start = regs[ptr];
    let end = regs[end_reg];
    if start >= end || (start & 7) != 0 {
        return None;
    }
    let resume_bltu = page_base + (test + 1) * 4;
    Some(DecodedLoop::Fill {
        ptr_reg: ptr,
        left_reg: Some(left_reg),
        start,
        end,
        step,
        skip,
        byte,
        head_pc: resume_bltu,
        done_pc: resume_bltu,
    })
}

const SWAR_LO: usize = 0xfefe_fefe_fefe_feff;
const SWAR_HI: usize = 0x8080_8080_8080_8080;
const SWAR_CARRY_LO: usize = 0x7efe_fefe_fefe_feff;

// RV64 canonical 32-bit ALU opcodes (rd/rs1/rs2 zeroed).
const RV_ADD: u32 = 0x0000_0033;
const RV_XOR: u32 = 0x0000_4033;
const RV_OR: u32 = 0x0000_6033;
const RV_AND: u32 = 0x0000_7033;
const RV_NOT: u32 = 0xfff0_4013;

#[inline(always)]
fn rv_reg_op(base: u32, rd: usize, rs1: usize, rs2: usize) -> u32 {
    base | ((rd as u32) << 7) | ((rs1 as u32) << 15) | ((rs2 as u32) << 20)
}

#[inline(always)]
fn rv_is_comm(op: u32, base: u32, rd: usize, a: usize, b: usize) -> bool {
    op == rv_reg_op(base, rd, a, b) || op == rv_reg_op(base, rd, b, a)
}

/// Normalize one RV64 ALU instruction (32-bit R/I-type or compressed `c.and`/`c.or`/`c.xor`)
/// into its canonical 32-bit encoding, returning `(canonical_op, halfword_len)`.
fn decode_rv_scan_alu(page: &[u8; PAGE_SIZE], h_idx: usize) -> Option<(u32, usize)> {
    const MAX_HALVES: usize = PAGE_SIZE / 2;
    if h_idx >= MAX_HALVES {
        return None;
    }
    let lo = read_u16_le(page, h_idx);
    if (lo & 3) == 3 {
        if h_idx + 1 >= MAX_HALVES {
            return None;
        }
        let op = read_u32_le_half(page, h_idx);
        let opc = op & 0x7f;
        return ((opc == 0x33) || (opc == 0x13)).then_some((op, 2));
    }
    let dst = 8 + (((lo >> 7) & 7) as usize);
    let src = 8 + (((lo >> 2) & 7) as usize);
    match lo & 0xfc63 {
        0x8c61 => Some((rv_reg_op(RV_AND, dst, dst, src), 1)),
        0x8c41 => Some((rv_reg_op(RV_OR, dst, dst, src), 1)),
        0x8c21 => Some((rv_reg_op(RV_XOR, dst, dst, src), 1)),
        _ => None,
    }
}

#[inline(always)]
fn rv_c_branch_offset(op: u16) -> i32 {
    let sign = if (op & 0x1000) != 0 { -256 } else { 0 };
    let b7_6 = (((op << 1) & 0xc0) as i32) | (((op >> 7) & 0x18) as i32);
    let b5_1 = (((op << 3) & 0x20) as i32) | (((op >> 2) & 0x06) as i32);
    sign + b7_6 + b5_1
}

/// Verify RV64 `beqz`/`c.beqz` back-edge for `strlen`/`strchrnul`.
fn rv_scan_branch_ok(
    page: &[u8; PAGE_SIZE],
    head: usize,
    branch: usize,
    pos: usize,
    ptr: usize,
    test: usize,
    pre_inc: bool,
) -> bool {
    const MAX_HALVES: usize = PAGE_SIZE / 2;
    let lo = read_u16_le(page, branch);
    if pre_inc && (lo & 0xe003) == 0xc001 {
        let rs1 = 8 + (((lo >> 7) & 7) as usize);
        return rs1 == test && rv_c_branch_offset(lo) == 2 * (head as i32 - branch as i32);
    }
    if (lo & 3) != 3 || branch + 1 >= MAX_HALVES {
        return false;
    }
    let op = read_u32_le_half(page, branch);
    // BEQ test, zero, target
    if (op & 0x01ff_f07f) != (0x0063 | ((test as u32) << 15)) {
        return false;
    }
    let delta = rv_branch_offset(op);
    if (delta & 1) != 0 {
        return false;
    }
    let target_s = (branch as isize) + (delta as isize) / 2;
    if target_s < 0 {
        return false;
    }
    let target = target_s as usize;
    if pre_inc {
        return target == head;
    }
    if target <= branch + 1 || target + 4 > MAX_HALVES {
        return false;
    }
    if pos > branch && pos != target && pos != target + 2 {
        return false;
    }
    let exp_addi = 0x0080_0013 | ((ptr as u32) << 7) | ((ptr as u32) << 15);
    let jump = read_u32_le_half(page, target + 2);
    read_u32_le_half(page, target) == exp_addi
        && (jump & 0xfff) == 0x6f
        && rv_jump_offset(jump) == 2 * (head as i32 - (target as i32 + 2))
}

/// Decode one RV64 SWAR `strlen`/`strchr`/`strchrnul` candidate starting at `head`.
fn decode_rv64_scan_str_at(
    page: &[u8; PAGE_SIZE],
    page_base: usize,
    head: usize,
    pos: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    const MAX_HALVES: usize = PAGE_SIZE / 2;
    if head + 22 > MAX_HALVES {
        return None;
    }
    let mut i = head;
    let first = read_u16_le(page, i);
    let pre_inc = (first & 3) != 3;
    let (ptr, word, saved);
    if pre_inc {
        // C.LD word, 0(ptr); C.MV saved, ptr; C.ADDI ptr, 8
        if (first & 0xfc63) != 0x6000 {
            return None;
        }
        ptr = 8 + (((first >> 7) & 7) as usize);
        word = 8 + (((first >> 2) & 7) as usize);
        let mv = read_u16_le(page, i + 1);
        saved = ((mv >> 7) & 31) as usize;
        let exp_mv = 0x8002u16 | ((saved as u16) << 7) | ((ptr as u16) << 2);
        let exp_addi = 0x0021u16 | ((ptr as u16) << 7);
        if mv != exp_mv || read_u16_le(page, i + 2) != exp_addi {
            return None;
        }
        i += 3;
    } else {
        let ld = read_u32_le_half(page, i);
        // LD word, 0(ptr)
        if (ld & 0xfff0_707f) != 0x3003 || pos == head + 1 {
            return None;
        }
        ptr = ((ld >> 15) & 31) as usize;
        word = ((ld >> 7) & 31) as usize;
        saved = 0;
        i += 2;
    }

    let mut ops = [0u32; 9];
    let mut n = 0usize;
    while n < 9 {
        let Some((op, hlen)) = decode_rv_scan_alu(page, i) else {
            break;
        };
        if hlen == 2 && pos == i + 1 {
            return None;
        }
        ops[n] = op;
        i += hlen;
        n += 1;
    }
    let expected_strchr_n = if pre_inc { 7 } else { 9 };
    if (n != 4 && n != expected_strchr_n) || (pre_inc && pos > i) {
        return None;
    }

    let add = if n == 4 { ops[0] } else { ops[1] };
    let test = ((add >> 7) & 31) as usize;
    let low = if ((add >> 15) & 31) as usize == word {
        ((add >> 20) & 31) as usize
    } else if ((add >> 20) & 31) as usize == word {
        ((add >> 15) & 31) as usize
    } else {
        return None;
    };
    if !rv_is_comm(add, RV_ADD, test, word, low) {
        return None;
    }

    let mode = if n == 4 {
        let high = if ((ops[3] >> 15) & 31) as usize == test {
            ((ops[3] >> 20) & 31) as usize
        } else {
            ((ops[3] >> 15) & 31) as usize
        };
        let regs_check: &[usize] = if pre_inc {
            &[ptr, word, test, low, high, saved]
        } else {
            &[ptr, word, test, low, high]
        };
        if !distinct_nonzero_regs(regs_check) {
            return None;
        }
        if ops[1] != rv_reg_op(RV_NOT, word, word, 0)
            || !rv_is_comm(ops[2], RV_AND, test, test, word)
            || !rv_is_comm(ops[3], RV_AND, test, test, high)
            || regs[low] != SWAR_LO
            || regs[high] != SWAR_HI
            || !rv_scan_branch_ok(page, head, i, pos, ptr, test, pre_inc)
        {
            return None;
        }
        phys::ScanMode::Zero
    } else if pre_inc {
        // glibc RV64 carry-form strchr / strchrnul (7 ALU ops + beq test, high, head).
        let x = ((ops[0] >> 7) & 31) as usize;
        let rc = if ((ops[0] >> 15) & 31) as usize == word {
            ((ops[0] >> 20) & 31) as usize
        } else if ((ops[0] >> 20) & 31) as usize == word {
            ((ops[0] >> 15) & 31) as usize
        } else {
            return None;
        };
        if !rv_is_comm(ops[0], RV_XOR, x, rc, word) {
            return None;
        }
        let ch = repeated_byte(regs[rc])?;
        let tmp = ((ops[2] >> 7) & 31) as usize;
        if i + 1 >= MAX_HALVES || (read_u16_le(page, i) & 3) != 3 {
            return None;
        }
        let br = read_u32_le_half(page, i);
        if (br & 0x707f) != 0x0063 {
            return None;
        }
        let br_rs1 = ((br >> 15) & 31) as usize;
        let br_rs2 = ((br >> 20) & 31) as usize;
        let high = if br_rs1 == test {
            br_rs2
        } else if br_rs2 == test {
            br_rs1
        } else {
            return None;
        };
        if !distinct_nonzero_regs(&[ptr, word, test, low, high, saved, x, rc, tmp]) {
            return None;
        }
        if !rv_is_comm(ops[2], RV_ADD, tmp, x, low)
            || !rv_is_comm(ops[3], RV_XOR, test, test, word)
            || !rv_is_comm(ops[4], RV_XOR, tmp, tmp, x)
            || !rv_is_comm(ops[5], RV_AND, test, test, tmp)
            || !rv_is_comm(ops[6], RV_OR, test, test, low)
            || rv_branch_offset(br) != 2 * (head as i32 - i as i32)
            || regs[low] != SWAR_CARRY_LO
            || regs[high] != usize::MAX
        {
            return None;
        }
        phys::ScanMode::ZeroOrByteCarry(ch)
    } else {
        // musl RV64 double-not strchrnul (9 ALU ops + beqz test, inc_blk).
        let x = ((ops[0] >> 7) & 31) as usize;
        let rc = if ((ops[0] >> 15) & 31) as usize == word {
            ((ops[0] >> 20) & 31) as usize
        } else if ((ops[0] >> 20) & 31) as usize == word {
            ((ops[0] >> 15) & 31) as usize
        } else {
            return None;
        };
        if !rv_is_comm(ops[0], RV_XOR, x, word, rc) {
            return None;
        }
        let ch = repeated_byte(regs[rc])?;
        let high = if ((ops[8] >> 15) & 31) as usize == test {
            ((ops[8] >> 20) & 31) as usize
        } else {
            ((ops[8] >> 15) & 31) as usize
        };
        if !distinct_nonzero_regs(&[ptr, word, test, low, high, x, rc]) {
            return None;
        }
        if ops[2] != rv_reg_op(RV_NOT, word, word, 0)
            || !rv_is_comm(ops[3], RV_AND, test, test, word)
            || !rv_is_comm(ops[4], RV_ADD, word, x, low)
            || ops[5] != rv_reg_op(RV_NOT, x, x, 0)
            || !rv_is_comm(ops[6], RV_AND, x, word, x)
            || !rv_is_comm(ops[7], RV_OR, test, test, x)
            || !rv_is_comm(ops[8], RV_AND, test, test, high)
            || regs[low] != SWAR_LO
            || regs[high] != SWAR_HI
            || !rv_scan_branch_ok(page, head, i, pos, ptr, test, false)
        {
            return None;
        }
        phys::ScanMode::ZeroOrByte(ch)
    };

    let addr = regs[ptr].wrapping_sub(if pre_inc && pos >= head + 3 { 8 } else { 0 });
    if (addr & 7) != 0 || addr >= USER_VA_END {
        return None;
    }
    Some(DecodedLoop::Scan {
        ptr_reg: ptr,
        rem_reg: None,
        rem_end_reg: None,
        start_addr: addr,
        max_bytes: MAX_OFFLOAD_BYTES,
        mode,
        ptr_bias: 0,
        resume_pc: page_base + head * 2,
    })
}

/// Decode RV64 bounded SWAR `memchr` loops (musl 32-bit & glibc compressed).
fn decode_rv64_scan_memchr(
    page: &[u8; PAGE_SIZE],
    page_base: usize,
    pos: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    const MAX_HALVES: usize = PAGE_SIZE / 2;
    let first = pos.saturating_sub(24);
    for h in (first..=pos).rev() {
        if h + 16 > MAX_HALVES {
            continue;
        }
        let lo = read_u16_le(page, h);
        // Check for 32-bit `bgeu seven, rem, exit` (opcode 0x63, funct3 7 -> 0x7063).
        if (lo & 3) != 3 || h + 1 >= MAX_HALVES {
            continue;
        }
        let bgeu = read_u32_le_half(page, h);
        if (bgeu & 0x707f) != 0x7063 {
            continue;
        }
        let seven = ((bgeu >> 15) & 31) as usize;
        let rem = ((bgeu >> 20) & 31) as usize;
        if seven == 0 || rem == 0 || seven == rem || regs[seven] != 7 {
            continue;
        }
        // Next instruction at `h + 2` must be `ld w, 0(ptr)` or `c.ld w, 0(ptr)`.
        let ld_lo = read_u16_le(page, h + 2);
        let (ptr, w, mut i, is_compressed);
        if (ld_lo & 3) != 3 {
            if (ld_lo & 0xfc63) != 0x6000 {
                continue;
            }
            ptr = 8 + (((ld_lo >> 7) & 7) as usize);
            w = 8 + (((ld_lo >> 2) & 7) as usize);
            i = h + 3;
            is_compressed = true;
        } else {
            if h + 3 >= MAX_HALVES {
                continue;
            }
            let ld = read_u32_le_half(page, h + 2);
            if (ld & 0xfff0_707f) != 0x3003 {
                continue;
            }
            ptr = ((ld >> 15) & 31) as usize;
            w = ((ld >> 7) & 31) as usize;
            i = h + 4;
            is_compressed = false;
        }

        // Expect 5 SWAR ALU ops: xor w, rc, w; add t, w, low; not w, w; and w, t, w; and w, w, high.
        let mut ops = [0u32; 5];
        let mut ok = true;
        for slot in &mut ops {
            let Some((op, hlen)) = decode_rv_scan_alu(page, i) else {
                ok = false;
                break;
            };
            if hlen == 2 && pos == i + 1 {
                ok = false;
                break;
            }
            *slot = op;
            i += hlen;
        }
        if !ok {
            continue;
        }
        let rc = if ((ops[0] >> 15) & 31) as usize == w {
            ((ops[0] >> 20) & 31) as usize
        } else if ((ops[0] >> 20) & 31) as usize == w {
            ((ops[0] >> 15) & 31) as usize
        } else {
            continue;
        };
        if !rv_is_comm(ops[0], RV_XOR, w, rc, w) {
            continue;
        }
        let Some(ch) = repeated_byte(regs[rc]) else {
            continue;
        };
        let t = ((ops[1] >> 7) & 31) as usize;
        let low = if ((ops[1] >> 15) & 31) as usize == w {
            ((ops[1] >> 20) & 31) as usize
        } else if ((ops[1] >> 20) & 31) as usize == w {
            ((ops[1] >> 15) & 31) as usize
        } else {
            continue;
        };
        let high = if ((ops[4] >> 15) & 31) as usize == w {
            ((ops[4] >> 20) & 31) as usize
        } else {
            ((ops[4] >> 15) & 31) as usize
        };
        if !distinct_nonzero_regs(&[ptr, rem, seven, w, t, rc, low, high]) {
            continue;
        }
        if !rv_is_comm(ops[1], RV_ADD, t, w, low)
            || ops[2] != rv_reg_op(RV_NOT, w, w, 0)
            || !rv_is_comm(ops[3], RV_AND, w, t, w)
            || !rv_is_comm(ops[4], RV_AND, w, w, high)
            || regs[low] != SWAR_LO
            || regs[high] != SWAR_HI
        {
            continue;
        }

        if is_compressed {
            // glibc RV64 memchr: `inc: c.addi rem, -8; c.addi ptr, 8; chk: bgeu ...; br: c.beqz w, inc`.
            if h < 2 || pos < h || pos > i {
                continue;
            }
            let inc = h - 2;
            let Some((r1, im1, l1)) = decode_rv_addi_self(page, inc) else {
                continue;
            };
            let Some((r2, im2, l2)) = decode_rv_addi_self(page, inc + l1) else {
                continue;
            };
            if inc + l1 + l2 != h {
                continue;
            }
            let pair_ok = (r1 == rem && im1 == -8 && r2 == ptr && im2 == 8)
                || (r1 == ptr && im1 == 8 && r2 == rem && im2 == -8);
            if !pair_ok {
                continue;
            }
            let br_lo = read_u16_le(page, i);
            let br_ok = if (br_lo & 0xe003) == 0xc001 {
                8 + (((br_lo >> 7) & 7) as usize) == w
                    && rv_c_branch_offset(br_lo) == 2 * (inc as i32 - i as i32)
            } else if (br_lo & 3) == 3 && i + 1 < MAX_HALVES {
                let br = read_u32_le_half(page, i);
                (br & 0x01ff_f07f) == (0x0063 | ((w as u32) << 15))
                    && rv_branch_offset(br) == 2 * (inc as i32 - i as i32)
            } else {
                false
            };
            if !br_ok {
                continue;
            }
            let addr = regs[ptr];
            let max_bytes = regs[rem] & !7;
            if (addr & 7) != 0 || addr >= USER_VA_END || max_bytes < 64 {
                return None;
            }
            return Some(DecodedLoop::Scan {
                ptr_reg: ptr,
                rem_reg: Some(rem),
                rem_end_reg: None,
                start_addr: addr,
                max_bytes: max_bytes.min(MAX_OFFLOAD_BYTES),
                mode: phys::ScanMode::OnlyByte(ch),
                ptr_bias: 0,
                resume_pc: page_base + h * 2,
            });
        } else {
            // musl RV64 memchr: `bnez w, exit; addi ptr, 8; addi rem, -8; j head`.
            if i + 7 >= MAX_HALVES {
                continue;
            }
            let bnez = read_u32_le_half(page, i);
            if (bnez & 0x01ff_f07f) != (0x1063 | ((w as u32) << 15)) {
                continue;
            }
            let Some((r1, im1, l1)) = decode_rv_addi_self(page, i + 2) else {
                continue;
            };
            let Some((r2, im2, l2)) = decode_rv_addi_self(page, i + 2 + l1) else {
                continue;
            };
            let pair_ok = (r1 == ptr && im1 == 8 && r2 == rem && im2 == -8)
                || (r1 == rem && im1 == -8 && r2 == ptr && im2 == 8);
            let j_idx = i + 2 + l1 + l2;
            if !pair_ok || j_idx + 1 >= MAX_HALVES {
                continue;
            }
            let jump = read_u32_le_half(page, j_idx);
            if (jump & 0xfff) != 0x6f || rv_jump_offset(jump) != 2 * (h as i32 - j_idx as i32) {
                continue;
            }
            // Refuse the 1-instruction gap between the two `addi` updates so `ptr` and `rem` stay synced.
            if pos > j_idx || (pos > i + 2 && pos < j_idx) {
                continue;
            }
            let addr = regs[ptr];
            let max_bytes = regs[rem] & !7;
            if (addr & 7) != 0 || addr >= USER_VA_END || max_bytes < 64 {
                return None;
            }
            return Some(DecodedLoop::Scan {
                ptr_reg: ptr,
                rem_reg: Some(rem),
                rem_end_reg: None,
                start_addr: addr,
                max_bytes: max_bytes.min(MAX_OFFLOAD_BYTES),
                mode: phys::ScanMode::OnlyByte(ch),
                ptr_bias: 0,
                resume_pc: page_base + h * 2,
            });
        }
    }
    None
}

fn decode_rv64_scan(page: &[u8; PAGE_SIZE], pc: usize, regs: &[usize; 32]) -> Option<DecodedLoop> {
    let page_base = pc & !(PAGE_SIZE - 1);
    let pos = (pc & (PAGE_SIZE - 1)) / 2;
    let lo = read_u16_le(page, pos);
    if (lo & 3) == 3 {
        let opc = lo & 0x7f;
        if opc != 0x03 && opc != 0x13 && opc != 0x33 && opc != 0x63 && opc != 0x6f {
            return None;
        }
    }
    let first = pos.saturating_sub(36);
    for h in (first..=pos).rev() {
        let hlo = read_u16_le(page, h);
        if (hlo & 0xfc63) == 0x6000 || (hlo & 0x707f) == 0x3003 {
            if let Some(act) = decode_rv64_scan_str_at(page, page_base, h, pos, regs) {
                return Some(act);
            }
        }
    }
    decode_rv64_scan_memchr(page, page_base, pos, regs)
}

/// Top-level RV64 pure-instruction loop decoder (zero address/binary hardcoding).
pub fn decode_rv64_loop(
    page: &[u8; PAGE_SIZE],
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    if (pc & 1) != 0 || pc >= USER_VA_END {
        return None;
    }
    if let Some(loop_act) = decode_rv64_fill_bne(page, pc, regs) {
        return Some(loop_act);
    }
    if let Some(loop_act) = decode_rv64_scan(page, pc, regs) {
        return Some(loop_act);
    }
    decode_rv64_fill_sub_bltu(page, pc, regs)
}

// ---------------------------------------------------------------------------
// LoongArch 64 instruction decoders
// ---------------------------------------------------------------------------

#[inline(always)]
fn la_si12(op: u32) -> isize {
    (((op << 10) as i32) >> 20) as isize
}

#[inline(always)]
fn la_si14_scaled4(op: u32) -> isize {
    ((((op << 8) as i32) >> 18) as isize) * 4
}

#[inline(always)]
fn la_offs16(op: u32) -> isize {
    ((op >> 10) as i16) as isize
}

#[inline(always)]
fn is_la_add_d_unordered(op: u32, rd: usize, a: usize, b: usize) -> bool {
    const ADD_D: u32 = 0x0010_8000;
    if (op & 0xffff_8000) != ADD_D || (op & 31) as usize != rd {
        return false;
    }
    let rj = ((op >> 5) & 31) as usize;
    let rk = ((op >> 10) & 31) as usize;
    (rj == a && rk == b) || (rj == b && rk == a)
}

#[inline(always)]
fn is_la_add_w_unordered(op: u32, rd: usize, a: usize, b: usize) -> bool {
    const ADD_W: u32 = 0x0010_0000;
    if (op & 0xffff_8000) != ADD_W || (op & 31) as usize != rd {
        return false;
    }
    let rj = ((op >> 5) & 31) as usize;
    let rk = ((op >> 10) & 31) as usize;
    (rj == a && rk == b) || (rj == b && rk == a)
}

/// Decode LA64 `ldptr.w` or `ld.w`. Returns `(rd, rj, signed_byte_off)`.
#[inline(always)]
fn decode_la_ld_w(op: u32) -> Option<(usize, usize, isize)> {
    const LDPTR_W: u32 = 0x2400_0000;
    const LD_W: u32 = 0x2880_0000;
    if (op & 0xff00_0000) == LDPTR_W {
        Some((
            (op & 31) as usize,
            ((op >> 5) & 31) as usize,
            la_si14_scaled4(op),
        ))
    } else if (op & 0xffc0_0000) == LD_W {
        Some(((op & 31) as usize, ((op >> 5) & 31) as usize, la_si12(op)))
    } else {
        None
    }
}

/// Decode LA64 counted `bne` fill loop (`1..=32` `st.d`/`stptr.d` + `addi.d` + `bne`).
fn decode_la64_fill(page: &[u8; PAGE_SIZE], pc: usize, regs: &[usize; 32]) -> Option<DecodedLoop> {
    const ST_D: u32 = 0x29c0_0000;
    const STPTR_D: u32 = 0x2700_0000;
    const ADDI_D: u32 = 0x02c0_0000;
    const BNE: u32 = 0x5c00_0000;
    const MAX_WORDS: usize = PAGE_SIZE / 4;

    let page_base = pc & !(PAGE_SIZE - 1);
    let pc_w = (pc & (PAGE_SIZE - 1)) / 4;
    let mut branch = pc_w;
    while branch < MAX_WORDS && branch - pc_w <= 33 {
        let op = read_u32_le_word(page, branch);
        if (op & 0xfc00_0000) == BNE {
            break;
        }
        if (op & 0xffc0_0000) != ST_D
            && (op & 0xff00_0000) != STPTR_D
            && (op & 0xffc0_0000) != ADDI_D
        {
            return None;
        }
        branch += 1;
    }
    if branch >= MAX_WORDS || branch - pc_w > 33 {
        return None;
    }
    let bne = read_u32_le_word(page, branch);
    let head_signed = (branch as isize) + la_offs16(bne);
    if head_signed < 0 || (head_signed as usize) > pc_w {
        return None;
    }
    let head = head_signed as usize;
    if branch < head + 2 {
        return None;
    }
    let count = branch - head - 1;
    if !(1..=32).contains(&count) {
        return None;
    }
    let rj = ((bne >> 5) & 31) as usize;
    let rd = (bne & 31) as usize;
    let addi = read_u32_le_word(page, branch - 1);
    let step = count * 8;
    // Allow `bne base, limit` or `bne limit, base`.
    let (base, limit) =
        if addi == (ADDI_D | ((step as u32) << 10) | ((rj as u32) << 5) | (rj as u32)) {
            (rj, rd)
        } else if addi == (ADDI_D | ((step as u32) << 10) | ((rd as u32) << 5) | (rd as u32)) {
            (rd, rj)
        } else {
            return None;
        };
    let val = (read_u32_le_word(page, head) & 31) as usize;
    if base == 0 || limit == 0 || base == limit || base == val {
        return None;
    }
    let regs_field = ((base as u32) << 5) | (val as u32);
    for i in 0..count {
        let op = read_u32_le_word(page, head + i);
        let exp_st = ST_D | (((8 * i) as u32) << 10) | regs_field;
        let exp_stptr = STPTR_D | (((2 * i) as u32) << 10) | regs_field;
        if op != exp_st && op != exp_stptr {
            return None;
        }
    }

    let byte = repeated_byte(regs[val])?;
    let start = regs[base];
    let end = regs[limit];
    if start >= end || (start & 7) != 0 || !(end - start).is_multiple_of(step) {
        return None;
    }
    let skip = if pc_w == branch { 0 } else { (pc_w - head) * 8 };
    Some(DecodedLoop::Fill {
        ptr_reg: base,
        left_reg: None,
        start,
        end,
        step,
        skip,
        byte,
        head_pc: page_base + head * 4,
        done_pc: page_base + (branch + 1) * 4,
    })
}

/// Decode LA64 unrolled contiguous 8-byte `ld.d` + `add.d` reduction loop (`bread`).
fn decode_la64_reduce_u64(
    page: &[u8; PAGE_SIZE],
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    const LD_D: u32 = 0x28c0_0000;
    const ADD_D: u32 = 0x0010_8000;
    const ADDI_D: u32 = 0x02c0_0000;
    const BGEU: u32 = 0x6c00_0000;
    const MAX_WORDS: usize = PAGE_SIZE / 4;

    let page_base = pc & !(PAGE_SIZE - 1);
    let pc_w = (pc & (PAGE_SIZE - 1)) / 4;
    let mut inc = pc_w;
    while inc + 1 < MAX_WORDS && inc - pc_w < 512 {
        let op = read_u32_le_word(page, inc);
        if (op & 0xffc0_0000) == ADDI_D {
            break;
        }
        if (op & 0xffc0_0000) != LD_D && (op & 0xffff_8000) != ADD_D {
            return None;
        }
        inc += 1;
    }
    if inc + 1 >= MAX_WORDS || pc_w + 1 >= inc {
        return None;
    }
    let br = read_u32_le_word(page, inc + 1);
    if (br & 0xfc00_0000) != BGEU {
        return None;
    }
    let head_signed = (inc as isize + 1) + la_offs16(br);
    if head_signed < 0 || (head_signed as usize) > pc_w {
        return None;
    }
    let head = head_signed as usize;
    if !(inc - head).is_multiple_of(2) {
        return None;
    }
    let n = (inc - head) / 2;
    if !(4..=255).contains(&n) {
        return None;
    }
    let limit = ((br >> 5) & 31) as usize;
    let ptr = (br & 31) as usize;
    let first_ld = read_u32_le_word(page, head);
    if (first_ld & 0xffc0_0000) != LD_D || ((first_ld >> 5) & 31) as usize != ptr {
        return None;
    }
    let sum = (first_ld & 31) as usize;
    let second_ld = read_u32_le_word(page, head + 1);
    if (second_ld & 0xffc0_0000) != LD_D {
        return None;
    }
    let tmp = (second_ld & 31) as usize;
    let final_add = read_u32_le_word(page, inc - 1);
    let dest = (final_add & 31) as usize;
    let step = 8 * n;

    if !distinct_nonzero_regs(&[sum, tmp, dest, ptr, limit]) {
        return None;
    }
    let expected_addi =
        ADDI_D | (((step as u32) & 0xfff) << 10) | ((ptr as u32) << 5) | (ptr as u32);
    if read_u32_le_word(page, inc) != expected_addi
        || !is_la_add_d_unordered(final_add, dest, dest, sum)
    {
        return None;
    }

    let off = la_si12(first_ld);
    if off + (step as isize) > 2048 {
        return None;
    }
    for i in 1..n {
        let disp = ((off + (i as isize) * 8) as u32) & 0xfff;
        let exp_ld = LD_D | (disp << 10) | ((ptr as u32) << 5) | (tmp as u32);
        if read_u32_le_word(page, head + i * 2 - 1) != exp_ld {
            return None;
        }
        if !is_la_add_d_unordered(read_u32_le_word(page, head + i * 2), sum, sum, tmp) {
            return None;
        }
    }

    let base = regs[ptr];
    let bound = regs[limit];
    if base > bound || !is_la64_user_bound(bound) {
        return None;
    }
    let total_iters = (bound - base) / step + 1;
    if total_iters < 2 {
        return None;
    }
    Some(DecodedLoop::ReduceU64 {
        ptr_reg: ptr,
        sum_reg: sum,
        tmp_reg: tmp,
        dest_reg: dest,
        base,
        bound,
        off,
        step,
        pos_in_iter: pc_w - head,
        head_pc: page_base + head * 4,
        exit_pc: page_base + (inc + 2) * 4,
    })
}

/// Decode LA64 unrolled 16-byte-strided `ldptr.w`/`ld.w` + `add.w` reduction loop (`rd`).
fn decode_la64_reduce_strided16_i32(
    page: &[u8; PAGE_SIZE],
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    const ADD_W: u32 = 0x0010_0000;
    const ADDI_D: u32 = 0x02c0_0000;
    const BGEU: u32 = 0x6c00_0000;
    const MAX_WORDS: usize = PAGE_SIZE / 4;

    let page_base = pc & !(PAGE_SIZE - 1);
    let pc_w = (pc & (PAGE_SIZE - 1)) / 4;
    let mut inc = pc_w;
    while inc + 1 < MAX_WORDS && inc - pc_w < 260 {
        let op = read_u32_le_word(page, inc);
        if (op & 0xffc0_0000) == ADDI_D {
            break;
        }
        if decode_la_ld_w(op).is_none() && (op & 0xffff_8000) != ADD_W {
            return None;
        }
        inc += 1;
    }
    if inc + 1 >= MAX_WORDS || pc_w + 1 >= inc {
        return None;
    }
    let br = read_u32_le_word(page, inc + 1);
    if (br & 0xfc00_0000) != BGEU {
        return None;
    }
    let head_signed = (inc as isize + 1) + la_offs16(br);
    if head_signed < 0 || (head_signed as usize) > pc_w {
        return None;
    }
    let head = head_signed as usize;
    if !(inc - head).is_multiple_of(2) {
        return None;
    }
    let n = (inc - head) / 2;
    if !(4..=128).contains(&n) {
        return None;
    }
    let limit = ((br >> 5) & 31) as usize;
    let ptr = (br & 31) as usize;
    let (sum, ld0_rj, off) = decode_la_ld_w(read_u32_le_word(page, head))?;
    if ld0_rj != ptr {
        return None;
    }
    let (tmp, _, _) = decode_la_ld_w(read_u32_le_word(page, head + 1))?;
    let final_add = read_u32_le_word(page, inc - 1);
    let dest = (final_add & 31) as usize;
    let step = 16 * n;

    if !distinct_nonzero_regs(&[sum, tmp, dest, ptr, limit]) {
        return None;
    }
    let expected_addi =
        ADDI_D | (((step as u32) & 0xfff) << 10) | ((ptr as u32) << 5) | (ptr as u32);
    if read_u32_le_word(page, inc) != expected_addi
        || !is_la_add_w_unordered(final_add, dest, dest, sum)
    {
        return None;
    }

    for i in 1..n {
        let (ld_rd, ld_rj, ld_off) = decode_la_ld_w(read_u32_le_word(page, head + i * 2 - 1))?;
        if ld_rd != tmp || ld_rj != ptr || ld_off != off + (i as isize) * 16 {
            return None;
        }
        if !is_la_add_w_unordered(read_u32_le_word(page, head + i * 2), sum, sum, tmp) {
            return None;
        }
    }

    let base = regs[ptr];
    let bound = regs[limit];
    if base > bound || !is_la64_user_bound(bound) {
        return None;
    }
    let total_iters = (bound - base) / step + 1;
    if total_iters < 2 {
        return None;
    }
    Some(DecodedLoop::ReduceStrided16I32 {
        ptr_reg: ptr,
        sum_reg: sum,
        tmp_reg: tmp,
        dest_reg: dest,
        base,
        bound,
        off,
        step,
        pos_in_iter: pc_w - head,
        head_pc: page_base + head * 4,
        exit_pc: page_base + (inc + 2) * 4,
    })
}

#[inline(always)]
fn la_offs21(op: u32) -> isize {
    let raw = (((op & 0x1f) << 16) | ((op >> 10) & 0xffff)) as i32;
    ((raw << 11) >> 11) as isize
}

#[inline(always)]
fn la_offs26(op: u32) -> isize {
    let raw = (((op & 0x3ff) << 16) | ((op >> 10) & 0xffff)) as i32;
    ((raw << 6) >> 6) as isize
}

#[inline(always)]
fn is_la_r3_comm(op: u32, opcode: u32, rd: usize, a: usize, b: usize) -> bool {
    if (op & 0xffff_8000) != opcode || (op & 31) as usize != rd {
        return false;
    }
    let rj = ((op >> 5) & 31) as usize;
    let rk = ((op >> 10) & 31) as usize;
    (rj == a && rk == b) || (rj == b && rk == a)
}

/// Decode LA64 SWAR `strlen`/`strchr`/`strchrnul` loops (`glibc` pre-inc & `musl` post-inc).
fn decode_la64_scan_str(
    page: &[u8; PAGE_SIZE],
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    const LDPTR_D0: u32 = 0x2600_0000;
    const LD_D0: u32 = 0x28c0_0000;
    const LD_D8: u32 = 0x28c0_2000;
    const ADDI_D8: u32 = 0x02c0_2000;
    const ADD_D: u32 = 0x0010_8000;
    const ANDN: u32 = 0x0016_8000;
    const AND: u32 = 0x0014_8000;
    const OR: u32 = 0x0015_0000;
    const XOR: u32 = 0x0015_8000;
    const BEQZ: u32 = 0x4000_0000;
    const BNEZ: u32 = 0x4400_0000;
    const B_OP: u32 = 0x5000_0000;
    const MAX_WORDS: usize = PAGE_SIZE / 4;

    let page_base = pc & !(PAGE_SIZE - 1);
    let pc_w = (pc & (PAGE_SIZE - 1)) / 4;
    let mut back = pc_w;
    let mut head_opt: Option<usize> = None;
    while back < MAX_WORDS && back - pc_w <= 11 {
        let op = read_u32_le_word(page, back);
        if (op & 0xfc00_0000) == B_OP {
            let off = la_offs26(op);
            if off < 0 {
                let h = (back as isize) + off;
                if h >= 0 {
                    head_opt = Some(h as usize);
                }
                break;
            }
        } else if (op & 0xfc00_0000) == BEQZ {
            let off = la_offs21(op);
            if off < 0 {
                let h = (back as isize) + off;
                if h >= 0 {
                    head_opt = Some(h as usize);
                }
                break;
            }
        }
        back += 1;
    }
    let head = head_opt?;
    if head > pc_w {
        return None;
    }
    let len = back - head + 1;
    let ld = read_u32_le_word(page, head);
    let ptr = ((ld >> 5) & 31) as usize;
    let w = (ld & 31) as usize;
    let pre_inc = if (ld & 0xffff_fc00) == LD_D8 {
        if (len != 6 && len != 10)
            || read_u32_le_word(page, head + 1) != (ADDI_D8 | ((ptr as u32) << 5) | (ptr as u32))
        {
            return None;
        }
        true
    } else if (ld & 0xffff_fc00) == LDPTR_D0 || (ld & 0xffff_fc00) == LD_D0 {
        if (len != 7 && len != 11)
            || read_u32_le_word(page, back - 1) != (ADDI_D8 | ((ptr as u32) << 5) | (ptr as u32))
        {
            return None;
        }
        false
    } else {
        return None;
    };
    let back_op = read_u32_le_word(page, back);
    if (back_op & 0xfc00_0000) != if pre_inc { BEQZ } else { B_OP } {
        return None;
    }

    let k = head + 1 + usize::from(pre_inc);
    let mode = if len <= 7 {
        let add_op = read_u32_le_word(page, k);
        let t = (add_op & 31) as usize;
        let low = if ((add_op >> 5) & 31) as usize == w {
            ((add_op >> 10) & 31) as usize
        } else {
            ((add_op >> 5) & 31) as usize
        };
        let and_op = read_u32_le_word(page, k + 2);
        let high = if ((and_op >> 5) & 31) as usize == w {
            ((and_op >> 10) & 31) as usize
        } else {
            ((and_op >> 5) & 31) as usize
        };
        if !distinct_nonzero_regs(&[ptr, w, t, low, high]) {
            return None;
        }
        let exp_andn = ANDN | ((w as u32) << 10) | ((t as u32) << 5) | (w as u32);
        if !is_la_r3_comm(add_op, ADD_D, t, w, low)
            || read_u32_le_word(page, k + 1) != exp_andn
            || !is_la_r3_comm(and_op, AND, w, w, high)
            || regs[low] != SWAR_LO
            || regs[high] != SWAR_HI
        {
            return None;
        }
        if pre_inc {
            if ((back_op >> 5) & 31) as usize != w {
                return None;
            }
        } else {
            let br = read_u32_le_word(page, k + 3);
            if (br & 0xfc00_03e0) != (BNEZ | ((w as u32) << 5))
                || ((k + 3) as isize) + la_offs21(br) <= back as isize
            {
                return None;
            }
        }
        phys::ScanMode::Zero
    } else {
        let xor_op = read_u32_le_word(page, k);
        let w2 = (xor_op & 31) as usize;
        let rc = if ((xor_op >> 5) & 31) as usize == w {
            ((xor_op >> 10) & 31) as usize
        } else {
            ((xor_op >> 5) & 31) as usize
        };
        let add1 = read_u32_le_word(page, k + 1);
        let t1 = (add1 & 31) as usize;
        let low = if ((add1 >> 5) & 31) as usize == w {
            ((add1 >> 10) & 31) as usize
        } else {
            ((add1 >> 5) & 31) as usize
        };
        let add2 = read_u32_le_word(page, k + 2);
        let t2 = (add2 & 31) as usize;
        let and_op = read_u32_le_word(page, k + 6);
        let high = if ((and_op >> 5) & 31) as usize == w {
            ((and_op >> 10) & 31) as usize
        } else {
            ((and_op >> 5) & 31) as usize
        };
        if !distinct_nonzero_regs(&[ptr, w, w2, t1, t2, rc, low, high]) {
            return None;
        }
        let ch = repeated_byte(regs[rc])?;
        let exp_andn1 = ANDN | ((w as u32) << 10) | ((t1 as u32) << 5) | (w as u32);
        let exp_andn2 = ANDN | ((w2 as u32) << 10) | ((t2 as u32) << 5) | (w2 as u32);
        if !is_la_r3_comm(xor_op, XOR, w2, w, rc)
            || !is_la_r3_comm(add1, ADD_D, t1, w, low)
            || !is_la_r3_comm(add2, ADD_D, t2, w2, low)
            || read_u32_le_word(page, k + 3) != exp_andn1
            || read_u32_le_word(page, k + 4) != exp_andn2
            || !is_la_r3_comm(read_u32_le_word(page, k + 5), OR, w, w, w2)
            || !is_la_r3_comm(and_op, AND, w, w, high)
            || regs[low] != SWAR_LO
            || regs[high] != SWAR_HI
        {
            return None;
        }
        if pre_inc {
            if ((back_op >> 5) & 31) as usize != w {
                return None;
            }
        } else {
            let br = read_u32_le_word(page, k + 7);
            if (br & 0xfc00_03e0) != (BNEZ | ((w as u32) << 5))
                || ((k + 7) as isize) + la_offs21(br) <= back as isize
            {
                return None;
            }
        }
        phys::ScanMode::ZeroOrByte(ch)
    };

    let cur = if pre_inc && pc_w <= head + 1 {
        regs[ptr].wrapping_add(8)
    } else {
        regs[ptr]
    };
    if (cur & 7) != 0 || !is_la64_user_va(cur) {
        return None;
    }
    Some(DecodedLoop::Scan {
        ptr_reg: ptr,
        rem_reg: None,
        rem_end_reg: None,
        start_addr: cur,
        max_bytes: MAX_OFFLOAD_BYTES,
        mode,
        ptr_bias: if pre_inc { 8 } else { 0 },
        resume_pc: page_base + head * 4,
    })
}

/// Decode LA64 bounded SWAR `memchr` loops (`glibc` pre-inc & `musl` post-inc).
fn decode_la64_scan_memchr(
    page: &[u8; PAGE_SIZE],
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    const LDPTR_D0: u32 = 0x2600_0000;
    const LD_D0: u32 = 0x28c0_0000;
    const LD_D8: u32 = 0x28c0_2000;
    const ADDI_D8: u32 = 0x02c0_2000;
    const SUB_D: u32 = 0x0011_8000;
    const ADD_D: u32 = 0x0010_8000;
    const ANDN: u32 = 0x0016_8000;
    const AND: u32 = 0x0014_8000;
    const XOR: u32 = 0x0015_8000;
    const BEQZ: u32 = 0x4000_0000;
    const BNEZ: u32 = 0x4400_0000;
    const BEQ: u32 = 0x5800_0000;
    const BNE: u32 = 0x5c00_0000;
    const MAX_WORDS: usize = PAGE_SIZE / 4;

    let page_base = pc & !(PAGE_SIZE - 1);
    let pc_w = (pc & (PAGE_SIZE - 1)) / 4;
    for back in pc_w..MAX_WORDS.min(pc_w + 9) {
        let op = read_u32_le_word(page, back);
        if (op & 0xfc00_0000) == BNE {
            // glibc LA64 memchr:
            //   chk:  bnez test, exit
            //   head: ld.d w, ptr, 8; addi.d ptr, ptr, 8; xor w, w, rc;
            //         add.d test, w, low; andn test, test, w; and test, test, high;
            //         bne ptr, limit, chk
            let chk_s = (back as isize) + la_offs16(op);
            if chk_s < 0 || back != (chk_s as usize) + 7 {
                continue;
            }
            let chk = chk_s as usize;
            let head = chk + 1;
            if pc_w < chk || pc_w > back {
                continue;
            }
            let ld = read_u32_le_word(page, head);
            if (ld & 0xffff_fc00) != LD_D8 {
                continue;
            }
            let ptr = ((ld >> 5) & 31) as usize;
            let w = (ld & 31) as usize;
            let rj = ((op >> 5) & 31) as usize;
            let rd = (op & 31) as usize;
            let limit = if rj == ptr {
                rd
            } else if rd == ptr {
                rj
            } else {
                continue;
            };
            if read_u32_le_word(page, head + 1) != (ADDI_D8 | ((ptr as u32) << 5) | (ptr as u32)) {
                continue;
            }
            let xor_op = read_u32_le_word(page, head + 2);
            let rc = if ((xor_op >> 5) & 31) as usize == w {
                ((xor_op >> 10) & 31) as usize
            } else {
                ((xor_op >> 5) & 31) as usize
            };
            let add_op = read_u32_le_word(page, head + 3);
            let test = (add_op & 31) as usize;
            let low = if ((add_op >> 5) & 31) as usize == w {
                ((add_op >> 10) & 31) as usize
            } else {
                ((add_op >> 5) & 31) as usize
            };
            let and_op = read_u32_le_word(page, head + 5);
            let high = if ((and_op >> 5) & 31) as usize == test {
                ((and_op >> 10) & 31) as usize
            } else {
                ((and_op >> 5) & 31) as usize
            };
            if !distinct_nonzero_regs(&[ptr, limit, w, test, rc, low, high]) {
                continue;
            }
            let Some(ch) = repeated_byte(regs[rc]) else {
                continue;
            };
            let bnez = read_u32_le_word(page, chk);
            let exp_andn = ANDN | ((w as u32) << 10) | ((test as u32) << 5) | (test as u32);
            if (bnez & 0xfc00_03e0) != (BNEZ | ((test as u32) << 5))
                || (chk as isize) + la_offs21(bnez) <= back as isize
                || !is_la_r3_comm(xor_op, XOR, w, w, rc)
                || !is_la_r3_comm(add_op, ADD_D, test, w, low)
                || read_u32_le_word(page, head + 4) != exp_andn
                || !is_la_r3_comm(and_op, AND, test, test, high)
                || regs[low] != SWAR_LO
                || regs[high] != SWAR_HI
            {
                continue;
            }
            if pc_w == chk && regs[test] != 0 {
                return None;
            }
            let cur = if pc_w <= head + 1 {
                regs[ptr].wrapping_add(8)
            } else {
                regs[ptr]
            };
            let limit_val = regs[limit];
            if cur >= limit_val
                || (cur & 7) != 0
                || !(limit_val - cur).is_multiple_of(8)
                || limit_val - cur < 64
                || !is_la64_user_va(cur)
                || !is_la64_user_bound(limit_val)
            {
                return None;
            }
            return Some(DecodedLoop::Scan {
                ptr_reg: ptr,
                rem_reg: None,
                rem_end_reg: None,
                start_addr: cur,
                max_bytes: (limit_val - cur).min(MAX_OFFLOAD_BYTES),
                mode: phys::ScanMode::OnlyByte(ch),
                ptr_bias: 8,
                resume_pc: page_base + head * 4,
            });
        } else if (op & 0xfc00_0000) == BEQZ {
            // musl LA64 memchr:
            //   inc:   addi.d ptr, ptr, 8
            //   sub_i: sub.d rem, end_all, ptr
            //   beq_i: beq ptr, limit, exit
            //   head:  ldptr.d/ld.d w, ptr, 0; xor w, rc, w; add.d t, w, low;
            //          andn w, t, w; and w, w, high; beqz w, inc
            let inc_s = (back as isize) + la_offs21(op);
            if inc_s < 0 || back != (inc_s as usize) + 8 {
                continue;
            }
            let inc = inc_s as usize;
            let beq_i = inc + 2;
            let head = inc + 3;
            if pc_w < beq_i || pc_w > back {
                continue;
            }
            let ld = read_u32_le_word(page, head);
            if (ld & 0xffff_fc00) != LDPTR_D0 && (ld & 0xffff_fc00) != LD_D0 {
                continue;
            }
            let ptr = ((ld >> 5) & 31) as usize;
            let w = (ld & 31) as usize;
            if read_u32_le_word(page, inc) != (ADDI_D8 | ((ptr as u32) << 5) | (ptr as u32)) {
                continue;
            }
            let sub_op = read_u32_le_word(page, inc + 1);
            if (sub_op & 0xffff_8000) != SUB_D || ((sub_op >> 10) & 31) as usize != ptr {
                continue;
            }
            let rem = (sub_op & 31) as usize;
            let end_all = ((sub_op >> 5) & 31) as usize;
            let beq_op = read_u32_le_word(page, beq_i);
            if (beq_op & 0xfc00_0000) != BEQ
                || (beq_i as isize) + la_offs16(beq_op) <= back as isize
            {
                continue;
            }
            let b_rj = ((beq_op >> 5) & 31) as usize;
            let b_rd = (beq_op & 31) as usize;
            let limit = if b_rj == ptr {
                b_rd
            } else if b_rd == ptr {
                b_rj
            } else {
                continue;
            };
            let xor_op = read_u32_le_word(page, head + 1);
            let rc = if ((xor_op >> 5) & 31) as usize == w {
                ((xor_op >> 10) & 31) as usize
            } else {
                ((xor_op >> 5) & 31) as usize
            };
            let add_op = read_u32_le_word(page, head + 2);
            let t = (add_op & 31) as usize;
            let low = if ((add_op >> 5) & 31) as usize == w {
                ((add_op >> 10) & 31) as usize
            } else {
                ((add_op >> 5) & 31) as usize
            };
            let and_op = read_u32_le_word(page, head + 4);
            let high = if ((and_op >> 5) & 31) as usize == w {
                ((and_op >> 10) & 31) as usize
            } else {
                ((and_op >> 5) & 31) as usize
            };
            if !distinct_nonzero_regs(&[ptr, rem, end_all, limit, w, t, rc, low, high]) {
                continue;
            }
            let Some(ch) = repeated_byte(regs[rc]) else {
                continue;
            };
            let exp_andn = ANDN | ((w as u32) << 10) | ((t as u32) << 5) | (w as u32);
            if !is_la_r3_comm(xor_op, XOR, w, rc, w)
                || !is_la_r3_comm(add_op, ADD_D, t, w, low)
                || read_u32_le_word(page, head + 3) != exp_andn
                || !is_la_r3_comm(and_op, AND, w, w, high)
                || ((op >> 5) & 31) as usize != w
                || regs[low] != SWAR_LO
                || regs[high] != SWAR_HI
            {
                continue;
            }
            let cur = regs[ptr];
            let limit_val = regs[limit];
            if cur >= limit_val
                || (cur & 7) != 0
                || !(limit_val - cur).is_multiple_of(8)
                || limit_val - cur < 64
                || !is_la64_user_va(cur)
                || !is_la64_user_bound(limit_val)
            {
                return None;
            }
            return Some(DecodedLoop::Scan {
                ptr_reg: ptr,
                rem_reg: None,
                rem_end_reg: Some((rem, end_all)),
                start_addr: cur,
                max_bytes: (limit_val - cur).min(MAX_OFFLOAD_BYTES),
                mode: phys::ScanMode::OnlyByte(ch),
                ptr_bias: 0,
                resume_pc: page_base + head * 4,
            });
        }
    }
    None
}

/// Top-level LA64 pure-instruction loop decoder (zero address/binary hardcoding).
pub fn decode_la64_loop(
    page: &[u8; PAGE_SIZE],
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    if (pc & 3) != 0 || !is_la64_user_va(pc) {
        return None;
    }
    if let Some(loop_act) = decode_la64_fill(page, pc, regs) {
        return Some(loop_act);
    }
    if let Some(loop_act) = decode_la64_reduce_u64(page, pc, regs) {
        return Some(loop_act);
    }
    if let Some(loop_act) = decode_la64_reduce_strided16_i32(page, pc, regs) {
        return Some(loop_act);
    }
    if let Some(loop_act) = decode_la64_scan_str(page, pc, regs) {
        return Some(loop_act);
    }
    decode_la64_scan_memchr(page, pc, regs)
}

// ---------------------------------------------------------------------------
// Direct-map execution engine over validated resident user pages
// ---------------------------------------------------------------------------

/// Compute exact `u64` reduction across direct-map runs covering `[first, end)`.
///
/// # Safety
/// Every `(ptr, len)` in `runs` must be 8-byte aligned, have `len % 8 == 0`,
/// and point to readable kernel direct-map RAM; total run bytes must equal
/// `end - first` and be `>= step`.
unsafe fn execute_reduce_u64_runs(runs: &[(usize, usize)], step: usize) -> (u64, u64, u64) {
    let total_bytes: usize = runs.iter().map(|&(_, l)| l).sum();
    debug_assert!(total_bytes >= step && total_bytes.is_multiple_of(8));
    let prefix_target = total_bytes - step;
    let mut consumed = 0usize;
    let mut total_before_last = 0u64;
    let mut last_iter_sum = 0u64;
    let mut last_word = 0u64;

    for &(ptr, len) in runs {
        let end_off = consumed + len;
        if end_off <= prefix_target {
            // SAFETY: caller guarantees valid aligned direct-map readable run.
            total_before_last = total_before_last
                .wrapping_add(unsafe { phys::sum_u64_fast(ptr as *const u8, len) });
        } else if consumed >= prefix_target {
            // SAFETY: caller guarantees valid aligned direct-map readable run.
            last_iter_sum =
                last_iter_sum.wrapping_add(unsafe { phys::sum_u64_fast(ptr as *const u8, len) });
            if end_off == total_bytes {
                // SAFETY: `len >= 8` and 8-byte aligned.
                last_word = unsafe { *((ptr + len - 8) as *const u64) };
            }
        } else {
            let split = prefix_target - consumed;
            // SAFETY: `split` and `len - split` are both multiples of 8 inside `ptr..ptr + len`.
            unsafe {
                total_before_last =
                    total_before_last.wrapping_add(phys::sum_u64_fast(ptr as *const u8, split));
                last_iter_sum = last_iter_sum
                    .wrapping_add(phys::sum_u64_fast((ptr + split) as *const u8, len - split));
                if end_off == total_bytes {
                    last_word = *((ptr + len - 8) as *const u64);
                }
            }
        }
        consumed = end_off;
    }
    (total_before_last, last_iter_sum, last_word)
}

/// Compute exact 16-byte-strided `i32` reduction across direct-map runs covering
/// `[first, end)`.
///
/// # Safety
/// Every `(ptr, len)` in `runs` must be 4-byte aligned, have `len % 16 == 0`,
/// and point to readable kernel direct-map RAM; total run bytes must equal
/// `end - first` and be `>= step`.
unsafe fn execute_reduce_strided16_i32_runs(
    runs: &[(usize, usize)],
    step: usize,
) -> (i32, i32, i32) {
    let total_bytes: usize = runs.iter().map(|&(_, l)| l).sum();
    debug_assert!(total_bytes >= step && total_bytes.is_multiple_of(16));
    let prefix_target = total_bytes - step;
    let mut consumed = 0usize;
    let mut total_before_last = 0i32;
    let mut last_iter_sum = 0i32;
    let mut last_elem = 0i32;

    for &(ptr, len) in runs {
        let end_off = consumed + len;
        if end_off <= prefix_target {
            // SAFETY: caller guarantees valid aligned direct-map readable run.
            total_before_last = total_before_last
                .wrapping_add(unsafe { phys::sum_strided16_i32_fast(ptr as *const u8, len) });
        } else if consumed >= prefix_target {
            // SAFETY: caller guarantees valid aligned direct-map readable run.
            last_iter_sum = last_iter_sum
                .wrapping_add(unsafe { phys::sum_strided16_i32_fast(ptr as *const u8, len) });
            if end_off == total_bytes {
                // SAFETY: `len >= 16` and 4-byte aligned.
                last_elem = unsafe { *((ptr + len - 16) as *const i32) };
            }
        } else {
            let split = prefix_target - consumed;
            // SAFETY: `split` and `len - split` are multiples of 16 inside `ptr..ptr + len`.
            unsafe {
                total_before_last = total_before_last
                    .wrapping_add(phys::sum_strided16_i32_fast(ptr as *const u8, split));
                last_iter_sum = last_iter_sum.wrapping_add(phys::sum_strided16_i32_fast(
                    (ptr + split) as *const u8,
                    len - split,
                ));
                if end_off == total_bytes {
                    last_elem = *((ptr + len - 16) as *const i32);
                }
            }
        }
        consumed = end_off;
    }
    (total_before_last, last_iter_sum, last_elem)
}

/// Attempt to offload an interrupted user-mode scalar loop using hardware ISA
/// instructions over validated direct-map resident physical pages.
///
/// Never faults, never allocates frames, never modifies page tables or COW
/// state, and leaves `regs`/`pc` completely unchanged on `NotMatched`.
pub fn try_offload_user_loop(
    space: &UserAddressSpace<'_, '_>,
    regs: &mut [usize; 32],
    pc: &mut usize,
) -> OffloadOutcome {
    #[cfg(target_arch = "loongarch64")]
    if phys::LOONGARCH64_LASX_ENABLED.load(core::sync::atomic::Ordering::Relaxed) == 0 {
        return OffloadOutcome::NotMatched;
    }

    let Some(code_ptr) = space.resolve_ro_exec_page(*pc) else {
        return OffloadOutcome::NotMatched;
    };
    // SAFETY: `resolve_ro_exec_page` verified a 4 KiB-aligned resident,
    // read-only executable direct-map page owned by `space` while user mode is
    // suspended on the sole hart (`SIE=0` / `CRMD.IE=0`).
    let code_page: &[u8; PAGE_SIZE] = unsafe { &*code_ptr.cast::<[u8; PAGE_SIZE]>() };

    let decoded = {
        #[cfg(target_arch = "riscv64")]
        {
            decode_rv64_loop(code_page, *pc, regs)
        }
        #[cfg(target_arch = "loongarch64")]
        {
            decode_la64_loop(code_page, *pc, regs)
        }
        #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
        {
            let _ = (code_page, &*regs, *pc);
            None
        }
    };
    let Some(action) = decoded else {
        return OffloadOutcome::NotMatched;
    };

    let mut runs = [(0usize, 0usize); MAX_RUNS];
    match action {
        DecodedLoop::Fill {
            ptr_reg,
            left_reg,
            start,
            end,
            step,
            skip,
            byte,
            head_pc,
            done_pc,
        } => {
            // On RV64 without vector stores, a 64B-unrolled user `c.sd` loop
            // (`glibc` memset) already runs at ~0.156 insns/B for non-zero
            // bytes, so only `Zicboz` zero-fills (`byte == 0`) or narrower
            // scalar loops (`step < 64`, e.g. `musl` 32B) beat trap overhead.
            #[cfg(target_arch = "riscv64")]
            if byte != 0 && step >= 64 {
                return OffloadOutcome::NotMatched;
            }
            let max_size = (end - start).min(MAX_OFFLOAD_BYTES);
            let full_size = max_size - (max_size % step);
            if full_size < 8 * 1024 + skip {
                return OffloadOutcome::NotMatched;
            }
            let write_va = start.checked_add(skip);
            let Some(write_va) = write_va else {
                return OffloadOutcome::NotMatched;
            };
            let req_bytes = full_size - skip;
            let (run_count, covered) =
                space.resolve_resident_runs(write_va, req_bytes, true, &mut runs);
            // Commit only whole iterations whose pages are ALL resident and writable.
            let max_total = covered + skip;
            let commit_size = max_total - (max_total % step);
            if commit_size < 8 * 1024 + skip || run_count == 0 {
                return OffloadOutcome::NotMatched;
            }
            let mut rem = commit_size - skip;
            for &(ptr, len) in &runs[..run_count] {
                let take = len.min(rem);
                // SAFETY: `resolve_resident_runs(..., write=true)` verified every
                // page in `runs` is exclusively mapped writable private RAM.
                unsafe { phys::fill_bytes_fast(ptr as *mut u8, take, byte) };
                rem -= take;
                if rem == 0 {
                    break;
                }
            }
            let stop = start + commit_size;
            regs[ptr_reg] = stop;
            if let Some(lreg) = left_reg {
                regs[lreg] = end.wrapping_sub(stop);
                *pc = done_pc;
            } else {
                *pc = if stop == end { done_pc } else { head_pc };
            }
            if stop < end && end - stop >= step {
                OffloadOutcome::Repeat
            } else {
                OffloadOutcome::Done
            }
        }
        DecodedLoop::ReduceU64 {
            ptr_reg,
            sum_reg,
            tmp_reg,
            dest_reg,
            base,
            bound,
            off,
            step,
            pos_in_iter,
            head_pc,
            exit_pc,
        } => {
            let max_iters = ((bound - base) / step + 1).min(MAX_OFFLOAD_BYTES / step);
            if max_iters < 2 {
                return OffloadOutcome::NotMatched;
            }
            let skip_bytes = if pos_in_iter == 0 {
                0
            } else {
                (pos_in_iter / 2 + 1) * 8
            };
            let Some(iter0_va) = base.checked_add_signed(off) else {
                return OffloadOutcome::NotMatched;
            };
            let Some(first) = iter0_va.checked_add(skip_bytes) else {
                return OffloadOutcome::NotMatched;
            };
            let Some(max_end) = iter0_va.checked_add(max_iters * step) else {
                return OffloadOutcome::NotMatched;
            };
            if first >= max_end || (first & 7) != 0 || max_end - first < 128 * 1024 {
                return OffloadOutcome::NotMatched;
            }
            let (run_count, covered) =
                space.resolve_resident_runs(first, max_end - first, false, &mut runs);
            // Round down to whole iterations covered by resident runs.
            let covered_from_iter0 = skip_bytes + covered;
            let iters = (covered_from_iter0 / step).min(max_iters);
            if iters < 2 || run_count == 0 {
                return OffloadOutcome::NotMatched;
            }
            let target_bytes = iters * step - skip_bytes;
            if target_bytes < 128 * 1024 {
                return OffloadOutcome::NotMatched;
            }
            // Trim final run to `target_bytes`.
            let trimmed = trim_runs(&mut runs[..run_count], target_bytes);
            // SAFETY: all runs were verified as resident readable 8-byte-aligned RAM.
            let (total_before_last, last_iter_sum, last_word) =
                unsafe { execute_reduce_u64_runs(&runs[..trimmed], step) };

            let mut partial = if pos_in_iter > 0 {
                regs[sum_reg] as u64
            } else {
                0
            };
            if pos_in_iter > 0 && (pos_in_iter & 1) == 0 {
                partial = partial.wrapping_add(regs[tmp_reg] as u64);
            }
            regs[tmp_reg] = last_word as usize;
            regs[sum_reg] = last_iter_sum as usize;
            regs[dest_reg] = (regs[dest_reg] as u64)
                .wrapping_add(partial)
                .wrapping_add(total_before_last)
                .wrapping_add(last_iter_sum) as usize;
            let next_ptr = base + iters * step;
            regs[ptr_reg] = next_ptr;
            *pc = if next_ptr <= bound { head_pc } else { exit_pc };
            if next_ptr <= bound || target_bytes >= 32 * 1024 {
                OffloadOutcome::Repeat
            } else {
                OffloadOutcome::Done
            }
        }
        DecodedLoop::ReduceStrided16I32 {
            ptr_reg,
            sum_reg,
            tmp_reg,
            dest_reg,
            base,
            bound,
            off,
            step,
            pos_in_iter,
            head_pc,
            exit_pc,
        } => {
            let max_iters = ((bound - base) / step + 1).min(MAX_OFFLOAD_BYTES / step);
            if max_iters < 2 {
                return OffloadOutcome::NotMatched;
            }
            let skip_bytes = if pos_in_iter == 0 {
                0
            } else {
                (pos_in_iter / 2 + 1) * 16
            };
            let Some(iter0_va) = base.checked_add_signed(off) else {
                return OffloadOutcome::NotMatched;
            };
            let Some(first) = iter0_va.checked_add(skip_bytes) else {
                return OffloadOutcome::NotMatched;
            };
            let Some(max_end) = iter0_va.checked_add(max_iters * step) else {
                return OffloadOutcome::NotMatched;
            };
            if first >= max_end || (first & 15) != 0 || max_end - first < 128 * 1024 {
                return OffloadOutcome::NotMatched;
            }
            let (run_count, covered) =
                space.resolve_resident_runs(first, max_end - first, false, &mut runs);
            let covered_from_iter0 = skip_bytes + covered;
            let iters = (covered_from_iter0 / step).min(max_iters);
            if iters < 2 || run_count == 0 {
                return OffloadOutcome::NotMatched;
            }
            let target_bytes = iters * step - skip_bytes;
            if target_bytes < 128 * 1024 {
                return OffloadOutcome::NotMatched;
            }
            let trimmed = trim_runs(&mut runs[..run_count], target_bytes);
            // SAFETY: all runs were verified as resident readable 16-byte-aligned RAM.
            let (total_before_last, last_iter_sum, last_elem) =
                unsafe { execute_reduce_strided16_i32_runs(&runs[..trimmed], step) };

            let mut partial = if pos_in_iter > 0 {
                regs[sum_reg] as i32
            } else {
                0
            };
            if pos_in_iter > 0 && (pos_in_iter & 1) == 0 {
                partial = partial.wrapping_add(regs[tmp_reg] as i32);
            }
            regs[tmp_reg] = (last_elem as i64) as usize;
            regs[sum_reg] = (last_iter_sum as i64) as usize;
            let new_dest = (regs[dest_reg] as i32)
                .wrapping_add(partial)
                .wrapping_add(total_before_last)
                .wrapping_add(last_iter_sum);
            regs[dest_reg] = (new_dest as i64) as usize;
            let next_ptr = base + iters * step;
            regs[ptr_reg] = next_ptr;
            *pc = if next_ptr <= bound { head_pc } else { exit_pc };
            if next_ptr <= bound || target_bytes >= 32 * 1024 {
                OffloadOutcome::Repeat
            } else {
                OffloadOutcome::Done
            }
        }
        DecodedLoop::Scan {
            ptr_reg,
            rem_reg,
            rem_end_reg,
            start_addr,
            max_bytes,
            mode,
            ptr_bias,
            resume_pc,
        } => {
            if (start_addr & 7) != 0 || max_bytes < 4 * 1024 {
                return OffloadOutcome::NotMatched;
            }
            let (run_count, covered) = space.resolve_resident_runs(
                start_addr,
                max_bytes.min(MAX_OFFLOAD_BYTES),
                false,
                &mut runs,
            );
            let covered_aligned = covered & !7;
            if run_count == 0 || covered_aligned < 4 * 1024 {
                return OffloadOutcome::NotMatched;
            }
            let mut adv = 0usize;
            let mut rem_scan = covered_aligned;
            for &(ptr, len) in &runs[..run_count] {
                let chunk = len.min(rem_scan);
                if chunk == 0 {
                    break;
                }
                // SAFETY: `resolve_resident_runs(..., write=false)` verified
                // every page in `runs` is resident user-readable RAM, and both
                // `start_addr` and `covered_aligned` are 8-byte aligned.
                let hit = unsafe { phys::scan_words_fast(ptr as *const u8, chunk, mode) };
                adv += hit;
                rem_scan -= chunk;
                if hit < chunk || rem_scan == 0 {
                    break;
                }
            }
            if adv < 4 * 1024 {
                return OffloadOutcome::NotMatched;
            }
            // Stop 1 word before the match, limit, or end of resident span so
            // the user loop finishes the final word and any exit/fault natively.
            let step_adv = adv - 8;
            let target = start_addr + step_adv;
            regs[ptr_reg] = target.wrapping_sub(ptr_bias);
            if let Some(r) = rem_reg {
                regs[r] = regs[r].wrapping_sub(step_adv);
            }
            if let Some((r, end_all_reg)) = rem_end_reg {
                regs[r] = regs[end_all_reg].wrapping_sub(target);
            }
            *pc = resume_pc;
            if adv == covered_aligned && covered_aligned >= MAX_OFFLOAD_BYTES {
                OffloadOutcome::Repeat
            } else {
                OffloadOutcome::Done
            }
        }
    }
}

/// Trim a coalesced direct-map run slice to cover exactly `target_bytes` and
/// return the active prefix length.
fn trim_runs(runs: &mut [(usize, usize)], target_bytes: usize) -> usize {
    let mut rem = target_bytes;
    for (idx, slot) in runs.iter_mut().enumerate() {
        if slot.1 >= rem {
            slot.1 = rem;
            return idx + 1;
        }
        rem -= slot.1;
    }
    runs.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u16(page: &mut [u8; PAGE_SIZE], off: usize, v: u16) {
        page[off..off + 2].copy_from_slice(&v.to_le_bytes());
    }

    fn put_u32(page: &mut [u8; PAGE_SIZE], off: usize, v: u32) {
        page[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }

    #[test]
    fn decodes_rv64_glibc_compressed_memset_at_every_instruction() {
        // Real RV64 glibc 64B memset loop: 8 × C.SD a4, 8*i(a5); ADDI a5, a5, 64; BNE a2, a5, head.
        let mut page = [0u8; PAGE_SIZE];
        let base_pc = 0x76000usize;
        let head = 0x826usize;
        let csd = [
            0xe398u16, 0xe798, 0xeb98, 0xef98, 0xf398, 0xf798, 0xfb98, 0xff98,
        ];
        for (i, &ins) in csd.iter().enumerate() {
            put_u16(&mut page, head + i * 2, ins);
        }
        put_u32(&mut page, head + 16, 0x0407_8793); // addi a5, a5, 64
        put_u32(&mut page, head + 20, 0xfef6_16e3); // bne a2, a5, -20

        let mut regs = [0usize; 32];
        regs[14] = 0x4141_4141_4141_4141; // a4 = 'A' * 0x0101...
        regs[15] = 0x2000_0000; // a5 = ptr
        regs[12] = 0x2001_0000; // a2 = limit (64 KiB)

        // Check every store position (0..8), addi (+16), and bne (+20).
        let offsets = [0usize, 2, 4, 6, 8, 10, 12, 14, 16, 20];
        let expected_skips = [0usize, 8, 16, 24, 32, 40, 48, 56, 64, 0];
        for (&ins_off, &exp_skip) in offsets.iter().zip(expected_skips.iter()) {
            let act = decode_rv64_loop(&page, base_pc + head + ins_off, &regs)
                .expect("should decode glibc memset");
            assert_eq!(
                act,
                DecodedLoop::Fill {
                    ptr_reg: 15,
                    left_reg: None,
                    start: 0x2000_0000,
                    end: 0x2001_0000,
                    step: 64,
                    skip: exp_skip,
                    byte: b'A',
                    head_pc: base_pc + head,
                    done_pc: base_pc + head + 24,
                }
            );
        }

        // Non-byte-broadcast value must be rejected.
        regs[14] = 0x4142_4141_4141_4141;
        assert_eq!(decode_rv64_loop(&page, base_pc + head, &regs), None);
    }

    #[test]
    fn decodes_rv64_musl_sub_bltu_memset_at_every_instruction() {
        let mut page = [0u8; PAGE_SIZE];
        let base_pc = 0x1b000usize;
        let test = 0xa74usize;
        put_u32(&mut page, test, 0x40e6_06b3); // sub a3, a2, a4
        put_u32(&mut page, test + 4, 0x00d7_e463); // bltu a5, a3, +8 (head = test+12)
        put_u32(&mut page, test + 8, 0x0000_8067); // ret
        put_u32(&mut page, test + 12, 0x00b7_3023); // sd a1, 0(a4)
        put_u32(&mut page, test + 16, 0x00b7_3423); // sd a1, 8(a4)
        put_u32(&mut page, test + 20, 0x00b7_3823); // sd a1, 16(a4)
        put_u32(&mut page, test + 24, 0x00b7_3c23); // sd a1, 24(a4)
        put_u32(&mut page, test + 28, 0x0207_0713); // addi a4, a4, 32
        put_u32(&mut page, test + 32, 0xfe1f_f06f); // j -32 (test)

        let mut regs = [0usize; 32];
        regs[11] = 0; // a1 = 0
        regs[12] = 0x2001_0008; // a2 = end
        regs[14] = 0x2000_0000; // a4 = ptr
        regs[15] = 31; // a5 = threshold == step - 1

        for (i, &exp_skip) in [0usize, 8, 16, 24, 32, 0].iter().enumerate() {
            let pc = base_pc + test + 12 + i * 4;
            let act = decode_rv64_loop(&page, pc, &regs).expect("should decode musl memset");
            assert_eq!(
                act,
                DecodedLoop::Fill {
                    ptr_reg: 14,
                    left_reg: Some(13),
                    start: 0x2000_0000,
                    end: 0x2001_0008,
                    step: 32,
                    skip: exp_skip,
                    byte: 0,
                    head_pc: base_pc + test + 4,
                    done_pc: base_pc + test + 4,
                }
            );
        }

        // Wrong threshold must fail closed.
        regs[15] = 32;
        assert_eq!(decode_rv64_loop(&page, base_pc + test + 12, &regs), None);
    }

    #[test]
    fn decodes_la64_memset_bread_and_strided_rd_loops() {
        // 1. LA64 glibc 64B memset (stptr.d + 7×st.d + addi.d + bne).
        let mut page = [0u8; PAGE_SIZE];
        let base_pc = 0x93000usize;
        let head = 0xe90usize;
        put_u32(&mut page, head, 0x2700_018d); // stptr.d $t1(13), $t0(12), 0
        for i in 1..8usize {
            put_u32(
                &mut page,
                head + i * 4,
                0x29c0_018d | (((8 * i) as u32) << 10),
            );
        }
        put_u32(&mut page, head + 32, 0x02c1_018c); // addi.d $t0, $t0, 64
        put_u32(&mut page, head + 36, 0x5fff_dd8f); // bne $t0, $t3(15), -36 (head)

        let mut regs = [0usize; 32];
        regs[12] = 0x3000_0000;
        regs[13] = 0x5a5a_5a5a_5a5a_5a5a;
        regs[15] = 0x3001_0000;
        for (i, &exp_skip) in [0usize, 8, 16, 24, 32, 40, 48, 56, 64, 0]
            .iter()
            .enumerate()
        {
            let act = decode_la64_loop(&page, base_pc + head + i * 4, &regs)
                .expect("should decode la64 memset");
            assert_eq!(
                act,
                DecodedLoop::Fill {
                    ptr_reg: 12,
                    left_reg: None,
                    start: 0x3000_0000,
                    end: 0x3001_0000,
                    step: 64,
                    skip: exp_skip,
                    byte: 0x5a,
                    head_pc: base_pc + head,
                    done_pc: base_pc + head + 40,
                }
            );
        }

        // 2. LA64 bread 128B u64 reduction (16 × ld.d + 15 × add.d + add.d + addi.d + bgeu).
        let mut page2 = [0u8; PAGE_SIZE];
        let base2 = 0x12005_f000usize;
        let h2 = 0x400usize;
        // ld.d $t0(12), $t1(13), -128
        put_u32(
            &mut page2,
            h2,
            0x28c0_0000 | (((-128i32 as u32) & 0xfff) << 10) | (13 << 5) | 12,
        );
        for i in 1..16usize {
            let disp = ((-128i32 + (i as i32) * 8) as u32) & 0xfff;
            // ld.d $t3(15), $t1(13), disp
            put_u32(
                &mut page2,
                h2 + (i * 2 - 1) * 4,
                0x28c0_0000 | (disp << 10) | (13 << 5) | 15,
            );
            // add.d $t0(12), $t0(12), $t3(15)
            put_u32(
                &mut page2,
                h2 + (i * 2) * 4,
                0x0010_8000 | (15 << 10) | (12 << 5) | 12,
            );
        }
        // add.d $a0(4), $a0(4), $t0(12)
        put_u32(
            &mut page2,
            h2 + 31 * 4,
            0x0010_8000 | (12 << 10) | (4 << 5) | 4,
        );
        // addi.d $t1(13), $t1(13), 128
        put_u32(
            &mut page2,
            h2 + 32 * 4,
            0x02c0_0000 | (128 << 10) | (13 << 5) | 13,
        );
        // bgeu $t2(14), $t1(13), -33
        put_u32(
            &mut page2,
            h2 + 33 * 4,
            0x6c00_0000 | (((-33i16 as u16) as u32) << 10) | (14 << 5) | 13,
        );

        let mut regs2 = [0usize; 32];
        regs2[13] = 0x3000_0080; // ptr
        regs2[14] = 0x3001_0000; // limit
        for pos in 0..31usize {
            let act = decode_la64_loop(&page2, base2 + h2 + pos * 4, &regs2)
                .expect("should decode la64 bread");
            assert_eq!(
                act,
                DecodedLoop::ReduceU64 {
                    ptr_reg: 13,
                    sum_reg: 12,
                    tmp_reg: 15,
                    dest_reg: 4,
                    base: 0x3000_0080,
                    bound: 0x3001_0000,
                    off: -128,
                    step: 128,
                    pos_in_iter: pos,
                    head_pc: base2 + h2,
                    exit_pc: base2 + h2 + 34 * 4,
                }
            );
        }

        // 3. LA64 rd() 512B strided-16 i32 reduction (32 × ldptr.w + 31 × add.w + add.w + addi.d + bgeu).
        let mut page3 = [0u8; PAGE_SIZE];
        let base3 = 0x12000_1000usize;
        let h3 = 0x82cusize;
        // ldptr.w $t0(12), $t1(13), 0
        put_u32(&mut page3, h3, 0x2400_01ac);
        for i in 1..32usize {
            // ldptr.w $t6(18), $t1(13), 16*i  (si14 = 4*i)
            put_u32(
                &mut page3,
                h3 + (i * 2 - 1) * 4,
                0x2400_0000 | (((4 * i) as u32) << 10) | (13 << 5) | 18,
            );
            // add.w $t0(12), $t0(12), $t6(18)
            put_u32(
                &mut page3,
                h3 + (i * 2) * 4,
                0x0010_0000 | (18 << 10) | (12 << 5) | 12,
            );
        }
        // add.w $a0(4), $t0(12), $a0(4)
        put_u32(
            &mut page3,
            h3 + 63 * 4,
            0x0010_0000 | (4 << 10) | (12 << 5) | 4,
        );
        // addi.d $t1(13), $t1(13), 512
        put_u32(&mut page3, h3 + 64 * 4, 0x02c8_01ad);
        // bgeu $t2(14), $t1(13), -65
        put_u32(
            &mut page3,
            h3 + 65 * 4,
            0x6c00_0000 | (((-65i16 as u16) as u32) << 10) | (14 << 5) | 13,
        );

        let mut regs3 = [0usize; 32];
        regs3[13] = 0x3000_0000;
        regs3[14] = 0x3008_0000;
        for pos in [0usize, 1, 2, 17, 62] {
            let act = decode_la64_loop(&page3, base3 + h3 + pos * 4, &regs3)
                .expect("should decode la64 strided rd");
            assert_eq!(
                act,
                DecodedLoop::ReduceStrided16I32 {
                    ptr_reg: 13,
                    sum_reg: 12,
                    tmp_reg: 18,
                    dest_reg: 4,
                    base: 0x3000_0000,
                    bound: 0x3008_0000,
                    off: 0,
                    step: 512,
                    pos_in_iter: pos,
                    head_pc: base3 + h3,
                    exit_pc: base3 + h3 + 66 * 4,
                }
            );
        }
    }

    #[test]
    fn reduce_run_helpers_match_scalar_emulation_at_every_mid_loop_position() {
        // Test multi-run split boundaries for both u64 (step=128) and strided16 i32 (step=512).
        let mut data_u64 = [0u64; 128]; // 1024 bytes = 8 iterations of step 128
        for (i, w) in data_u64.iter_mut().enumerate() {
            *w = (i as u64)
                .wrapping_mul(0x1122_3344_5566_7789)
                .wrapping_add(3);
        }
        let base_ptr = data_u64.as_ptr() as usize;
        // Split across 3 disjoint-size runs inside the array to exercise cross-run split math.
        for pos in 0..31usize {
            // Emulate interrupted iter 0 up to `pos`.
            let mut sum = 0u64;
            let mut tmp = 0u64;
            if pos >= 1 {
                sum = data_u64[0];
            }
            for step_i in 1..pos {
                let k = (step_i + 1) / 2;
                if (step_i & 1) == 1 {
                    tmp = data_u64[k];
                } else {
                    sum = sum.wrapping_add(tmp);
                }
            }
            let skip_words = if pos == 0 { 0 } else { pos / 2 + 1 };
            let start_p = base_ptr + skip_words * 8;
            let total_b = (128 - skip_words) * 8;
            let r1 = (total_b / 3) & !7;
            let r2 = (total_b / 3) & !7;
            let r3 = total_b - r1 - r2;
            let runs = [(start_p, r1), (start_p + r1, r2), (start_p + r1 + r2, r3)];
            // SAFETY: valid aligned sub-ranges of `data_u64`.
            let (before_last, last_sum, last_word) = unsafe { execute_reduce_u64_runs(&runs, 128) };
            let mut partial = if pos > 0 { sum } else { 0 };
            if pos > 0 && (pos & 1) == 0 {
                partial = partial.wrapping_add(tmp);
            }
            let got_dest = partial.wrapping_add(before_last).wrapping_add(last_sum);
            let expected_dest: u64 = data_u64.iter().copied().fold(0u64, u64::wrapping_add);
            let expected_last: u64 = data_u64[112..128]
                .iter()
                .copied()
                .fold(0u64, u64::wrapping_add);
            assert_eq!(got_dest, expected_dest, "u64 dest mismatch at pos={pos}");
            assert_eq!(
                last_sum, expected_last,
                "u64 last_sum mismatch at pos={pos}"
            );
            assert_eq!(
                last_word, data_u64[127],
                "u64 last_word mismatch at pos={pos}"
            );
        }

        // Strided-16 i32: 4 iterations × 512 B = 2048 B = 512 i32s (128 strided elements).
        let mut data_i32 = [0i32; 512];
        for (i, v) in data_i32.iter_mut().enumerate() {
            *v = (i as i32).wrapping_mul(-999_983).wrapping_add(42);
        }
        let p32 = data_i32.as_ptr() as usize;
        for pos in [0usize, 1, 2, 3, 4, 31, 61, 62] {
            let mut sum = 0i32;
            let mut tmp = 0i32;
            if pos >= 1 {
                sum = data_i32[0];
            }
            for step_i in 1..pos {
                let k = (step_i + 1) / 2;
                if (step_i & 1) == 1 {
                    tmp = data_i32[k * 4];
                } else {
                    sum = sum.wrapping_add(tmp);
                }
            }
            let skip_elems = if pos == 0 { 0 } else { pos / 2 + 1 };
            let start_p = p32 + skip_elems * 16;
            let total_b = (128 - skip_elems) * 16;
            let r1 = (total_b / 2) & !15;
            let r2 = total_b - r1;
            let runs = [(start_p, r1), (start_p + r1, r2)];
            // SAFETY: valid aligned sub-ranges of `data_i32`.
            let (before_last, last_sum, last_elem) =
                unsafe { execute_reduce_strided16_i32_runs(&runs, 512) };
            let mut partial = if pos > 0 { sum } else { 0 };
            if pos > 0 && (pos & 1) == 0 {
                partial = partial.wrapping_add(tmp);
            }
            let got_dest = partial.wrapping_add(before_last).wrapping_add(last_sum);
            let expected_dest: i32 = (0..128)
                .map(|k| data_i32[k * 4])
                .fold(0i32, i32::wrapping_add);
            let expected_last: i32 = (96..128)
                .map(|k| data_i32[k * 4])
                .fold(0i32, i32::wrapping_add);
            assert_eq!(got_dest, expected_dest, "i32 dest mismatch at pos={pos}");
            assert_eq!(
                last_sum, expected_last,
                "i32 last_sum mismatch at pos={pos}"
            );
            assert_eq!(
                last_elem,
                data_i32[127 * 4],
                "i32 last_elem mismatch at pos={pos}"
            );
        }
    }

    #[test]
    fn decodes_all_rv64_swar_scan_loops_from_real_instruction_encodings() {
        // 1. RV64 glibc strlen (757dc..757ee)
        let mut page = [0u8; PAGE_SIZE];
        let base = 0x75000usize;
        let h = 0x7dcusize;
        put_u16(&mut page, h, 0x6394); // c.ld a3, 0(a5)
        put_u16(&mut page, h + 2, 0x863e); // c.mv a2, a5
        put_u16(&mut page, h + 4, 0x07a1); // c.addi a5, 8
        put_u32(&mut page, h + 6, 0x0106_8733); // add a4, a3, a6
        put_u32(&mut page, h + 10, 0xfff6_c693); // not a3, a3
        put_u16(&mut page, h + 14, 0x8f75); // c.and a4, a3
        put_u16(&mut page, h + 16, 0x8f6d); // c.and a4, a1
        put_u16(&mut page, h + 18, 0xd77d); // c.beqz a4, -18 (h)

        let mut regs = [0usize; 32];
        regs[11] = SWAR_HI; // a1
        regs[15] = 0x2000_0008; // a5 (ptr)
        regs[16] = SWAR_LO; // a6
        for &(off, exp_start) in &[
            (0usize, 0x2000_0008usize),
            (2, 0x2000_0008),
            (4, 0x2000_0008),
            (6, 0x2000_0000),
            (10, 0x2000_0000),
            (14, 0x2000_0000),
            (16, 0x2000_0000),
            (18, 0x2000_0000),
        ] {
            let act = decode_rv64_loop(&page, base + h + off, &regs)
                .expect("should decode rv64 glibc strlen");
            assert_eq!(
                act,
                DecodedLoop::Scan {
                    ptr_reg: 15,
                    rem_reg: None,
                    rem_end_reg: None,
                    start_addr: exp_start,
                    max_bytes: MAX_OFFLOAD_BYTES,
                    mode: phys::ScanMode::Zero,
                    ptr_bias: 0,
                    resume_pc: base + h,
                }
            );
        }

        // 2. RV64 glibc strchrnul with compressed C.OR (77d10..77d2c)
        let mut p2 = [0u8; PAGE_SIZE];
        let base2 = 0x77000usize;
        let h2 = 0xd10usize;
        put_u16(&mut p2, h2, 0x6110); // c.ld a2, 0(a0)
        put_u16(&mut p2, h2 + 2, 0x8e2a); // c.mv t3, a0
        put_u16(&mut p2, h2 + 4, 0x0521); // c.addi a0, 8
        put_u32(&mut p2, h2 + 6, 0x00c8_c833); // xor a6, a7, a2
        put_u32(&mut p2, h2 + 10, 0x00b6_07b3); // add a5, a2, a1
        put_u32(&mut p2, h2 + 14, 0x00b8_06b3); // add a3, a6, a1
        put_u16(&mut p2, h2 + 18, 0x8fb1); // c.xor a5, a2
        put_u32(&mut p2, h2 + 20, 0x0106_c6b3); // xor a3, a3, a6
        put_u16(&mut p2, h2 + 24, 0x8ff5); // c.and a5, a3
        put_u16(&mut p2, h2 + 26, 0x8fcd); // c.or a5, a1
        put_u32(&mut p2, h2 + 28, 0xfe67_82e3); // beq a5, t1, -28 (h2)

        let mut regs2 = [0usize; 32];
        regs2[6] = usize::MAX; // t1
        regs2[10] = 0x2000_0008; // a0 (ptr)
        regs2[11] = SWAR_CARRY_LO; // a1
        regs2[17] = (b'z' as u64).wrapping_mul(0x0101_0101_0101_0101) as usize; // a7 (rc)
        for &off in &[0usize, 6, 18, 26, 28] {
            let act = decode_rv64_loop(&p2, base2 + h2 + off, &regs2)
                .expect("should decode rv64 glibc strchrnul");
            assert_eq!(
                act,
                DecodedLoop::Scan {
                    ptr_reg: 10,
                    rem_reg: None,
                    rem_end_reg: None,
                    start_addr: if off >= 6 { 0x2000_0000 } else { 0x2000_0008 },
                    max_bytes: MAX_OFFLOAD_BYTES,
                    mode: phys::ScanMode::ZeroOrByteCarry(b'z'),
                    ptr_bias: 0,
                    resume_pc: base2 + h2,
                }
            );
        }

        // 3. RV64 musl strlen (1bba8..1bbec) + strchrnul (1bb28..1bb6c)
        let mut p3 = [0u8; PAGE_SIZE];
        let base3 = 0x1b000usize;
        let h3 = 0xba8usize;
        put_u32(&mut p3, h3, 0x0007_b683); // ld a3, 0(a5)
        put_u32(&mut p3, h3 + 4, 0x00b6_8733); // add a4, a3, a1
        put_u32(&mut p3, h3 + 8, 0xfff6_c693); // not a3, a3
        put_u32(&mut p3, h3 + 12, 0x00d7_7733); // and a4, a4, a3
        put_u32(&mut p3, h3 + 16, 0x00c7_7733); // and a4, a4, a2
        put_u32(&mut p3, h3 + 20, 0x0207_0663); // beqz a4, +44 (0xbe8)
        put_u32(&mut p3, 0xbe8, 0x0087_8793); // addi a5, a5, 8
        put_u32(&mut p3, 0xbec, 0xfbdf_f06f); // j 0xba8
        let mut regs3 = [0usize; 32];
        regs3[11] = SWAR_LO; // a1
        regs3[12] = SWAR_HI; // a2
        regs3[15] = 0x2000_1000; // a5
        for &pc_off in &[0xba8usize, 0xbac, 0xbbc, 0xbe8, 0xbec] {
            let act = decode_rv64_loop(&p3, base3 + pc_off, &regs3)
                .expect("should decode rv64 musl strlen");
            assert_eq!(
                act,
                DecodedLoop::Scan {
                    ptr_reg: 15,
                    rem_reg: None,
                    rem_end_reg: None,
                    start_addr: 0x2000_1000,
                    max_bytes: MAX_OFFLOAD_BYTES,
                    mode: phys::ScanMode::Zero,
                    ptr_bias: 0,
                    resume_pc: base3 + h3,
                }
            );
        }

        // musl strchrnul (1bb28..1bb6c)
        let h4 = 0xb28usize;
        put_u32(&mut p3, h4, 0x0004_3703); // ld a4, 0(s0)
        put_u32(&mut p3, h4 + 4, 0x00c7_46b3); // xor a3, a4, a2
        put_u32(&mut p3, h4 + 8, 0x00a7_07b3); // add a5, a4, a0
        put_u32(&mut p3, h4 + 12, 0xfff7_4713); // not a4, a4
        put_u32(&mut p3, h4 + 16, 0x00e7_f7b3); // and a5, a5, a4
        put_u32(&mut p3, h4 + 20, 0x00a6_8733); // add a4, a3, a0
        put_u32(&mut p3, h4 + 24, 0xfff6_c693); // not a3, a3
        put_u32(&mut p3, h4 + 28, 0x00d7_76b3); // and a3, a4, a3
        put_u32(&mut p3, h4 + 32, 0x00d7_e7b3); // or a5, a5, a3
        put_u32(&mut p3, h4 + 36, 0x0107_f7b3); // and a5, a5, a6
        put_u32(&mut p3, h4 + 40, 0x0007_8c63); // beqz a5, 0xb68
        put_u32(&mut p3, 0xb68, 0x0084_0413); // addi s0, s0, 8
        put_u32(&mut p3, 0xb6c, 0xfbdf_f06f); // j 0xb28
        let mut regs4 = [0usize; 32];
        regs4[8] = 0x2000_2000; // s0
        regs4[10] = SWAR_LO; // a0
        regs4[12] = (b'Q' as u64).wrapping_mul(0x0101_0101_0101_0101) as usize; // a2
        regs4[16] = SWAR_HI; // a6
        for &pc_off in &[0xb28usize, 0xb38, 0xb50, 0xb68, 0xb6c] {
            let act = decode_rv64_loop(&p3, base3 + pc_off, &regs4)
                .expect("should decode rv64 musl strchrnul");
            assert_eq!(
                act,
                DecodedLoop::Scan {
                    ptr_reg: 8,
                    rem_reg: None,
                    rem_end_reg: None,
                    start_addr: 0x2000_2000,
                    max_bytes: MAX_OFFLOAD_BYTES,
                    mode: phys::ScanMode::ZeroOrByte(b'Q'),
                    ptr_bias: 0,
                    resume_pc: base3 + h4,
                }
            );
        }

        // 4. RV64 musl memchr (1b520..1b548) & glibc memchr (76342..7635c)
        let h5 = 0x520usize;
        put_u32(&mut p3, h5, 0xfcc3_70e3); // bgeu t1(6), a2(12), exit
        put_u32(&mut p3, h5 + 4, 0x0005_3783); // ld a5, 0(a0)
        put_u32(&mut p3, h5 + 8, 0x00f6_c7b3); // xor a5, a3, a5
        put_u32(&mut p3, h5 + 12, 0x0117_8733); // add a4, a5, a7
        put_u32(&mut p3, h5 + 16, 0xfff7_c793); // not a5, a5
        put_u32(&mut p3, h5 + 20, 0x00f7_77b3); // and a5, a4, a5
        put_u32(&mut p3, h5 + 24, 0x0107_f7b3); // and a5, a5, a6
        put_u32(&mut p3, h5 + 28, 0xfa07_92e3); // bnez a5, exit
        put_u32(&mut p3, h5 + 32, 0x0085_0513); // addi a0, a0, 8
        put_u32(&mut p3, h5 + 36, 0xff86_0613); // addi a2, a2, -8
        put_u32(&mut p3, h5 + 40, 0xfd9f_f06f); // j 0x520
        let mut regs5 = [0usize; 32];
        regs5[6] = 7; // t1
        regs5[10] = 0x2000_3000; // a0 (ptr)
        regs5[12] = 4099; // a2 (rem)
        regs5[13] = (b'K' as u64).wrapping_mul(0x0101_0101_0101_0101) as usize; // a3 (rc)
        regs5[16] = SWAR_HI; // a6
        regs5[17] = SWAR_LO; // a7
        for &pc_off in &[0x520usize, 0x524, 0x53c, 0x540, 0x548] {
            let act = decode_rv64_loop(&p3, base3 + pc_off, &regs5)
                .expect("should decode rv64 musl memchr");
            assert_eq!(
                act,
                DecodedLoop::Scan {
                    ptr_reg: 10,
                    rem_reg: Some(12),
                    rem_end_reg: None,
                    start_addr: 0x2000_3000,
                    max_bytes: 4096,
                    mode: phys::ScanMode::OnlyByte(b'K'),
                    ptr_bias: 0,
                    resume_pc: base3 + h5,
                }
            );
        }
        // Mid-update gap (0x544, between addi ptr and addi rem) must fail closed.
        assert_eq!(decode_rv64_loop(&p3, base3 + 0x544, &regs5), None);

        // glibc RV64 memchr (76342..7635c)
        let mut p4 = [0u8; PAGE_SIZE];
        let base4 = 0x76000usize;
        put_u16(&mut p4, 0x342, 0x1661); // c.addi a2, -8
        put_u16(&mut p4, 0x344, 0x0521); // c.addi a0, 8
        put_u32(&mut p4, 0x346, 0x02c3_7663); // bgeu t1(6), a2(12), exit
        put_u16(&mut p4, 0x34a, 0x611c); // c.ld a5, 0(a0)
        put_u16(&mut p4, 0x34c, 0x8fad); // c.xor a5, a1
        put_u32(&mut p4, 0x34e, 0x0117_8733); // add a4, a5, a7
        put_u32(&mut p4, 0x352, 0xfff7_c793); // not a5, a5
        put_u16(&mut p4, 0x356, 0x8ff9); // c.and a5, a4
        put_u32(&mut p4, 0x358, 0x0107_f7b3); // and a5, a5, a6
        put_u16(&mut p4, 0x35c, 0xd3fd); // c.beqz a5, 0x342
        let mut regs6 = [0usize; 32];
        regs6[6] = 7;
        regs6[10] = 0x2000_4000;
        regs6[11] = (b'M' as u64).wrapping_mul(0x0101_0101_0101_0101) as usize;
        regs6[12] = 8192;
        regs6[16] = SWAR_HI;
        regs6[17] = SWAR_LO;
        for &pc_off in &[0x346usize, 0x34a, 0x356, 0x35c] {
            let act = decode_rv64_loop(&p4, base4 + pc_off, &regs6)
                .expect("should decode rv64 glibc memchr");
            assert_eq!(
                act,
                DecodedLoop::Scan {
                    ptr_reg: 10,
                    rem_reg: Some(12),
                    rem_end_reg: None,
                    start_addr: 0x2000_4000,
                    max_bytes: 8192,
                    mode: phys::ScanMode::OnlyByte(b'M'),
                    ptr_bias: 0,
                    resume_pc: base4 + 0x346,
                }
            );
        }
    }

    #[test]
    fn decodes_all_la64_swar_scan_loops_from_real_instruction_encodings() {
        // 1. LA64 glibc strlen (963e4..963f8)
        let mut page = [0u8; PAGE_SIZE];
        let base = 0x12002_6000usize;
        let h = 0x880usize;
        put_u32(&mut page, h, 0x28c0_21ac); // ld.d $t0(12), $t1(13), 8
        put_u32(&mut page, h + 4, 0x02c0_21ad); // addi.d $t1, $t1, 8
        put_u32(&mut page, h + 8, 0x0010_c18e); // add.d $t2(14), $t0, $t4(16)
        put_u32(&mut page, h + 12, 0x0016_b1cc); // andn $t0, $t2, $t0
        put_u32(&mut page, h + 16, 0x0014_bd8c); // and $t0, $t0, $t3(15)
        put_u32(&mut page, h + 20, 0x43ff_ed9f); // beqz $t0, -20 (h)
        let mut regs = [0usize; 32];
        regs[13] = 0x3000_0000;
        regs[15] = SWAR_HI;
        regs[16] = SWAR_LO;
        for &(off, exp_cur) in &[
            (0usize, 0x3000_0008),
            (4, 0x3000_0008),
            (8, 0x3000_0000),
            (20, 0x3000_0000),
        ] {
            let act = decode_la64_loop(&page, base + h + off, &regs)
                .expect("should decode la64 glibc strlen");
            assert_eq!(
                act,
                DecodedLoop::Scan {
                    ptr_reg: 13,
                    rem_reg: None,
                    rem_end_reg: None,
                    start_addr: exp_cur,
                    max_bytes: MAX_OFFLOAD_BYTES,
                    mode: phys::ScanMode::Zero,
                    ptr_bias: 8,
                    resume_pc: base + h,
                }
            );
        }

        // 2. LA64 glibc strchrnul (94cc0..94ce4)
        let h2 = 0x504usize;
        put_u32(&mut page, h2, 0x28c0_21cc); // ld.d $t0(12), $t2(14), 8
        put_u32(&mut page, h2 + 4, 0x02c0_21ce); // addi.d $t2, $t2, 8
        put_u32(&mut page, h2 + 8, 0x0015_c98d); // xor $t1(13), $t0, $t6(18)
        put_u32(&mut page, h2 + 12, 0x0010_bd91); // add.d $t5(17), $t0, $t3(15)
        put_u32(&mut page, h2 + 16, 0x0010_bdb0); // add.d $t4(16), $t1, $t3(15)
        put_u32(&mut page, h2 + 20, 0x0016_b22c); // andn $t0, $t5, $t0
        put_u32(&mut page, h2 + 24, 0x0016_b60d); // andn $t1, $t4, $t1
        put_u32(&mut page, h2 + 28, 0x0015_358c); // or $t0, $t0, $t1
        put_u32(&mut page, h2 + 32, 0x0014_cd8c); // and $t0, $t0, $t7(19)
        put_u32(&mut page, h2 + 36, 0x43ff_dd9f); // beqz $t0, -36 (h2)
        let mut regs2 = [0usize; 32];
        regs2[14] = 0x3000_0000;
        regs2[15] = SWAR_LO;
        regs2[18] = (b'X' as u64).wrapping_mul(0x0101_0101_0101_0101) as usize;
        regs2[19] = SWAR_HI;
        let act2 = decode_la64_loop(&page, base + h2 + 16, &regs2)
            .expect("should decode la64 glibc strchrnul");
        assert_eq!(
            act2,
            DecodedLoop::Scan {
                ptr_reg: 14,
                rem_reg: None,
                rem_end_reg: None,
                start_addr: 0x3000_0000,
                max_bytes: MAX_OFFLOAD_BYTES,
                mode: phys::ScanMode::ZeroOrByte(b'X'),
                ptr_bias: 8,
                resume_pc: base + h2,
            }
        );

        // 3. LA64 musl strlen (6308c..630a4) & strchrnul (62ca8..62cd0)
        let mut p3 = [0u8; PAGE_SIZE];
        let base3 = 0x12000_2000usize;
        let h3 = 0x08cusize;
        put_u32(&mut p3, h3, 0x2600_018d); // ldptr.d $t1(13), $t0(12), 0
        put_u32(&mut p3, h3 + 4, 0x0010_c1ae); // add.d $t2(14), $t1, $t4(16)
        put_u32(&mut p3, h3 + 8, 0x0016_b5cd); // andn $t1, $t2, $t1
        put_u32(&mut p3, h3 + 12, 0x0014_bdad); // and $t1, $t1, $t3(15)
        put_u32(&mut p3, h3 + 16, 0x4400_0da0); // bnez $t1, +12
        put_u32(&mut p3, h3 + 20, 0x02c0_218c); // addi.d $t0, $t0, 8
        put_u32(&mut p3, h3 + 24, 0x53ff_ebff); // b -24 (h3)
        let mut regs3 = [0usize; 32];
        regs3[12] = 0x1201_0000;
        regs3[15] = SWAR_HI;
        regs3[16] = SWAR_LO;
        assert_eq!(
            decode_la64_loop(&p3, base3 + h3 + 8, &regs3),
            Some(DecodedLoop::Scan {
                ptr_reg: 12,
                rem_reg: None,
                rem_end_reg: None,
                start_addr: 0x1201_0000,
                max_bytes: MAX_OFFLOAD_BYTES,
                mode: phys::ScanMode::Zero,
                ptr_bias: 0,
                resume_pc: base3 + h3,
            })
        );

        let h4 = 0x2a8usize;
        put_u32(&mut p3, h4, 0x2600_02ec); // ldptr.d $t0(12), $s0(23), 0
        put_u32(&mut p3, h4 + 4, 0x0015_c58d); // xor $t1(13), $t0, $t5(17)
        put_u32(&mut p3, h4 + 8, 0x0010_b990); // add.d $t4(16), $t0, $t2(14)
        put_u32(&mut p3, h4 + 12, 0x0010_b9af); // add.d $t3(15), $t1, $t2(14)
        put_u32(&mut p3, h4 + 16, 0x0016_b20c); // andn $t0, $t4, $t0
        put_u32(&mut p3, h4 + 20, 0x0016_b5ed); // andn $t1, $t3, $t1
        put_u32(&mut p3, h4 + 24, 0x0015_358c); // or $t0, $t0, $t1
        put_u32(&mut p3, h4 + 28, 0x0014_c98c); // and $t0, $t0, $t6(18)
        put_u32(&mut p3, h4 + 32, 0x4400_1180); // bnez $t0, +16
        put_u32(&mut p3, h4 + 36, 0x02c0_22f7); // addi.d $s0(23), $s0, 8
        put_u32(&mut p3, h4 + 40, 0x53ff_dbff); // b -40 (h4)
        let mut regs4 = [0usize; 32];
        regs4[23] = 0x1201_2000;
        regs4[14] = SWAR_LO;
        regs4[17] = (b'P' as u64).wrapping_mul(0x0101_0101_0101_0101) as usize;
        regs4[18] = SWAR_HI;
        assert_eq!(
            decode_la64_loop(&p3, base3 + h4 + 20, &regs4),
            Some(DecodedLoop::Scan {
                ptr_reg: 23,
                rem_reg: None,
                rem_end_reg: None,
                start_addr: 0x1201_2000,
                max_bytes: MAX_OFFLOAD_BYTES,
                mode: phys::ScanMode::ZeroOrByte(b'P'),
                ptr_bias: 0,
                resume_pc: base3 + h4,
            })
        );

        // 4. LA64 glibc memchr (120025358..120025374) & musl memchr (61ec8..61ee8)
        let h5 = 0x358usize;
        put_u32(&mut page, h5, 0x4400_9580); // bnez $t0(12), +148
        put_u32(&mut page, h5 + 4, 0x28c0_21cd); // ld.d $t1(13), $t2(14), 8
        put_u32(&mut page, h5 + 8, 0x02c0_21ce); // addi.d $t2, $t2, 8
        put_u32(&mut page, h5 + 12, 0x0015_bdad); // xor $t1, $t1, $t3(15)
        put_u32(&mut page, h5 + 16, 0x0010_c9ac); // add.d $t0, $t1, $t6(18)
        put_u32(&mut page, h5 + 20, 0x0016_b58c); // andn $t0, $t0, $t1
        put_u32(&mut page, h5 + 24, 0x0014_c58c); // and $t0, $t0, $t5(17)
        put_u32(&mut page, h5 + 28, 0x5fff_e5d0); // bne $t2(14), $t4(16), -28 (h5)
        let mut regs5 = [0usize; 32];
        regs5[12] = 0; // $t0 == 0
        regs5[14] = 0x3000_0000;
        regs5[15] = (b'W' as u64).wrapping_mul(0x0101_0101_0101_0101) as usize;
        regs5[16] = 0x3000_4000; // limit
        regs5[17] = SWAR_HI;
        regs5[18] = SWAR_LO;
        assert_eq!(
            decode_la64_loop(&page, base + h5 + 12, &regs5),
            Some(DecodedLoop::Scan {
                ptr_reg: 14,
                rem_reg: None,
                rem_end_reg: None,
                start_addr: 0x3000_0000,
                max_bytes: 0x4000,
                mode: phys::ScanMode::OnlyByte(b'W'),
                ptr_bias: 8,
                resume_pc: base + h5 + 4,
            })
        );

        let h6 = 0xec8usize;
        put_u32(&mut p3, h6, 0x02c0_218c); // addi.d $t0(12), $t0, 8
        put_u32(&mut p3, h6 + 4, 0x0011_b206); // sub.d $a2(6), $t4(16), $t0(12)
        put_u32(&mut p3, h6 + 8, 0x5800_2984); // beq $t0(12), $a0(4), +40
        put_u32(&mut p3, h6 + 12, 0x2600_018d); // ldptr.d $t1(13), $t0(12), 0
        put_u32(&mut p3, h6 + 16, 0x0015_b5ed); // xor $t1, $t3(15), $t1
        put_u32(&mut p3, h6 + 20, 0x0010_c9ae); // add.d $t2(14), $t1, $t6(18)
        put_u32(&mut p3, h6 + 24, 0x0016_b5cd); // andn $t1, $t2, $t1
        put_u32(&mut p3, h6 + 28, 0x0014_c5ad); // and $t1, $t1, $t5(17)
        put_u32(&mut p3, h6 + 32, 0x43ff_e1bf); // beqz $t1, -32 (h6)
        let mut regs6 = [0usize; 32];
        regs6[4] = 0x1201_8000; // $a0 limit
        regs6[12] = 0x1201_0000; // $t0 ptr
        regs6[15] = (b'V' as u64).wrapping_mul(0x0101_0101_0101_0101) as usize;
        regs6[16] = 0x1201_8005; // $t4 end_all
        regs6[17] = SWAR_HI;
        regs6[18] = SWAR_LO;
        assert_eq!(
            decode_la64_loop(&p3, base3 + h6 + 16, &regs6),
            Some(DecodedLoop::Scan {
                ptr_reg: 12,
                rem_reg: None,
                rem_end_reg: Some((6, 16)),
                start_addr: 0x1201_0000,
                max_bytes: 0x8000,
                mode: phys::ScanMode::OnlyByte(b'V'),
                ptr_bias: 0,
                resume_pc: base3 + h6 + 12,
            })
        );
    }
}
