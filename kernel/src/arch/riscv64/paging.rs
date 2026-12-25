//! RISC-V 64 Sv39 hardware paging, ASID allocation, and TLB maintenance.
//!
//! Manages `satp` activation, hardware ASID probing and generation rollover,
//! targeted/ASID-scoped `sfence.vma` flushes, instruction-cache coherence
//! (`fence.i`), and paging protection self-test probes (`paging.S`).

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicU16, Ordering};
use gensokyo::{mm::PhysAddr, paging::Format};

pub const FORMAT: Format = Format::Sv39;
pub const MMIO: &[(usize, usize)] = &[(0x10000000, 4096)];

global_asm!(include_str!("paging.S"));

/// Hardware-supported ASID mask probed on boot (`0` if ASIDs are unsupported).
static ASID_MASK: AtomicU16 = AtomicU16::new(0);
/// Next ASID to allocate (`1..=ASID_MASK`; `0` is reserved for kernel roots).
static NEXT_ASID: AtomicU16 = AtomicU16::new(1);
/// Monotonic generation bumped on ASID wrap (accompanied by a full TLB flush).
static ASID_GEN: AtomicU16 = AtomicU16::new(1);

/// # Safety
/// The roots must describe a complete live kernel mapping, including current PC,
/// SP, trap vectors, UART and allocator/table storage. One CPU, interrupts off.
pub unsafe fn activate(roots: [PhysAddr; 2]) {
    let probe = (8usize << 60) | (0xffffusize << 44) | (roots[0].0 >> 12);
    let satp = (8usize << 60) | (roots[0].0 >> 12);
    let readback: usize;
    // SAFETY: caller establishes mappings and table lifetime. Probe hardware
    // ASID width via satp[59:44] readback, then activate kernel root with ASID 0.
    unsafe {
        asm!(
            "sfence.vma zero, zero",
            "csrw satp, {probe}",
            "csrr {readback}, satp",
            "csrw satp, {satp}",
            "sfence.vma zero, zero",
            probe = in(reg) probe,
            readback = out(reg) readback,
            satp = in(reg) satp,
            options(nostack),
        )
    };
    let mask = ((readback >> 44) & 0xffff) as u16;
    ASID_MASK.store(mask, Ordering::Relaxed);
    NEXT_ASID.store(1, Ordering::Relaxed);
    ASID_GEN.fetch_add(1, Ordering::Relaxed);
}

#[allow(dead_code)]
pub fn current_asid_gen() -> u16 {
    ASID_GEN.load(Ordering::Relaxed)
}

/// Allocate a fresh `(generation, asid)` pair for a user address space.
/// On wrap, bumps generation and performs one full `sfence.vma zero, zero`.
#[allow(dead_code)]
pub fn alloc_asid() -> (u16, u16) {
    let max = ASID_MASK.load(Ordering::Relaxed);
    if max == 0 {
        return (0, 0);
    }
    let cur = NEXT_ASID.load(Ordering::Relaxed);
    if cur == 0 || cur > max {
        flush();
        let gen = ASID_GEN.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        NEXT_ASID.store(2, Ordering::Relaxed);
        (gen, 1)
    } else {
        NEXT_ASID.store(cur.wrapping_add(1), Ordering::Relaxed);
        (ASID_GEN.load(Ordering::Relaxed), cur)
    }
}

/// Fast ASID-tagged root switch when Sv39 paging is already active.
///
/// # Safety
/// Same mapping/lifetime contract as [`activate`]; Sv39 must already be active.
#[allow(dead_code)]
pub unsafe fn switch_roots_asid(roots: [PhysAddr; 2], asid: u16) {
    let max = ASID_MASK.load(Ordering::Relaxed);
    if max != 0 {
        let satp = (8usize << 60) | (((asid & max) as usize) << 44) | (roots[0].0 >> 12);
        // SAFETY: sole hart with SIE=0; distinct ASIDs isolate user TLBs without
        // flushing the SoftMMU TLB on every context switch.
        unsafe { asm!("csrw satp, {satp}", satp = in(reg) satp, options(nostack)) };
    } else {
        let satp = (8usize << 60) | (roots[0].0 >> 12);
        unsafe {
            asm!("csrw satp, {satp}", "sfence.vma zero, zero",
            satp = in(reg) satp, options(nostack))
        };
    }
}

