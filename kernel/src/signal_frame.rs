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

/// Naturally aligned little-endian word accessors for 16-byte-aligned in-trap
/// signal frames, preventing LLVM from expanding slice byte-copies into 4–8
/// `sb`/`lbu` instructions on RV64 `riscv64imac`.
///
/// # Safety
/// `ptr` must be 8-byte aligned with `offset + 8 <= FRAME_SIZE` and `offset % 8 == 0`.
#[inline(always)]
unsafe fn put64_aligned(ptr: *mut u8, offset: usize, value: u64) {
    debug_assert!((ptr as usize).is_multiple_of(8) && offset.is_multiple_of(8));
    unsafe { *(ptr.add(offset) as *mut u64) = value };
}
#[inline(always)]
unsafe fn put32_aligned(ptr: *mut u8, offset: usize, value: u32) {
    debug_assert!((ptr as usize).is_multiple_of(4) && offset.is_multiple_of(4));
    unsafe { *(ptr.add(offset) as *mut u32) = value };
}
#[inline(always)]
unsafe fn get64_aligned(ptr: *const u8, offset: usize) -> u64 {
    debug_assert!((ptr as usize).is_multiple_of(8) && offset.is_multiple_of(8));
    unsafe { *(ptr.add(offset) as *const u64) }
}
#[inline(always)]
unsafe fn get32_aligned(ptr: *const u8, offset: usize) -> u32 {
    debug_assert!((ptr as usize).is_multiple_of(4) && offset.is_multiple_of(4));
    unsafe { *(ptr.add(offset) as *const u32) }
}

static ZERO_FREGISTERS: [u64; 32] = [0; 32];

/// Zero-copy reference to the active slice's scalar FP state for in-trap
/// signal delivery and `rt_sigreturn` verification.
#[derive(Clone, Copy)]
pub struct TrapFpRef {
    pub fregisters: &'static [u64; 32],
    pub fcsr: usize,
    /// LoongArch64 condition-code register (`fcc0..fcc7`); unused on RISC-V.
    #[allow(dead_code)]
    pub fcc: usize,
    pub active: bool,
}

impl TrapFpRef {
    pub const ZERO: Self = Self {
        fregisters: &ZERO_FREGISTERS,
        fcsr: 0,
        fcc: 0,
        active: false,
    };
}

/// Per-slice cached translations for zero-unwind in-trap signal delivery and
/// `rt_sigreturn`, invalidated automatically whenever `space.tlb_tag()` changes.
/// Holds 2 executable-page slots so signal delivery (`handler` page) and
/// `rt_sigreturn` (interrupted caller page, e.g. `kill`) never thrash each other.
#[derive(Clone, Copy)]
pub struct SignalFastCache {
    tlb_tag: u64,
    exec_page: usize,
    exec_page2: usize,
    stack_va_page: usize,
    stack_pa: usize,
    stack_va_page2: usize,
    stack_pa2: usize,
}

impl SignalFastCache {
    pub const fn new() -> Self {
        Self {
            tlb_tag: u64::MAX,
            exec_page: usize::MAX,
            exec_page2: usize::MAX,
            stack_va_page: usize::MAX,
            stack_pa: 0,
            stack_va_page2: usize::MAX,
            stack_pa2: 0,
        }
    }

    #[inline(always)]
    pub fn is_dirty(&self) -> bool {
        self.tlb_tag != u64::MAX
    }

    #[inline(always)]
    pub fn reset(&mut self) {
        self.tlb_tag = u64::MAX;
        self.exec_page = usize::MAX;
        self.exec_page2 = usize::MAX;
        self.stack_va_page = usize::MAX;
        self.stack_pa = 0;
        self.stack_va_page2 = usize::MAX;
        self.stack_pa2 = 0;
    }

    #[inline(always)]
    fn sync_tag(&mut self, space: &UserAddressSpace<'_, '_>) {
        let tag = space.tlb_tag();
        if self.tlb_tag != tag {
            self.tlb_tag = tag;
            self.exec_page = usize::MAX;
            self.exec_page2 = usize::MAX;
            self.stack_va_page = usize::MAX;
            self.stack_pa = 0;
            self.stack_va_page2 = usize::MAX;
            self.stack_pa2 = 0;
        }
    }

    #[inline(always)]
    fn check_executable(&mut self, space: &UserAddressSpace<'_, '_>, pc: usize) -> bool {
        if pc % INSN_ALIGN != 0 {
            return false;
        }
        let page = pc & !(gensokyo::mm::paging::PAGE_SIZE - 1);
        if page == self.exec_page || page == self.exec_page2 {
            return true;
        }
        if executable(space, pc) {
            if self.exec_page != usize::MAX {
                self.exec_page2 = self.exec_page;
            }
            self.exec_page = page;
            true
        } else {
            false
        }
    }

