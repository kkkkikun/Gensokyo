//! LA464 software refill: CSR/ELO layout checked against Linux v6.12
//! arch/loongarch/include/asm/loongarch.h and QEMU v10.0.2 (see references.md).
use core::arch::{asm, global_asm};
use gensokyo::{mm::PhysAddr, paging::Format};

pub const FORMAT: Format = Format::LoongArch48;
pub const MMIO: &[(usize, usize)] = &[(0x1fe00000, 4096), (0x100e0000, 4096)];

global_asm!(include_str!("paging.S"));

#[no_mangle]
static mut loongarch64_refill_count: usize = 0;

/// Scratch storage for `$t1..$t5` during `loongarch64_tlb_refill`.
///
/// The refill handler enters physical direct addressing (`DA=1, PG=0`) and
/// may interrupt PLV3 user code whose `$sp` is untrusted or zero. Using `TLBRSAVE`
/// (`0x8b`) plus this single-hart, non-nested physical buffer keeps TLB refill
/// completely independent of `$sp`.
#[repr(align(64))]
#[allow(dead_code)]
struct RefillScratch([u64; 5]);

#[no_mangle]
static mut LOONGARCH64_REFILL_SCRATCH: RefillScratch = RefillScratch([0; 5]);

unsafe extern "C" {
    fn loongarch64_tlb_refill();
    fn loongarch64_paging_load(address: usize) -> !;
    fn loongarch64_paging_store(address: usize) -> !;
    fn loongarch64_paging_execute(address: usize) -> !;
}

/// # Safety
/// Caller provides identity-mapped code/TLB-refill handler + scratch storage,
/// identity or `PGDH` direct-mapped table/metadata/stack RAM, and explicit
/// device mappings. Refill temporarily uses physical addressing (`DA=1, PG=0`)
/// and never touches `$sp`. Single-hart, interrupts disabled.
pub unsafe fn activate(roots: [PhysAddr; 2]) {
    let low = roots[0].0;
    let high = roots[1].0;
    let entry = loongarch64_tlb_refill as *const () as usize;
    assert_eq!(entry & 4095, 0);
    // SAFETY: same mapping/lifetime contract as above. CSR writes clobber their
    // input registers. All DMWs are disabled so tests exercise the TLB path.
    unsafe {
        asm!(
            "dbar 0", "csrwr {low}, 0x19", "csrwr {high}, 0x1a",
            "csrwr {entry}, 0x88", "csrwr $zero, 0x18",
            "csrwr $zero, 0x180", "csrwr $zero, 0x181",
            "csrwr $zero, 0x182", "csrwr $zero, 0x183",
            "li.d {scratch}, 12", "csrwr {scratch}, 0x1e",
            "invtlb 0, $zero, $zero", "li.d {scratch}, 16", "csrwr {scratch}, 0x0", "ibar 0",
            low = inout(reg) low => _, high = inout(reg) high => _,
            entry = inout(reg) entry => _, scratch = out(reg) _, options(nostack),
        );
    }
}

/// Fast root switch when LoongArch48 paging, TLBRENTRY, STLBPS, DMW0..3, ASID
/// and CRMD are already configured by [`activate`].
///
/// # Safety
/// Same mapping/lifetime contract as [`activate`]; paging must already be active.
#[allow(dead_code)]
pub unsafe fn switch_roots(roots: [PhysAddr; 2]) {
    let low = roots[0].0;
    let high = roots[1].0;
    // SAFETY: caller upholds live kernel mappings in `roots` on the sole hart
    // with interrupts disabled. Avoids redundant boot CSR writes and `ibar 0`
    // instruction-cache flushes on every context switch.
    unsafe {
        asm!(
            "dbar 0",
            "csrwr {low}, 0x19",
            "csrwr {high}, 0x1a",
            "invtlb 0, $zero, $zero",
            low = inout(reg) low => _,
            high = inout(reg) high => _,
            options(nostack),
        );
    }
}

pub fn flush() {
    // SAFETY: one CPU owns page-table updates. Refill sees published stores.
    unsafe { asm!("dbar 0", "invtlb 0, $zero, $zero", options(nostack)) };
}

/// Make written instructions visible to the fetch unit.
#[allow(dead_code)]
pub fn flush_instructions() {
    // SAFETY: one CPU owns all code changes; the barrier orders the stores
    // before the instruction cache is synchronized.
    unsafe { asm!("dbar 0", "ibar 0", options(nostack)) };
}

pub fn report_state() {
    let (crmd, low, high, dmw0, dmw1, dmw2, dmw3): (
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
    );
    // SAFETY: PLV0 CSR reads, and a volatile counter written only by local refill.
    unsafe {
        asm!("csrrd {crmd}, 0", "csrrd {low}, 0x19", "csrrd {high}, 0x1a",
            "csrrd {d0}, 0x180", "csrrd {d1}, 0x181", "csrrd {d2}, 0x182", "csrrd {d3}, 0x183",
            crmd = out(reg) crmd, low = out(reg) low, high = out(reg) high,
            d0 = out(reg) dmw0, d1 = out(reg) dmw1, d2 = out(reg) dmw2, d3 = out(reg) dmw3,
            options(nomem, nostack));
        let count = core::ptr::addr_of!(loongarch64_refill_count).read_volatile();
        assert_eq!(crmd & 0x1f, 16);
        assert_eq!(dmw0 | dmw1 | dmw2 | dmw3, 0);
        assert!(count > 0);
        crate::println!(
            "  paging-state crmd={:#x} pgdl={:#x} pgdh={:#x} dmw=0 refills={}",
            crmd,
            low,
            high,
            count
        );
    }
}

/// # Safety
/// Deliberately access an unmapped page only after the full kernel is paged.
pub unsafe fn fault_load(address: usize) -> ! {
    unsafe { loongarch64_paging_load(address) }
}
/// # Safety
/// Deliberately write a read-only target; a broken mapping could modify it.
pub unsafe fn fault_store(address: usize) -> ! {
    unsafe { loongarch64_paging_store(address) }
}
/// # Safety
/// The target must contain a valid return instruction, but be mapped NX.
pub unsafe fn fault_execute(address: usize) -> ! {
    unsafe { loongarch64_paging_execute(address) }
}
pub const RETURN_INSTRUCTION: u32 = 0x4c000020;
