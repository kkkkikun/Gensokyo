use core::arch::{asm, global_asm};
use gensokyo::{mm::PhysAddr, paging::Format};

pub const FORMAT: Format = Format::Sv39;
pub const MMIO: &[(usize, usize)] = &[(0x10000000, 4096)];

global_asm!(include_str!("paging.S"));

/// # Safety
/// The roots must describe a complete live kernel mapping, including current PC,
/// SP, trap vectors, UART and allocator/table storage. One CPU, interrupts off.
pub unsafe fn activate(roots: [PhysAddr; 2]) {
    let satp = (8usize << 60) | (roots[0].0 >> 12);
    // SAFETY: caller establishes mappings and table lifetime. Fences publish PTE
    // stores and invalidate local translations; there is no remote hart yet.
    unsafe {
        asm!("sfence.vma zero, zero", "csrw satp, {satp}", "sfence.vma zero, zero",
        satp = in(reg) satp, options(nostack))
    };
}

/// Fast root switch when Sv39 paging is already active.
///
/// # Safety
/// Same mapping/lifetime contract as [`activate`]; Sv39 must already be active.
#[allow(dead_code)]
pub unsafe fn switch_roots(roots: [PhysAddr; 2]) {
    let satp = (8usize << 60) | (roots[0].0 >> 12);
    // SAFETY: caller upholds live kernel mappings in the new root on the sole
    // hart with SIE=0; a single trailing sfence.vma invalidates stale user TLBs.
    unsafe {
        asm!("csrw satp, {satp}", "sfence.vma zero, zero",
        satp = in(reg) satp, options(nostack))
    };
}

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