    #[inline(always)]
    fn resolve_stack_page(
        &mut self,
        space: &mut UserAddressSpace<'_, '_>,
        addr: usize,
        len: usize,
    ) -> Option<*mut u8> {
        const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
        let off = addr & (PAGE - 1);
        let page = addr & !(PAGE - 1);
        if page == self.stack_va_page {
            return Some((self.stack_pa + off) as *mut u8);
        }
        if page == self.stack_va_page2 {
            return Some((self.stack_pa2 + off) as *mut u8);
        }
        let pa_rw = space.resolve_private_write_page(addr, len)?;
        let pa = pa_rw & !(PAGE - 1);
        if self.stack_va_page != usize::MAX && self.stack_va_page != page {
            self.stack_va_page2 = self.stack_va_page;
            self.stack_pa2 = self.stack_pa;
        }
        self.stack_va_page = page;
        self.stack_pa = pa;
        Some((pa + off) as *mut u8)
    }

    #[inline(always)]
    fn resolve_stack_frame(
        &mut self,
        space: &mut UserAddressSpace<'_, '_>,
        base: usize,
    ) -> Option<(*mut u8, usize, *mut u8, usize)> {
        const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
        let off = base & (PAGE - 1);
        if off + FRAME_SIZE <= PAGE {
            let p0 = self.resolve_stack_page(space, base, FRAME_SIZE)?;
            return Some((p0, FRAME_SIZE, core::ptr::null_mut(), 0));
        }
        let head = PAGE - off;
        let tail = FRAME_SIZE - head;
        let p0 = self.resolve_stack_page(space, base, head)?;
        let p1 = self.resolve_stack_page(space, base.checked_add(head)?, tail)?;
        Some((p0, head, p1, tail))
    }
}

/// Fast 64-bit equality comparison for 32 scalar FP registers (`256` bytes),
/// avoiding `compiler_builtins::memcmp`'s byte-by-byte loop (~1,800 insns).
///
/// # Safety
/// `a` must be 8-byte aligned and valid for reads of 32 `u64` values.
#[inline(always)]
unsafe fn fp_regs_equal(a: *const u64, b: &[u64; 32]) -> bool {
    let bp = b.as_ptr();
    let mut i = 0usize;
    while i < 32 {
        // SAFETY: `a` and `bp` both point to 32 aligned `u64` entries.
        unsafe {
            if *a.add(i) != *bp.add(i)
                || *a.add(i + 1) != *bp.add(i + 1)
                || *a.add(i + 2) != *bp.add(i + 2)
                || *a.add(i + 3) != *bp.add(i + 3)
            {
                return false;
            }
        }
        i += 4;
    }
    true
}

