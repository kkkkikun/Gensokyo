//! LA464 software refill: CSR/ELO layout checked against Linux v6.12
//! arch/loongarch/include/asm/loongarch.h and QEMU v10.0.2 (see references.md).
use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicU16, Ordering};
use gensokyo::{mm::PhysAddr, paging::Format};

/// LA464 implements 10-bit ASIDs (`0..=1023`); ASID `0` is reserved for kernel roots.
const MAX_ASID: u16 = 1023;
static NEXT_ASID: AtomicU16 = AtomicU16::new(1);
static ASID_GEN: AtomicU16 = AtomicU16::new(1);

pub const FORMAT: Format = Format::LoongArch48;
pub const MMIO: &[(usize, usize)] = &[(0x1fe00000, 4096), (0x100e0000, 4096)];

const COUNT_REFILLS: usize = if cfg!(feature = "contest") { 0 } else { 1 };
global_asm!(include_str!("paging.S"), count_refills = const COUNT_REFILLS);

#[used]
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

#[used]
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
    // Hardware page-walk geometry for 48-bit VA, 4 levels × 9 bits, 8-byte PTEs
    // (LoongArch Vol 1 §7.5.7-7.5.8):
    // - PWCL (0x1c): PTbase=12, PTwidth=9, Dir1_base=21, Dir1_width=9,
    //                Dir2_base=30, Dir2_width=9, PTEWidth=0 (64-bit).
    // - PWCH (0x1d): Dir3_base=39, Dir3_width=9.
    const PWCL_48: usize = 12 | (9 << 5) | (21 << 10) | (9 << 15) | (30 << 20) | (9 << 25);
    const PWCH_48: usize = 39 | (9 << 6);
    let pwcl = PWCL_48;
    let pwch = PWCH_48;
    // SAFETY: same mapping/lifetime contract as above. CSR writes clobber their
    // input registers. All DMWs are disabled so tests exercise the TLB path.
    unsafe {
        asm!(
            "dbar 0", "csrwr {low}, 0x19", "csrwr {high}, 0x1a",
            "csrwr {pwcl}, 0x1c", "csrwr {pwch}, 0x1d",
            "csrwr {entry}, 0x88", "csrwr $zero, 0x18",
            "csrwr $zero, 0x180", "csrwr $zero, 0x181",
            "csrwr $zero, 0x182", "csrwr $zero, 0x183",
            "li.d {scratch}, 12", "csrwr {scratch}, 0x1e",
            "li.d {scratch}, 12", "csrwr {scratch}, 0x8e",
            "invtlb 0, $zero, $zero", "li.d {scratch}, 16", "csrwr {scratch}, 0x0", "ibar 0",
            low = inout(reg) low => _, high = inout(reg) high => _,
            pwcl = inout(reg) pwcl => _, pwch = inout(reg) pwch => _,
            entry = inout(reg) entry => _, scratch = out(reg) _, options(nostack),
        );
    }
    NEXT_ASID.store(1, Ordering::Relaxed);
    ASID_GEN.fetch_add(1, Ordering::Relaxed);
}

#[allow(dead_code)]
pub fn current_asid_gen() -> u16 {
    ASID_GEN.load(Ordering::Relaxed)
}

/// Allocate a fresh `(generation, asid)` pair (`1..=1023`). On wrap, bumps
/// generation and flushes the full TLB once.
#[allow(dead_code)]
pub fn alloc_asid() -> (u16, u16) {
    let cur = NEXT_ASID.load(Ordering::Relaxed);
    if cur == 0 || cur > MAX_ASID {
        flush();
        let gen = ASID_GEN.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        NEXT_ASID.store(2, Ordering::Relaxed);
        (gen, 1)
    } else {
        NEXT_ASID.store(cur.wrapping_add(1), Ordering::Relaxed);
        (ASID_GEN.load(Ordering::Relaxed), cur)
    }
}

