//! Linux LP64 signal-frame wire layouts, verified against v6.12 arch signal.c
//! and the respective UAPI ucontext/sigcontext headers. Only user GPR, PC and
//! scalar FP state are serialized. Privilege and interrupt state stay in the
//! architecture's fixed user-entry policy.

use crate::arch::user::UserContext;
use gensokyo::mm::user::{validate_user_range, UserAddressSpace};

use gensokyo::task::signal::{SignalInfo, SIGINFO_BYTES as INFO_SIZE};
const STACK_FLAGS: usize = INFO_SIZE + 24;
const SIGMASK: usize = INFO_SIZE + 40;
const MCONTEXT: usize = 304;
const SS_DISABLE: u32 = 2;
const REGISTERS: usize = 32;

#[cfg(target_arch = "riscv64")]
const FRAME_SIZE: usize = 1088;
#[cfg(target_arch = "loongarch64")]
const FRAME_SIZE: usize = 880;
#[cfg(target_arch = "riscv64")]
const ARG0: usize = 10;
#[cfg(target_arch = "loongarch64")]
const ARG0: usize = 4;
#[cfg(target_arch = "riscv64")]
const INSN_ALIGN: usize = 2;
#[cfg(target_arch = "loongarch64")]
const INSN_ALIGN: usize = 4;

// addi a7,zero,139; ecall (RV), or addi.d $a7,$zero,139; syscall 0 (LA).
// The normal user trap decodes syscall 139. No trap or kernel-stack address
// appears in the page, and user return cannot touch privilege registers.
#[cfg(target_arch = "riscv64")]
const RESTORER: [u8; 8] = 0x0000_0073_08b0_0893u64.to_le_bytes();
#[cfg(target_arch = "loongarch64")]
const RESTORER: [u8; 8] = 0x002b_0000_02c2_2c0bu64.to_le_bytes();

type Bytes = [u8; FRAME_SIZE];