#[inline(always)]
unsafe fn fill_in_trap_frame(
    dst_ptr: *mut u8,
    regs: &[usize; 32],
    cur_pc: usize,
    saved_arg0: usize,
    info: &SignalInfo,
    saved_mask: u64,
    fp: &TrapFpRef,
) {
    // SAFETY: `dst_ptr` points to 16-byte aligned writable memory of length
    // `FRAME_SIZE`. Zero only gaps not overwritten below:
    // - RV64: `[0..304)` and `[560..1088)` when `!fp.active` (`[304..560)` is
    //   written by `copy_regs_256` + `cur_pc` at `304`), or `[0..304)` +
    //   `[816..1088)` when `fp.active`.
    // - LA64: `[0..304)` and `[568..880)` when `!fp.active` (`[304..312)` is
    //   `cur_pc`, `[312..568)` is written by `copy_regs_256` with `regs[0]==0`),
    //   or `[0..304)` + `[568..592)` + `[848..880)` when `fp.active`.
    unsafe {
        #[cfg(target_arch = "riscv64")]
        {
            if !fp.active {
                gensokyo::mm::phys::zero_signal_frame_inactive(dst_ptr);
                info.write_into_zeroed_aligned(dst_ptr);
                put32_aligned(dst_ptr, STACK_FLAGS, SS_DISABLE);
                put64_aligned(dst_ptr, SIGMASK, saved_mask);
                gensokyo::mm::phys::copy_regs_256(
                    regs.as_ptr(),
                    dst_ptr.add(MCONTEXT).cast::<usize>(),
                );
                put64_aligned(dst_ptr, MCONTEXT, cur_pc as u64);
                put64_aligned(dst_ptr, MCONTEXT + 8 * ARG0, saved_arg0 as u64);
            } else {
                gensokyo::mm::phys::fast_zero_bytes(dst_ptr, MCONTEXT);
                info.write_into_zeroed_aligned(dst_ptr);
                put32_aligned(dst_ptr, STACK_FLAGS, SS_DISABLE);
                put64_aligned(dst_ptr, SIGMASK, saved_mask);
                gensokyo::mm::phys::copy_regs_256(
                    regs.as_ptr(),
                    dst_ptr.add(MCONTEXT).cast::<usize>(),
                );
                put64_aligned(dst_ptr, MCONTEXT, cur_pc as u64);
                put64_aligned(dst_ptr, MCONTEXT + 8 * ARG0, saved_arg0 as u64);
                gensokyo::mm::phys::copy_regs_256(
                    fp.fregisters.as_ptr().cast::<usize>(),
                    dst_ptr.add(MCONTEXT + 256).cast::<usize>(),
                );
                gensokyo::mm::phys::fast_zero_bytes(
                    dst_ptr.add(MCONTEXT + 512),
                    FRAME_SIZE - (MCONTEXT + 512),
                );
                put32_aligned(dst_ptr, MCONTEXT + 512, fp.fcsr as u32);
            }
        }
        #[cfg(target_arch = "loongarch64")]
        {
            debug_assert_eq!(regs[0], 0);
            if !fp.active {
                gensokyo::mm::phys::zero_signal_frame_inactive(dst_ptr);
                info.write_into_zeroed_aligned(dst_ptr);
                put32_aligned(dst_ptr, STACK_FLAGS, SS_DISABLE);
                put64_aligned(dst_ptr, SIGMASK, saved_mask);
                put64_aligned(dst_ptr, MCONTEXT, cur_pc as u64);
                gensokyo::mm::phys::copy_regs_256(
                    regs.as_ptr(),
                    dst_ptr.add(MCONTEXT + 8).cast::<usize>(),
                );
                put64_aligned(dst_ptr, MCONTEXT + 8 + 8 * ARG0, saved_arg0 as u64);
                put32_aligned(dst_ptr, SC_FLAGS, 1);
                put32_aligned(dst_ptr, FPU_HEADER, FPU_MAGIC);
                put32_aligned(dst_ptr, FPU_HEADER + 4, FPU_SIZE as u32);
            } else {
                gensokyo::mm::phys::fast_zero_bytes(dst_ptr, MCONTEXT);
                info.write_into_zeroed_aligned(dst_ptr);
                put32_aligned(dst_ptr, STACK_FLAGS, SS_DISABLE);
                put64_aligned(dst_ptr, SIGMASK, saved_mask);
                put64_aligned(dst_ptr, MCONTEXT, cur_pc as u64);
                gensokyo::mm::phys::copy_regs_256(
                    regs.as_ptr(),
                    dst_ptr.add(MCONTEXT + 8).cast::<usize>(),
                );
                put64_aligned(dst_ptr, MCONTEXT + 8 + 8 * ARG0, saved_arg0 as u64);
                // Zero padding/header gaps `[MCONTEXT+264..FPU]` (24 B) and `[FPU+256..FRAME_SIZE]` (32 B).
                gensokyo::mm::phys::fast_zero_bytes(
                    dst_ptr.add(MCONTEXT + 264),
                    FPU - (MCONTEXT + 264),
                );
                put32_aligned(dst_ptr, SC_FLAGS, 1);
                put32_aligned(dst_ptr, FPU_HEADER, FPU_MAGIC);
                put32_aligned(dst_ptr, FPU_HEADER + 4, FPU_SIZE as u32);
                gensokyo::mm::phys::copy_regs_256(
                    fp.fregisters.as_ptr().cast::<usize>(),
                    dst_ptr.add(FPU).cast::<usize>(),
                );
                gensokyo::mm::phys::fast_zero_bytes(
                    dst_ptr.add(FPU + 256),
                    FRAME_SIZE - (FPU + 256),
                );
                put64_aligned(dst_ptr, FPU + 256, fp.fcc as u64);
                put32_aligned(dst_ptr, FPU + 264, fp.fcsr as u32);
            }
        }
    }
}