/// Fast ASID-tagged root switch when LoongArch48 paging is already active.
/// Skips rewriting `PGDH` (`0x1a`) when the caller confirms the kernel half
/// root is unchanged (the common user-to-user context-switch case).
///
/// # Safety
/// Same mapping/lifetime contract as [`activate`]; paging must already be active.
#[allow(dead_code)]
pub unsafe fn switch_roots_asid_pgdh(roots: [PhysAddr; 2], asid: u16, update_pgdh: bool) {
    let low = roots[0].0;
    let tag = (asid & MAX_ASID) as usize;
    if update_pgdh {
        let high = roots[1].0;
        // SAFETY: sole hart with interrupts disabled; distinct CSR.ASID (0x18) tags
        // isolate per-process STLB entries without flushing the TLB on every switch.
        unsafe {
            asm!(
                "dbar 0",
                "csrwr {low}, 0x19",
                "csrwr {high}, 0x1a",
                "csrwr {asid}, 0x18",
                low = inout(reg) low => _,
                high = inout(reg) high => _,
                asid = inout(reg) tag => _,
                options(nostack),
            );
        }
    } else {
        // SAFETY: `PGDH` already holds `roots[1]`; only `PGDL` and `ASID` change.
        unsafe {
            asm!(
                "csrwr {low}, 0x19",
                "csrwr {asid}, 0x18",
                low = inout(reg) low => _,
                asid = inout(reg) tag => _,
                options(nostack),
            );
        }
    }
}

/// Fast ASID-tagged root switch updating both `PGDL` and `PGDH`.
///
/// # Safety
/// Same mapping/lifetime contract as [`activate`]; paging must already be active.
#[allow(dead_code)]
pub unsafe fn switch_roots_asid(roots: [PhysAddr; 2], asid: u16) {
    // SAFETY: forwarded from caller.
    unsafe { switch_roots_asid_pgdh(roots, asid, true) };
}

/// Invalidate non-global TLB entries for one ASID (`invtlb 0x4, rj, $zero`).
#[allow(dead_code)]
pub fn flush_asid(asid: u16) {
    if asid != 0 {
        let tag = (asid & MAX_ASID) as usize;
        // SAFETY: sole hart with interrupts disabled; invalidates only `asid`.
        unsafe {
            asm!("dbar 0", "invtlb 0x4, {asid}, $zero", asid = in(reg) tag, options(nostack))
        };
    } else {
        flush();
    }
}

/// Invalidate a single VA in one ASID (`invtlb 0x5, rj, rk`) after a V=0 -> V=1
/// demand-fault fill so any negative TLB entry for `va` is cleared without
/// flushing the entire ASID TLB.
#[allow(dead_code)]
pub fn flush_demand_va(asid: u16, va: usize) {
    let tag = (asid & MAX_ASID) as usize;
    let page_va = va & !0xfff;
    // SAFETY: sole hart with interrupts disabled; invalidates only `(asid, page_va)`.
    unsafe {
        asm!(
            "dbar 0",
            "invtlb 0x5, {asid}, {va}",
            asid = in(reg) tag,
            va = in(reg) page_va,
            options(nostack)
        )
    };
}

/// Invalidate a contiguous range `[lo, hi]` of 8 KiB dual-page STLB slots in
/// one ASID with a single leading `dbar 0` instead of one barrier per slot.
#[allow(dead_code)]
pub fn flush_va_range(asid: u16, lo: usize, hi: usize) {
    let tag = (asid & MAX_ASID) as usize;
    let mut va = lo & !0x1fff;
    let end = hi & !0x1fff;
    // SAFETY: sole hart with interrupts disabled; invalidates only `(asid, va)`.
    unsafe {
        asm!("dbar 0", options(nostack));
        loop {
            asm!(
                "invtlb 0x5, {asid}, {va}",
                asid = in(reg) tag,
                va = in(reg) va,
                options(nostack)
            );
            if va >= end {
                break;
            }
            va = va.wrapping_add(0x2000);
        }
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
        if COUNT_REFILLS != 0 {
            assert!(count > 0);
        }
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