/// Invalidate TLB entries for one ASID (or all entries if ASIDs are unavailable).
#[allow(dead_code)]
pub fn flush_asid(asid: u16) {
    let max = ASID_MASK.load(Ordering::Relaxed);
    if max != 0 && asid != 0 {
        let tag = (asid & max) as usize;
        // SAFETY: sole hart with SIE=0; invalidates only the targeted ASID.
        unsafe { asm!("sfence.vma zero, {asid}", asid = in(reg) tag, options(nostack)) };
    } else {
        flush();
    }
}

/// Invalidate TLB entries for one VA in one ASID (or all entries if ASIDs are unavailable).
#[allow(dead_code)]
#[inline]
pub fn flush_va(asid: u16, va: usize) {
    let max = ASID_MASK.load(Ordering::Relaxed);
    if max != 0 && asid != 0 {
        let tag = (asid & max) as usize;
        // SAFETY: sole hart with SIE=0; invalidates only `(va, asid)`.
        unsafe {
            asm!(
                "sfence.vma {va}, {asid}",
                va = in(reg) va,
                asid = in(reg) tag,
                options(nostack)
            )
        };
    } else {
        // SAFETY: sole hart with SIE=0; invalidates only `va` globally.
        unsafe { asm!("sfence.vma {va}, zero", va = in(reg) va, options(nostack)) };
    }
}

/// Invalidate a contiguous range `[lo, hi]` of 4 KiB pages in one ASID,
/// hoisting the `ASID_MASK` load out of the per-page `sfence.vma` loop.
#[allow(dead_code)]
#[inline]
pub fn flush_va_range(asid: u16, lo: usize, hi: usize) {
    let max = ASID_MASK.load(Ordering::Relaxed);
    let mut va = lo & !0xfff;
    let end = hi & !0xfff;
    if max != 0 && asid != 0 {
        let tag = (asid & max) as usize;
        // SAFETY: sole hart with SIE=0; invalidates only `(va, asid)`.
        unsafe {
            loop {
                asm!(
                    "sfence.vma {va}, {asid}",
                    va = in(reg) va,
                    asid = in(reg) tag,
                    options(nostack)
                );
                if va >= end {
                    break;
                }
                va = va.wrapping_add(0x1000);
            }
        }
    } else {
        // SAFETY: sole hart with SIE=0; invalidates only `va` globally.
        unsafe {
            loop {
                asm!("sfence.vma {va}, zero", va = in(reg) va, options(nostack));
                if va >= end {
                    break;
                }
                va = va.wrapping_add(0x1000);
            }
        }
    }
}

/// Invalidate a single VA in one ASID after a V=0 -> V=1 demand-fault fill.
/// Sv39 hardware never caches invalid PTEs, so no `sfence.vma` is required.
#[allow(dead_code)]
#[inline(always)]
pub fn flush_demand_va(_asid: u16, _va: usize) {}

pub fn flush() {
    // SAFETY: single kernel CPU owns all table changes; interrupts are disabled.
    unsafe { asm!("sfence.vma zero, zero", options(nostack)) };
}

/// Make written instructions visible to the fetch unit.
#[allow(dead_code)]
pub fn flush_instructions() {
    // SAFETY: single kernel CPU owns all code changes; the fence orders the
    // stores before the instruction fetch.
    unsafe { asm!("fence.i", options(nostack)) };
}

pub fn report_state() {
    let satp: usize;
    // SAFETY: privileged CSR reads in S-mode.
    unsafe { asm!("csrr {value}, satp", value = out(reg) satp, options(nomem, nostack)) };
    assert_eq!(satp >> 60, 8);
    crate::println!("  paging-state satp={:#x}", satp);
}

unsafe extern "C" {
    pub fn riscv64_paging_load(address: usize) -> !;
    pub fn riscv64_paging_store(address: usize) -> !;
    pub fn riscv64_paging_execute(address: usize) -> !;
}

/// # Safety
/// Only call after activation; this deliberately performs a fatal fault probe.
pub unsafe fn fault_load(address: usize) -> ! {
    unsafe { riscv64_paging_load(address) }
}
/// # Safety
/// As above; if permissions are wrong this writes the target before failing.
pub unsafe fn fault_store(address: usize) -> ! {
    unsafe { riscv64_paging_store(address) }
}
/// # Safety
/// The target must contain a valid return instruction, but be mapped NX.
pub unsafe fn fault_execute(address: usize) -> ! {
    unsafe { riscv64_paging_execute(address) }
}
pub const RETURN_INSTRUCTION: u32 = 0x00008067;