/// Cold out-of-line helper for 2-page-straddling signal frame pushes so the
/// common 1-page `enter_in_trap` path keeps a minimal stack frame.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
unsafe fn fill_in_trap_frame_split(
    p0: *mut u8,
    head: usize,
    p1: *mut u8,
    tail: usize,
    regs: &[usize; 32],
    cur_pc: usize,
    saved_arg0: usize,
    info: &SignalInfo,
    saved_mask: u64,
    fp: &TrapFpRef,
) {
    let mut scratch = core::mem::MaybeUninit::<[u64; FRAME_SIZE / 8]>::uninit();
    let tmp = scratch.as_mut_ptr().cast::<u8>();
    // SAFETY: `tmp` is 8-byte aligned with `FRAME_SIZE` bytes; `p0`/`p1` are
    // validated writable user RAM summing to `FRAME_SIZE`.
    unsafe {
        fill_in_trap_frame(tmp, regs, cur_pc, saved_arg0, info, saved_mask, fp);
        gensokyo::mm::phys::fast_copy_nonoverlapping(tmp, p0, head);
        gensokyo::mm::phys::fast_copy_nonoverlapping(tmp.add(head), p1, tail);
    }
}

/// Zero-unwind in-trap signal frame push when the signal restorer page is
/// already mapped and the frame fits within 1–2 materialized writable user
/// stack pages. Supports both inactive and active scalar FP state.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
pub fn enter_in_trap(
    space: &mut UserAddressSpace<'_, '_>,
    cache: &mut SignalFastCache,
    regs: &mut [usize; 32],
    pc: &mut usize,
    handler: usize,
    info: &SignalInfo,
    saved_mask: u64,
    fp: &TrapFpRef,
    arg0_return: Option<usize>,
) -> Option<usize> {
    let restorer = space.signal_restorer()?;
    cache.sync_tag(space);
    if !cache.check_executable(space, handler) {
        return None;
    }
    let base = regs[SP_REG].checked_sub(FRAME_SIZE)? & !15;
    let (p0, head, p1, tail) = cache.resolve_stack_frame(space, base)?;
    let cur_pc = *pc;
    let saved_arg0 = arg0_return.unwrap_or(regs[ARG0]);
    if tail == 0 {
        // SAFETY: `p0` is validated 16-byte aligned writable user RAM of length `FRAME_SIZE`.
        unsafe { fill_in_trap_frame(p0, regs, cur_pc, saved_arg0, info, saved_mask, fp) };
    } else {
        // SAFETY: `p0`/`p1` are validated writable user RAM summing to `FRAME_SIZE`.
        unsafe {
            fill_in_trap_frame_split(
                p0, head, p1, tail, regs, cur_pc, saved_arg0, info, saved_mask, fp,
            );
        }
    }
    *pc = handler;
    regs[SP_REG] = base;
    regs[1] = restorer;
    regs[ARG0] = usize::from(info.number);
    regs[ARG0 + 1] = base;
    regs[ARG0 + 2] = base + INFO_SIZE;
    Some(base)
}