fn put64(bytes: &mut Bytes, offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}
fn put32(bytes: &mut Bytes, offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}
fn get64(bytes: &Bytes, offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}
fn get32(bytes: &Bytes, offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[cfg(target_arch = "riscv64")]
fn encode_context(bytes: &mut Bytes, context: &UserContext) {
    // The PC precedes x1..x31, then the D-format scalar register image.
    put64(bytes, MCONTEXT, context.pc as u64);
    for i in 1..REGISTERS {
        put64(bytes, MCONTEXT + 8 * i, context.registers[i] as u64);
    }
    for (i, value) in context.fregisters.iter().enumerate() {
        put64(bytes, MCONTEXT + 256 + 8 * i, *value);
    }
    put32(bytes, MCONTEXT + 512, context.fcsr as u32);
    // The reserved word and END extension header are already zero.
}

#[cfg(target_arch = "riscv64")]
fn decode_context(bytes: &Bytes) -> Option<UserContext> {
    if [1076, 1080, 1084].into_iter().any(|i| get32(bytes, i) != 0) {
        return None;
    }
    let mut context = UserContext::fresh(get64(bytes, MCONTEXT) as usize, 0);
    for i in 1..REGISTERS {
        context.registers[i] = get64(bytes, MCONTEXT + 8 * i) as usize;
    }
    for (i, value) in context.fregisters.iter_mut().enumerate() {
        *value = get64(bytes, MCONTEXT + 256 + 8 * i);
    }
    context.fcsr = (get32(bytes, MCONTEXT + 512) & 0xff) as usize;
    context.fp_enabled =
        usize::from(context.fcsr != 0 || context.fregisters.iter().any(|&v| v != 0));
    Some(context)
}

#[cfg(target_arch = "loongarch64")]
const SC_FLAGS: usize = 568;
#[cfg(target_arch = "loongarch64")]
const FPU_HEADER: usize = 576;
#[cfg(target_arch = "loongarch64")]
const FPU_MAGIC: u32 = 0x4650_5501;
#[cfg(target_arch = "loongarch64")]
const FPU_SIZE: usize = 288;
#[cfg(target_arch = "loongarch64")]
const FPU: usize = FPU_HEADER + 16;

#[cfg(target_arch = "loongarch64")]
fn encode_context(bytes: &mut Bytes, context: &UserContext) {
    put64(bytes, MCONTEXT, context.pc as u64);
    for i in 1..REGISTERS {
        put64(bytes, MCONTEXT + 8 + 8 * i, context.registers[i] as u64);
    }
    put32(bytes, SC_FLAGS, 1); // SC_USED_FP: the current user ABI enables scalar FP.
    put32(bytes, FPU_HEADER, FPU_MAGIC);
    put32(bytes, FPU_HEADER + 4, FPU_SIZE as u32);
    for (i, value) in context.fregisters.iter().enumerate() {
        put64(bytes, FPU + 8 * i, *value);
    }
    put64(bytes, FPU + 256, context.fcc as u64);
    put32(bytes, FPU + 264, context.fcsr as u32);
}

#[cfg(target_arch = "loongarch64")]
fn decode_context(bytes: &Bytes) -> Option<UserContext> {
    // This kernel always writes one scalar record, then END; SIMD and LBT
    // are disabled in the restored hardware context.
    if get32(bytes, SC_FLAGS) != 1
        || get32(bytes, FPU_HEADER) != FPU_MAGIC
        || get32(bytes, FPU_HEADER + 4) != FPU_SIZE as u32
        || get64(bytes, FPU_HEADER + FPU_SIZE) != 0
    {
        return None;
    }
    let mut context = UserContext::fresh(get64(bytes, MCONTEXT) as usize, 0);
    for i in 1..REGISTERS {
        context.registers[i] = get64(bytes, MCONTEXT + 8 + 8 * i) as usize;
    }
    for (i, value) in context.fregisters.iter_mut().enumerate() {
        *value = get64(bytes, FPU + 8 * i);
    }
    context.fcc = (get64(bytes, FPU + 256) & 0xff) as usize;
    // Restore defined FCSR0 fields only. An enabled pending FP exception
    // is rejected before the trusted resume code writes hardware state.
    let fcsr = get32(bytes, FPU + 264) & 0x1f1f_031f;
    if fcsr & ((fcsr & 0x1f) << 24) != 0 {
        return None;
    }
    context.fcsr = fcsr as usize;
    context.fp_enabled = usize::from(
        context.fcsr != 0 || context.fcc != 0 || context.fregisters.iter().any(|&v| v != 0),
    );
    Some(context)
}

fn executable(space: &UserAddressSpace<'_, '_>, pc: usize) -> bool {
    pc % INSN_ALIGN == 0
        && validate_user_range(pc, INSN_ALIGN).is_ok()
        && space
            .mapping_at(pc)
            .is_some_and(|m| m.permissions.user && m.permissions.execute)
}

/// Build the handler context without publishing it until the complete frame
/// has been written. The user root is inactive on the sole hart.
pub fn enter(
    space: &mut UserAddressSpace<'_, '_>,
    mut context: UserContext,
    handler: usize,
    info: &SignalInfo,
    saved_mask: u64,
) -> Option<(usize, UserContext)> {
    if !executable(space, handler) {
        return None;
    }
    let base = context.stack_pointer().checked_sub(FRAME_SIZE)? & !15;
    space.check_writable(base, FRAME_SIZE).ok()?;
    let mut bytes = [0; FRAME_SIZE];
    bytes[..INFO_SIZE].copy_from_slice(&info.to_bytes());
    put32(&mut bytes, STACK_FLAGS, SS_DISABLE);
    put64(&mut bytes, SIGMASK, saved_mask);
    encode_context(&mut bytes, &context);
    // SAFETY: sole hart with interrupts disabled. If a new private RX page
    // is mapped while the user root is cached active, flush translations and
    // synchronize instruction fetch before reentering user mode.
    let (restorer, newly_installed) = unsafe { space.install_signal_restorer(&RESTORER) }.ok()?;
    if newly_installed {
        crate::arch::paging::flush();
        crate::arch::paging::flush_instructions();
    }
    space.copy_to_user(base, &bytes).ok()?;
    context.pc = handler;
    context.set_stack_pointer(base);
    context.registers[1] = restorer;
    context.registers[ARG0] = usize::from(info.number);
    context.registers[ARG0 + 1] = base; // siginfo
    context.registers[ARG0 + 2] = base + INFO_SIZE; // ucontext
    Some((base, context))
}

/// Read an entire owned user frame before accepting any register changes.
pub fn restore(space: &UserAddressSpace<'_, '_>, base: usize) -> Option<(UserContext, u64)> {
    let mut bytes = [0; FRAME_SIZE];
    space.copy_from_user(base, &mut bytes).ok()?;
    let context = decode_context(&bytes)?;
    if !executable(space, context.pc)
        || validate_user_range(context.stack_pointer().checked_sub(1)?, 1).is_err()
    {
        return None;
    }
    Some((context, get64(&bytes, SIGMASK)))
}

#[cfg(target_arch = "riscv64")]
const SP_REG: usize = 2;
#[cfg(target_arch = "loongarch64")]
const SP_REG: usize = 3;

#[inline(always)]
fn put64_slice(dst: &mut [u8], offset: usize, value: u64) {
    dst[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}
#[inline(always)]
fn put32_slice(dst: &mut [u8], offset: usize, value: u32) {
    dst[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}
#[inline(always)]
fn get64_slice(src: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(src[offset..offset + 8].try_into().unwrap())
}
#[inline(always)]
fn get32_slice(src: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(src[offset..offset + 4].try_into().unwrap())
}

/// Captured scalar FP state for zero-unwind in-trap signal delivery/return.
#[derive(Clone, Copy)]
pub struct TrapFpSnapshot {
    pub fregisters: [u64; 32],
    pub fcsr: usize,
    /// LoongArch64 condition-code register (`fcc0..fcc7`); unused on RISC-V.
    #[allow(dead_code)]
    pub fcc: usize,
    pub active: bool,
}

impl TrapFpSnapshot {
    pub const ZERO: Self = Self {
        fregisters: [0; 32],
        fcsr: 0,
        fcc: 0,
        active: false,
    };
}

/// Zero-unwind in-trap signal frame push when the signal restorer page is
/// already mapped and the frame fits within a single materialized writable
/// user stack page. Supports both inactive and active scalar FP state.
pub fn enter_in_trap(
    space: &mut UserAddressSpace<'_, '_>,
    regs: &mut [usize; 32],
    pc: &mut usize,
    handler: usize,
    info: &SignalInfo,
    saved_mask: u64,
    fp: &TrapFpSnapshot,
) -> Option<usize> {
    let restorer = space.signal_restorer()?;
    if !executable(space, handler) {
        return None;
    }
    let base = regs[SP_REG].checked_sub(FRAME_SIZE)? & !15;
    if (base & (gensokyo::mm::paging::PAGE_SIZE - 1)) + FRAME_SIZE > gensokyo::mm::paging::PAGE_SIZE
    {
        return None;
    }
    let info_bytes = info.to_bytes();
    let cur_pc = *pc;
    match space.try_with_private_write_slice(base, FRAME_SIZE, |dst| {
        // SAFETY: `dst` is valid writable RAM of length `FRAME_SIZE`.
        unsafe { gensokyo::mm::phys::fast_zero_bytes(dst.as_mut_ptr(), FRAME_SIZE) };
        dst[..INFO_SIZE].copy_from_slice(&info_bytes);
        put32_slice(dst, STACK_FLAGS, SS_DISABLE);
        put64_slice(dst, SIGMASK, saved_mask);
        #[cfg(target_arch = "riscv64")]
        {
            put64_slice(dst, MCONTEXT, cur_pc as u64);
            for (i, &val) in regs.iter().enumerate().skip(1) {
                put64_slice(dst, MCONTEXT + 8 * i, val as u64);
            }
            if fp.active {
                for (i, &val) in fp.fregisters.iter().enumerate() {
                    put64_slice(dst, MCONTEXT + 256 + 8 * i, val);
                }
                put32_slice(dst, MCONTEXT + 512, fp.fcsr as u32);
            }
        }
        #[cfg(target_arch = "loongarch64")]
        {
            put64_slice(dst, MCONTEXT, cur_pc as u64);
            for (i, &val) in regs.iter().enumerate().skip(1) {
                put64_slice(dst, MCONTEXT + 8 + 8 * i, val as u64);
            }
            put32_slice(dst, SC_FLAGS, 1);
            put32_slice(dst, FPU_HEADER, FPU_MAGIC);
            put32_slice(dst, FPU_HEADER + 4, FPU_SIZE as u32);
            if fp.active {
                for (i, &val) in fp.fregisters.iter().enumerate() {
                    put64_slice(dst, FPU + 8 * i, val);
                }
                put64_slice(dst, FPU + 256, fp.fcc as u64);
                put32_slice(dst, FPU + 264, fp.fcsr as u32);
            }
        }
    }) {
        Ok(Some(())) => {}
        _ => return None,
    }
    *pc = handler;
    regs[SP_REG] = base;
    regs[1] = restorer;
    regs[ARG0] = usize::from(info.number);
    regs[ARG0 + 1] = base;
    regs[ARG0 + 2] = base + INFO_SIZE;
    Some(base)
}

/// Zero-unwind in-trap `rt_sigreturn` frame restore. Succeeds whenever the
/// frame's scalar FP state matches `live_fp` (the normal case for integer
/// signal handlers even in FP-using programs); falls back (`None`) if the
/// handler mutated hardware FP or edited `ucontext` FP fields.
pub fn restore_in_trap(
    space: &UserAddressSpace<'_, '_>,
    base: usize,
    live_fp: &TrapFpSnapshot,
) -> Option<([usize; 32], usize, u64)> {
    if (base & (gensokyo::mm::paging::PAGE_SIZE - 1)) + FRAME_SIZE > gensokyo::mm::paging::PAGE_SIZE
    {
        return None;
    }
    let decoded = match space.try_with_private_read_slice(base, FRAME_SIZE, |src| {
        let mut regs = [0usize; 32];
        #[cfg(target_arch = "riscv64")]
        {
            if get32_slice(src, 1076) != 0
                || get32_slice(src, 1080) != 0
                || get32_slice(src, 1084) != 0
                || ((get32_slice(src, MCONTEXT + 512) & 0xff) as usize) != (live_fp.fcsr & 0xff)
            {
                return None;
            }
            for i in 0..32 {
                if get64_slice(src, MCONTEXT + 256 + 8 * i) != live_fp.fregisters[i] {
                    return None;
                }
            }
            let pc = get64_slice(src, MCONTEXT) as usize;
            for (i, slot) in regs.iter_mut().enumerate().skip(1) {
                *slot = get64_slice(src, MCONTEXT + 8 * i) as usize;
            }
            Some((regs, pc, get64_slice(src, SIGMASK)))
        }
        #[cfg(target_arch = "loongarch64")]
        {
            if get32_slice(src, SC_FLAGS) != 1
                || get32_slice(src, FPU_HEADER) != FPU_MAGIC
                || get32_slice(src, FPU_HEADER + 4) != FPU_SIZE as u32
                || get64_slice(src, FPU_HEADER + FPU_SIZE) != 0
            {
                return None;
            }
            let frame_fcc = (get64_slice(src, FPU + 256) & 0xff) as usize;
            let frame_fcsr = get32_slice(src, FPU + 264) & 0x1f1f_031f;
            if frame_fcsr & ((frame_fcsr & 0x1f) << 24) != 0
                || frame_fcc != (live_fp.fcc & 0xff)
                || (frame_fcsr as usize) != (live_fp.fcsr & 0x1f1f_031f)
            {
                return None;
            }
            for i in 0..32 {
                if get64_slice(src, FPU + 8 * i) != live_fp.fregisters[i] {
                    return None;
                }
            }
            let pc = get64_slice(src, MCONTEXT) as usize;
            for (i, slot) in regs.iter_mut().enumerate().skip(1) {
                *slot = get64_slice(src, MCONTEXT + 8 + 8 * i) as usize;
            }
            Some((regs, pc, get64_slice(src, SIGMASK)))
        }
    }) {
        Ok(Some(Some(res))) => res,
        _ => return None,
    };
    let (regs, pc, mask) = decoded;
    if !executable(space, pc) || validate_user_range(regs[SP_REG].checked_sub(1)?, 1).is_err() {
        return None;
    }
    Some((regs, pc, mask))
}