#[inline(always)]
unsafe fn decode_in_trap_frame(
    space: &UserAddressSpace<'_, '_>,
    cache: &mut SignalFastCache,
    src_ptr: *const u8,
    live_fp: &TrapFpRef,
    out_regs: &mut [usize; 32],
) -> Option<(usize, u64)> {
    // SAFETY: `src_ptr` points to 8-byte aligned readable memory covering
    // `FRAME_SIZE` bytes on the sole hart with SIE=0.
    let (pc, mask, next_sp) = unsafe {
        #[cfg(target_arch = "riscv64")]
        {
            if get32_aligned(src_ptr, 1076) != 0
                || get32_aligned(src_ptr, 1080) != 0
                || get32_aligned(src_ptr, 1084) != 0
                || ((get32_aligned(src_ptr, MCONTEXT + 512) & 0xff) as usize)
                    != (live_fp.fcsr & 0xff)
            {
                return None;
            }
            let fp_ptr = src_ptr.add(MCONTEXT + 256).cast::<u64>();
            let fp_ok = if !live_fp.active {
                gensokyo::mm::phys::is_zero_256_aligned(fp_ptr)
            } else {
                fp_regs_equal(fp_ptr, live_fp.fregisters)
            };
            if !fp_ok {
                return None;
            }
            let pc = get64_aligned(src_ptr, MCONTEXT) as usize;
            let next_sp = get64_aligned(src_ptr, MCONTEXT + 8 * SP_REG) as usize;
            (pc, get64_aligned(src_ptr, SIGMASK), next_sp)
        }
        #[cfg(target_arch = "loongarch64")]
        {
            if get32_aligned(src_ptr, SC_FLAGS) != 1
                || get32_aligned(src_ptr, FPU_HEADER) != FPU_MAGIC
                || get32_aligned(src_ptr, FPU_HEADER + 4) != FPU_SIZE as u32
                || get64_aligned(src_ptr, FPU_HEADER + FPU_SIZE) != 0
            {
                return None;
            }
            let frame_fcc = (get64_aligned(src_ptr, FPU + 256) & 0xff) as usize;
            let frame_fcsr = get32_aligned(src_ptr, FPU + 264) & 0x1f1f_031f;
            if frame_fcsr & ((frame_fcsr & 0x1f) << 24) != 0
                || frame_fcc != (live_fp.fcc & 0xff)
                || (frame_fcsr as usize) != (live_fp.fcsr & 0x1f1f_031f)
            {
                return None;
            }
            let fp_ptr = src_ptr.add(FPU).cast::<u64>();
            let fp_ok = if !live_fp.active {
                gensokyo::mm::phys::is_zero_256_aligned(fp_ptr)
            } else {
                fp_regs_equal(fp_ptr, live_fp.fregisters)
            };
            if !fp_ok {
                return None;
            }
            let pc = get64_aligned(src_ptr, MCONTEXT) as usize;
            let next_sp = get64_aligned(src_ptr, MCONTEXT + 8 + 8 * SP_REG) as usize;
            (pc, get64_aligned(src_ptr, SIGMASK), next_sp)
        }
    };
    if !cache.check_executable(space, pc)
        || validate_user_range(next_sp.checked_sub(1)?, 1).is_err()
    {
        return None;
    }
    // SAFETY: `src_ptr` is validated 8-byte aligned readable `FRAME_SIZE` RAM,
    // disjoint from `out_regs`; slot 0 is reset to `0` after the 256B copy.
    unsafe {
        #[cfg(target_arch = "riscv64")]
        gensokyo::mm::phys::copy_regs_256(
            src_ptr.add(MCONTEXT).cast::<usize>(),
            out_regs.as_mut_ptr(),
        );
        #[cfg(target_arch = "loongarch64")]
        gensokyo::mm::phys::copy_regs_256(
            src_ptr.add(MCONTEXT + 8).cast::<usize>(),
            out_regs.as_mut_ptr(),
        );
    }
    out_regs[0] = 0;
    Some((pc, mask))
}

/// Cold out-of-line helper for 2-page-straddling `rt_sigreturn` frames so the
/// common 1-page `restore_in_trap` path has zero stack scratch allocation.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
unsafe fn restore_in_trap_split(
    space: &UserAddressSpace<'_, '_>,
    cache: &mut SignalFastCache,
    p0: *const u8,
    head: usize,
    p1: *const u8,
    tail: usize,
    live_fp: &TrapFpRef,
    out_regs: &mut [usize; 32],
) -> Option<(usize, u64)> {
    let mut scratch = core::mem::MaybeUninit::<[u64; FRAME_SIZE / 8]>::uninit();
    let tmp = scratch.as_mut_ptr().cast::<u8>();
    // SAFETY: `p0`/`p1` are validated readable user RAM summing to `FRAME_SIZE`.
    unsafe {
        gensokyo::mm::phys::fast_copy_nonoverlapping(p0, tmp, head);
        gensokyo::mm::phys::fast_copy_nonoverlapping(p1, tmp.add(head), tail);
        decode_in_trap_frame(space, cache, tmp as *const u8, live_fp, out_regs)
    }
}

/// Zero-unwind in-trap `rt_sigreturn` frame restore. Succeeds whenever the
/// frame's scalar FP state matches `live_fp` (including 2-page-straddling
/// stack frames); falls back (`None`) if the handler mutated FP or `ucontext`.
#[inline(always)]
pub fn restore_in_trap(
    space: &mut UserAddressSpace<'_, '_>,
    cache: &mut SignalFastCache,
    base: usize,
    live_fp: &TrapFpRef,
    out_regs: &mut [usize; 32],
) -> Option<(usize, u64)> {
    if !base.is_multiple_of(8) {
        return None;
    }
    cache.sync_tag(space);
    let (p0, head, p1, tail) = cache.resolve_stack_frame(space, base)?;
    if tail == 0 {
        // SAFETY: `p0` is validated 16-byte aligned user stack RAM of length `FRAME_SIZE`.
        unsafe { decode_in_trap_frame(space, cache, p0 as *const u8, live_fp, out_regs) }
    } else {
        // SAFETY: `p0`/`p1` are validated user stack RAM summing to `FRAME_SIZE`.
        unsafe {
            restore_in_trap_split(
                space,
                cache,
                p0 as *const u8,
                head,
                p1 as *const u8,
                tail,
                live_fp,
                out_regs,
            )
        }
    }
}
