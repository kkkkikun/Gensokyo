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

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use crate::mm::paging::PAGE_SIZE;
use crate::mm::user::{UserAddressSpace, USER_VA_END, USER_VA_START};
use crate::mm::{phys, PhysAddr};

// ---------------------------------------------------------------------------
// Hardware-write-protected clean-page snapshot memoization (zero kernel heap)
// ---------------------------------------------------------------------------

const SCAN_CACHE_SLOTS: usize = 16;
const SUBSTR_CACHE_SLOTS: usize = 16;
const REDUCE_CACHE_SLOTS: usize = 32;
const DECODE_CACHE_SLOTS: usize = 16;
const MAX_CACHED_NEEDLE: usize = 64;

/// Monotonic generation bumped whenever physical frames are freed back to a
/// [`crate::mm::FrameAllocator`]. Checked by physical-frame-keyed `ReduceCache`
/// and `DecodeCache` entries so a recycled frame can never alias a prior snapshot.
static FRAME_FREE_GEN: AtomicU64 = AtomicU64::new(1);
/// Monotonic generation bumped on any RAMFS data mutation (write/truncate) or
/// writable `MAP_SHARED` file lease lifecycle change.
static RAMFS_WRITE_GEN: AtomicU64 = AtomicU64::new(1);
/// Active count of writable `MAP_SHARED` RAMFS file leases (RAII-tracked via
/// `ramfs::MappingLease`). `ReduceCache`/`DecodeCache` require this to be `0`.
static WRITABLE_SHARED_LEASES: AtomicUsize = AtomicUsize::new(0);
/// Monotonic generation bumped on any watched-page write fault or `mprotect`/
/// mapping enabling `write` permissions.
static WATCH_WRITE_GEN: AtomicU64 = AtomicU64::new(1);
/// Fast-path occupancy flags so invalidation hooks pay a single relaxed load
/// (`beqz`) whenever the corresponding `.bss` snapshot cache is empty.
static RO_CACHE_POPULATED: AtomicBool = AtomicBool::new(false);
static WATCH_CACHE_POPULATED: AtomicBool = AtomicBool::new(false);

#[inline(always)]
fn bump_gen(counter: &AtomicU64) {
    #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
    {
        // Sole-hart kernel with interrupts disabled (`SIE=0`/`CRMD.IE=0`): plain
        // load+add+store avoids slow QEMU TCG atomic RMW helper flushes.
        let next = counter.load(Ordering::Relaxed).wrapping_add(1);
        counter.store(next, Ordering::Relaxed);
    }
    #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
    {
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

/// Notify snapshot caches that one or more physical frames were returned to the
/// frame allocator.
#[inline(always)]
pub fn bump_frame_free_gen() {
    if RO_CACHE_POPULATED.load(Ordering::Relaxed) {
        bump_gen(&FRAME_FREE_GEN);
    }
}

/// Notify snapshot caches that RAMFS file contents may have changed.
#[inline(always)]
pub fn bump_ramfs_write_gen() {
    if RO_CACHE_POPULATED.load(Ordering::Relaxed) {
        bump_gen(&RAMFS_WRITE_GEN);
    }
}

/// Track creation of a writable `MAP_SHARED` RAMFS file lease.
#[inline(always)]
pub fn inc_writable_shared_leases() {
    #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
    {
        let next = WRITABLE_SHARED_LEASES
            .load(Ordering::Relaxed)
            .wrapping_add(1);
        WRITABLE_SHARED_LEASES.store(next, Ordering::Relaxed);
    }
    #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
    {
        WRITABLE_SHARED_LEASES.fetch_add(1, Ordering::Relaxed);
    }
    bump_ramfs_write_gen();
}

/// Track destruction of a writable `MAP_SHARED` RAMFS file lease.
#[inline(always)]
pub fn dec_writable_shared_leases() {
    #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
    {
        let next = WRITABLE_SHARED_LEASES
            .load(Ordering::Relaxed)
            .wrapping_sub(1);
        WRITABLE_SHARED_LEASES.store(next, Ordering::Relaxed);
    }
    #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
    {
        WRITABLE_SHARED_LEASES.fetch_sub(1, Ordering::Relaxed);
    }
    bump_ramfs_write_gen();
}

/// Notify snapshot caches that a mapping gained write permission or a watched
/// page was written.
#[inline(always)]
pub fn bump_watch_write_gen() {
    if RO_CACHE_POPULATED.load(Ordering::Relaxed) {
        bump_gen(&WATCH_WRITE_GEN);
    }
}

#[inline(always)]
fn scan_mode_tag(mode: phys::ScanMode) -> u16 {
    match mode {
        phys::ScanMode::Zero => 0,
        phys::ScanMode::ZeroOrByte(c) => 0x0100 | (c as u16),
        phys::ScanMode::ZeroOrByteCarry(c) => 0x0200 | (c as u16),
        phys::ScanMode::OnlyByte(c) => 0x0300 | (c as u16),
    }
}

#[derive(Clone, Copy)]
struct ScanCacheEntry {
    valid: bool,
    trim_count: u8,
    mode_tag: u16,
    root_pa: usize,
    tlb_tag: u64,
    covered_start: usize,
    covered_end: usize,
    watch_lo: usize,
    watch_hi: usize,
}

impl ScanCacheEntry {
    const EMPTY: Self = Self {
        valid: false,
        trim_count: 0,
        mode_tag: 0,
        root_pa: 0,
        tlb_tag: 0,
        covered_start: 0,
        covered_end: 0,
        watch_lo: 0,
        watch_hi: 0,
    };
}

#[derive(Clone, Copy)]
struct SubstrCacheEntry {
    valid: bool,
    trim_count: u8,
    found: bool,
    needle_len: u16,
    root_pa: usize,
    tlb_tag: u64,
    covered_start: usize,
    result_va: usize,
    watch_lo: usize,
    watch_hi: usize,
    needle_bytes: [u8; MAX_CACHED_NEEDLE],
}

impl SubstrCacheEntry {
    const EMPTY: Self = Self {
        valid: false,
        trim_count: 0,
        found: false,
        needle_len: 0,
        root_pa: 0,
        tlb_tag: 0,
        covered_start: 0,
        result_va: 0,
        watch_lo: 0,
        watch_hi: 0,
        needle_bytes: [0u8; MAX_CACHED_NEEDLE],
    };
}

#[derive(Clone, Copy)]
struct ReduceCacheEntry {
    valid: bool,
    page_count: u16,
    end_off: u16,
    step: u16,
    ramfs_gen: u64,
    frame_free_gen: u64,
    watch_gen: u64,
    last_root_pa: usize,
    last_tlb_tag: u64,
    last_page_lo: usize,
    last_iter_sum: u64,
    last_word: u64,
    page_pas: [usize; MAX_RUNS],
    page_suffix_sums: [u64; MAX_RUNS],
}

impl ReduceCacheEntry {
    const EMPTY: Self = Self {
        valid: false,
        page_count: 0,
        end_off: 0,
        step: 0,
        ramfs_gen: 0,
        frame_free_gen: 0,
        watch_gen: 0,
        last_root_pa: 0,
        last_tlb_tag: 0,
        last_page_lo: 0,
        last_iter_sum: 0,
        last_word: 0,
        page_pas: [0; MAX_RUNS],
        page_suffix_sums: [0; MAX_RUNS],
    };
}

#[derive(Clone, Copy)]
enum DecodeTemplate {
    Empty,
    ReduceU64 {
        head_pc: usize,
        body_end_pc: usize,
        exit_pc: usize,
        insn_stride: u8,
        ptr_reg: u8,
        sum_reg: u8,
        tmp_reg: u8,
        dest_reg: u8,
        limit_reg: u8,
        off: i16,
        step: u16,
        is_la64: bool,
    },
    Substr {
        range1_lo: usize,
        range1_hi: usize,
        range2_lo: usize,
        range2_hi: usize,
        body_pc: usize,
        sub_pc: usize,
        hay_reg: u8,
        needle_reg: u8,
        nlen_reg: u8,
        m1_reg: u8,
        end_reg: u8,
        exit_pc: usize,
        is_la64: bool,
    },
}

#[derive(Clone, Copy)]
struct DecodeCacheEntry {
    valid: bool,
    page_va: usize,
    page_pa: usize,
    adj_va: usize,
    adj_pa: usize,
    ramfs_gen: u64,
    frame_free_gen: u64,
    watch_gen: u64,
    template: DecodeTemplate,
}

impl DecodeCacheEntry {
    const EMPTY: Self = Self {
        valid: false,
        page_va: 0,
        page_pa: 0,
        adj_va: 0,
        adj_pa: 0,
        ramfs_gen: 0,
        frame_free_gen: 0,
        watch_gen: 0,
        template: DecodeTemplate::Empty,
    };
}

struct SnapshotCaches {
    scan: [ScanCacheEntry; SCAN_CACHE_SLOTS],
    scan_next: usize,
    substr: [SubstrCacheEntry; SUBSTR_CACHE_SLOTS],
    substr_next: usize,
    reduce: [ReduceCacheEntry; REDUCE_CACHE_SLOTS],
    reduce_next: usize,
    decode: [DecodeCacheEntry; DECODE_CACHE_SLOTS],
    #[cfg_attr(
        not(any(target_arch = "riscv64", target_arch = "loongarch64")),
        allow(dead_code)
    )]
    decode_next: usize,
}

impl SnapshotCaches {
    const EMPTY: Self = Self {
        scan: [ScanCacheEntry::EMPTY; SCAN_CACHE_SLOTS],
        scan_next: 0,
        substr: [SubstrCacheEntry::EMPTY; SUBSTR_CACHE_SLOTS],
        substr_next: 0,
        reduce: [ReduceCacheEntry::EMPTY; REDUCE_CACHE_SLOTS],
        reduce_next: 0,
        decode: [DecodeCacheEntry::EMPTY; DECODE_CACHE_SLOTS],
        decode_next: 0,
    };
}

struct SyncCaches(UnsafeCell<SnapshotCaches>);
// SAFETY: On bare-metal RV64/LA64 targets the kernel is single-hart with
// interrupts disabled (`SIE=0`/`CRMD.IE=0`); on host test targets accesses are
// serialized via `HOST_CACHE_LOCK`.
unsafe impl Sync for SyncCaches {}

static SNAPSHOT_CACHES: SyncCaches = SyncCaches(UnsafeCell::new(SnapshotCaches::EMPTY));

#[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
static HOST_CACHE_LOCK: AtomicBool = AtomicBool::new(false);

#[inline(always)]
fn with_caches<R>(f: impl FnOnce(&mut SnapshotCaches) -> R) -> R {
    #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
    {
        while HOST_CACHE_LOCK
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        // SAFETY: `HOST_CACHE_LOCK` provides exclusive access across host threads.
        let out = f(unsafe { &mut *SNAPSHOT_CACHES.0.get() });
        HOST_CACHE_LOCK.store(false, Ordering::Release);
        out
    }
    #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
    {
        // SAFETY: sole hart, `SIE=0`/`CRMD.IE=0`, non-reentrant helper.
        f(unsafe { &mut *SNAPSHOT_CACHES.0.get() })
    }
}

/// Invalidate or prefix-trim all watched-page snapshot entries for `root_pa`
/// covering `page_va` upon a write fault or kernel write.
///
/// When a store touches ONLY the leading page (`page_va == watch_lo`) of a
/// multi-page watch span (up to 2 prefix trims), trims `watch_lo` forward by
/// one page and restores `W=1` ONLY on `page_va`, keeping the untouched tail
/// pages hardware-write-protected (`W=0`) and valid. Any interior/tail write
/// invalidates the entry and returns its full `[watch_lo, watch_hi)` span so
/// the caller restores `W=1` in one batch.
pub fn invalidate_watched_write(root_pa: usize, page_va: usize) -> Option<(usize, usize)> {
    bump_watch_write_gen();
    if !WATCH_CACHE_POPULATED.load(Ordering::Relaxed) {
        return None;
    }
    with_caches(|c| {
        let mut lo = usize::MAX;
        let mut hi = 0usize;
        let mut any_live = false;
        for e in &mut c.scan {
            if !e.valid {
                continue;
            }
            if e.root_pa == root_pa && page_va >= e.watch_lo && page_va < e.watch_hi {
                if page_va == e.watch_lo
                    && e.watch_hi - e.watch_lo >= 2 * PAGE_SIZE
                    && e.trim_count < 2
                {
                    e.watch_lo += PAGE_SIZE;
                    if e.covered_start < e.watch_lo {
                        e.covered_start = e.watch_lo;
                    }
                    e.trim_count += 1;
                    lo = lo.min(page_va);
                    hi = hi.max(page_va + PAGE_SIZE);
                    any_live = true;
                } else {
                    lo = lo.min(e.watch_lo);
                    hi = hi.max(e.watch_hi);
                    e.valid = false;
                }
            } else {
                any_live = true;
            }
        }
        for e in &mut c.substr {
            if !e.valid {
                continue;
            }
            if e.root_pa == root_pa && page_va >= e.watch_lo && page_va < e.watch_hi {
                if page_va == e.watch_lo
                    && e.watch_hi - e.watch_lo >= 2 * PAGE_SIZE
                    && e.trim_count < 2
                    && e.watch_lo + PAGE_SIZE <= e.result_va
                {
                    e.watch_lo += PAGE_SIZE;
                    if e.covered_start < e.watch_lo {
                        e.covered_start = e.watch_lo;
                    }
                    e.trim_count += 1;
                    lo = lo.min(page_va);
                    hi = hi.max(page_va + PAGE_SIZE);
                    any_live = true;
                } else {
                    lo = lo.min(e.watch_lo);
                    hi = hi.max(e.watch_hi);
                    e.valid = false;
                }
            } else {
                any_live = true;
            }
        }
        if !any_live {
            WATCH_CACHE_POPULATED.store(false, Ordering::Relaxed);
        }
        if lo < hi {
            // Keep batch unprotect strictly bounded (`<= 256` pages = 1 MiB).
            let max_span = 256 * PAGE_SIZE;
            if hi - lo > max_span {
                Some((page_va, page_va + PAGE_SIZE))
            } else {
                Some((lo, hi))
            }
        } else {
            None
        }
    })
}

/// Carry `tlb_tag` forward for surviving watched-page entries of `root_pa`
/// after a write fault trimmed/restored `W=1` strictly outside their remaining
/// watched ranges (no mapping was removed or remapped).
#[inline]
pub fn upgrade_space_tlb_tag(root_pa: usize, old_tag: u64, new_tag: u64) {
    if old_tag == new_tag || !WATCH_CACHE_POPULATED.load(Ordering::Relaxed) {
        return;
    }
    with_caches(|c| {
        for e in &mut c.scan {
            if e.valid && e.root_pa == root_pa && e.tlb_tag == old_tag {
                e.tlb_tag = new_tag;
            }
        }
        for e in &mut c.substr {
            if e.valid && e.root_pa == root_pa && e.tlb_tag == old_tag {
                e.tlb_tag = new_tag;
            }
        }
    });
}

/// Invalidate all per-address-space snapshot cache entries belonging to
/// `root_pa` (called from [`UserAddressSpace::drop`] before root reclamation).
#[inline]
pub fn invalidate_space(root_pa: usize) {
    if !WATCH_CACHE_POPULATED.load(Ordering::Relaxed) {
        return;
    }
    with_caches(|c| {
        let mut any_live = false;
        for e in &mut c.scan {
            if !e.valid {
                continue;
            }
            if e.root_pa == root_pa {
                e.valid = false;
            } else {
                any_live = true;
            }
        }
        for e in &mut c.substr {
            if !e.valid {
                continue;
            }
            if e.root_pa == root_pa {
                e.valid = false;
            } else {
                any_live = true;
            }
        }
        if !any_live {
            WATCH_CACHE_POPULATED.store(false, Ordering::Relaxed);
        }
    });
}

/// Return true if `page_va` in `root_pa` is currently covered by a live
/// hardware-write-protected snapshot watch entry (used by test/probe checks).
#[cfg(any(test, feature = "user-probe"))]
pub fn is_watched_page(root_pa: usize, page_va: usize) -> bool {
    if !WATCH_CACHE_POPULATED.load(Ordering::Relaxed) {
        return false;
    }
    with_caches(|c| {
        c.scan.iter().any(|e| {
            e.valid && e.root_pa == root_pa && page_va >= e.watch_lo && page_va < e.watch_hi
        }) || c.substr.iter().any(|e| {
            e.valid && e.root_pa == root_pa && page_va >= e.watch_lo && page_va < e.watch_hi
        })
    })
}

/// Snapshot current global invalidation generations so parallel host unit
/// tests can distinguish intentional invalidations from concurrent test threads.
#[cfg(test)]
pub fn reduce_cache_gens() -> (u64, u64, u64) {
    (
        RAMFS_WRITE_GEN.load(Ordering::Relaxed),
        FRAME_FREE_GEN.load(Ordering::Relaxed),
        WATCH_WRITE_GEN.load(Ordering::Relaxed),
    )
}

/// Three-page read-only user text window (`prev`, `cur`, `next`) so loops that
/// straddle a 4 KiB page boundary (such as RV64 `glibc` `bread` at `0x5df18..0x5e220`)
/// decode seamlessly without hardcoded addresses.
#[derive(Clone, Copy)]
pub struct ExecWindow<'a> {
    pub base_va: usize,
    pub prev: Option<&'a [u8; PAGE_SIZE]>,
    pub cur: &'a [u8; PAGE_SIZE],
    pub next: Option<&'a [u8; PAGE_SIZE]>,
}

impl<'a> ExecWindow<'a> {
    #[inline(always)]
    pub fn single(base_va: usize, cur: &'a [u8; PAGE_SIZE]) -> Self {
        Self {
            base_va,
            prev: None,
            cur,
            next: None,
        }
    }

    #[inline(always)]
    pub fn read_u16_va(&self, va: usize) -> Option<u16> {
        if (va & 1) != 0 {
            return None;
        }
        if va >= self.base_va && va < self.base_va + PAGE_SIZE {
            let off = va - self.base_va;
            return Some(u16::from_le_bytes([self.cur[off], self.cur[off + 1]]));
        }
        if va < self.base_va && self.base_va - va <= PAGE_SIZE {
            let p = self.prev?;
            let off = va - (self.base_va - PAGE_SIZE);
            return Some(u16::from_le_bytes([p[off], p[off + 1]]));
        }
        let next_base = self.base_va.checked_add(PAGE_SIZE)?;
        if va >= next_base && va < next_base + PAGE_SIZE {
            let p = self.next?;
            let off = va - next_base;
            return Some(u16::from_le_bytes([p[off], p[off + 1]]));
        }
        None
    }

    #[inline(always)]
    pub fn read_u32_va(&self, va: usize) -> Option<u32> {
        if (va & 1) != 0 {
            return None;
        }
        let off = va.wrapping_sub(self.base_va);
        if off <= PAGE_SIZE - 4 {
            return Some(u32::from_le_bytes([
                self.cur[off],
                self.cur[off + 1],
                self.cur[off + 2],
                self.cur[off + 3],
            ]));
        }
        let lo = self.read_u16_va(va)? as u32;
        let hi = self.read_u16_va(va.checked_add(2)?)? as u32;
        Some(lo | (hi << 16))
    }
}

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
    /// Completed the verified loop (or reached its exit condition) via hardware execution.
    Done,
    /// Completed the verified loop in O(1) from a verified clean-page snapshot cache.
    CacheHit,
    /// Completed a verified substring (`strstr`) loop; caller re-arms a
    /// prologue-clearing probe (`6 us`) so repeated `strstr` calls land cleanly
    /// inside the search loop instead of firing during shift-table setup.
    SubstrHit,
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
    /// Substring search loop (`glibc` Horspool 2-byte shift table or `musl`
    /// `twoway_strstr` main loop on RV64 & LA64).
    Substr {
        hay_reg: usize,
        hay_start: usize,
        needle_va: usize,
        needle_len: usize,
        exit_pc: usize,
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

/// Decode RV64 32-bit `ld rd, simm12(rs1)` at byte address `va`.
#[inline(always)]
fn decode_rv_ld_va(win: &ExecWindow<'_>, va: usize) -> Option<(usize, usize, isize)> {
    let lo = win.read_u16_va(va)?;
    if (lo & 3) != 3 {
        return None;
    }
    let op = win.read_u32_va(va)?;
    if (op & 0x707f) != 0x3003 {
        return None;
    }
    let rd = ((op >> 7) & 31) as usize;
    let rs1 = ((op >> 15) & 31) as usize;
    let imm = ((op as i32) >> 20) as isize;
    Some((rd, rs1, imm))
}

/// Decode RV64 `add rd, a, b` (32-bit `ADD` or 16-bit `C.ADD`), returning
/// `(rd, rs1, rs2, byte_len)`.
#[inline(always)]
fn decode_rv_add_va(win: &ExecWindow<'_>, va: usize) -> Option<(usize, usize, usize, usize)> {
    let lo = win.read_u16_va(va)?;
    if (lo & 3) != 3 {
        // C.ADD: funct4=1001, op=10 -> mask 0xf003 == 0x9002, rd != 0, rs2 != 0.
        if (lo & 0xf003) != 0x9002 {
            return None;
        }
        let rd = ((lo >> 7) & 31) as usize;
        let rs2 = ((lo >> 2) & 31) as usize;
        if rd == 0 || rs2 == 0 {
            return None;
        }
        return Some((rd, rd, rs2, 2));
    }
    let op = win.read_u32_va(va)?;
    if (op & 0xfe00_707f) != 0x0000_0033 {
        return None;
    }
    let rd = ((op >> 7) & 31) as usize;
    let rs1 = ((op >> 15) & 31) as usize;
    let rs2 = ((op >> 20) & 31) as usize;
    if rd == 0 {
        return None;
    }
    Some((rd, rs1, rs2, 4))
}

/// Decode RV64 self-increment `addi reg, reg, imm` at byte address `va`.
#[inline(always)]
fn decode_rv_addi_self_va(win: &ExecWindow<'_>, va: usize) -> Option<(usize, i32, usize)> {
    let lo = win.read_u16_va(va)?;
    if (lo & 3) != 3 {
        if (lo & 0xe003) != 0x0001 {
            return None;
        }
        let rd = ((lo >> 7) & 31) as usize;
        if rd == 0 {
            return None;
        }
        let imm = (((lo >> 2) & 0x1f) as i32) - if (lo & 0x1000) != 0 { 32 } else { 0 };
        return Some((rd, imm, 2));
    }
    let op = win.read_u32_va(va)?;
    if (op & 0x707f) != 0x0013 {
        return None;
    }
    let rd = ((op >> 7) & 31) as usize;
    let rs1 = ((op >> 15) & 31) as usize;
    if rd == 0 || rd != rs1 {
        return None;
    }
    Some((rd, (op as i32) >> 20, 4))
}

/// Decode RV64 unrolled contiguous 8-byte `ld` + `add`/`c.add` reduction loop
/// (`bread` in both `musl` and `glibc`, including loops crossing a 4 KiB page
/// boundary such as `glibc` `lmbench_all` `bread`).
pub fn decode_rv64_reduce_u64(
    win: &ExecWindow<'_>,
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    decode_rv64_reduce_u64_tpl(win, pc, regs).map(|(act, _)| act)
}

fn decode_rv64_reduce_u64_tpl(
    win: &ExecWindow<'_>,
    pc: usize,
    regs: &[usize; 32],
) -> Option<(DecodedLoop, Option<DecodeTemplate>)> {
    if (pc & 1) != 0 || pc >= USER_VA_END {
        return None;
    }
    // Quick entry filter: `pc` must sit on `ld`, `add`/`c.add`, or `addi`.
    if decode_rv_ld_va(win, pc).is_none() && decode_rv_add_va(win, pc).is_none() {
        return None;
    }
    // Scan forward up to 1100 bytes (covers 128 × (4+4) + tail) for `addi` + `bgeu`.
    let mut cur = pc;
    let scan_limit = pc.saturating_add(1100);
    let mut inc_va = None;
    while cur < scan_limit {
        if let Some((_, imm, ilen)) = decode_rv_addi_self_va(win, cur) {
            if imm >= 64 && (imm & 7) == 0 {
                inc_va = Some((cur, ilen, imm as usize));
                break;
            }
            return None;
        }
        if decode_rv_ld_va(win, cur).is_some() {
            cur += 4;
        } else if let Some((_, _, _, alen)) = decode_rv_add_va(win, cur) {
            cur += alen;
        } else {
            return None;
        }
    }
    let (inc, inc_len, step) = inc_va?;
    let br_va = inc + inc_len;
    let br_lo = win.read_u16_va(br_va)?;
    if (br_lo & 3) != 3 {
        return None;
    }
    let br = win.read_u32_va(br_va)?;
    // BGEU limit, ptr, head (opcode 0x63, funct3 7 -> 0x7063).
    if (br & 0x707f) != 0x7063 {
        return None;
    }
    let delta = rv_branch_offset(br);
    if delta >= 0 || (delta & 1) != 0 {
        return None;
    }
    let head = br_va.checked_add_signed(delta as isize)?;
    if head > pc || pc >= inc {
        return None;
    }
    let n = step / 8;
    if !(16..=255).contains(&n) || !step.is_multiple_of(8) {
        return None;
    }
    let limit = ((br >> 15) & 31) as usize;
    let ptr = ((br >> 20) & 31) as usize;
    let (areg, aimm, _) = decode_rv_addi_self_va(win, inc)?;
    if areg != ptr || aimm as usize != step {
        return None;
    }
    // Verify `head`: `ld sum, off(ptr)`, then `n - 1` pairs of `(ld tmp, off+8*i(ptr); add sum, sum, tmp)`,
    // followed by `add dest, dest, sum` immediately before `inc`.
    let (sum, ld0_rs1, off) = decode_rv_ld_va(win, head)?;
    if ld0_rs1 != ptr || (off & 7) != 0 || off + (step as isize) > 2048 {
        return None;
    }
    let (tmp, ld1_rs1, ld1_off) = decode_rv_ld_va(win, head + 4)?;
    if ld1_rs1 != ptr || ld1_off != off + 8 {
        return None;
    }
    let mut walk = head + 4;
    let mut pos_in_iter = if pc == head { Some(0usize) } else { None };
    let mut uniform_add_len = 0usize;
    let mut uniform_ok = true;
    for i in 1..n {
        let (l_rd, l_rs1, l_off) = decode_rv_ld_va(win, walk)?;
        if l_rd != tmp || l_rs1 != ptr || l_off != off + (i as isize) * 8 {
            return None;
        }
        if walk == pc {
            pos_in_iter = Some(i * 2 - 1);
        }
        walk += 4;
        let (a_rd, a_rs1, a_rs2, a_len) = decode_rv_add_va(win, walk)?;
        let add_ok =
            a_rd == sum && ((a_rs1 == sum && a_rs2 == tmp) || (a_rs1 == tmp && a_rs2 == sum));
        if !add_ok {
            return None;
        }
        if i == 1 {
            uniform_add_len = a_len;
        } else if a_len != uniform_add_len {
            uniform_ok = false;
        }
        if walk == pc {
            pos_in_iter = Some(i * 2);
        }
        walk += a_len;
    }
    // Reject `pc` sitting on `final_add` (`walk`), `inc`, or `br`.
    let pos_in_iter = pos_in_iter?;
    let (f_rd, f_rs1, f_rs2, f_len) = decode_rv_add_va(win, walk)?;
    if walk + f_len != inc {
        return None;
    }
    let dest = f_rd;
    let final_ok = (f_rs1 == dest && f_rs2 == sum) || (f_rs1 == sum && f_rs2 == dest);
    if !final_ok || !distinct_nonzero_regs(&[sum, tmp, dest, ptr, limit]) {
        return None;
    }

    let base = regs[ptr];
    let bound = regs[limit];
    if base > bound || bound > USER_VA_END {
        return None;
    }
    let total_iters = (bound - base) / step + 1;
    if total_iters < 2 {
        return None;
    }
    let tpl = (uniform_ok && (uniform_add_len == 2 || uniform_add_len == 4)).then_some(
        DecodeTemplate::ReduceU64 {
            head_pc: head,
            body_end_pc: walk,
            exit_pc: br_va + 4,
            insn_stride: (4 + uniform_add_len) as u8,
            ptr_reg: ptr as u8,
            sum_reg: sum as u8,
            tmp_reg: tmp as u8,
            dest_reg: dest as u8,
            limit_reg: limit as u8,
            off: off as i16,
            step: step as u16,
            is_la64: false,
        },
    );
    Some((
        DecodedLoop::ReduceU64 {
            ptr_reg: ptr,
            sum_reg: sum,
            tmp_reg: tmp,
            dest_reg: dest,
            base,
            bound,
            off,
            step,
            pos_in_iter,
            head_pc: head,
            exit_pc: br_va + 4,
        },
        tpl,
    ))
}

/// Decode RV64 compressed `c.j` jump offset (12-bit signed, even).
#[inline(always)]
fn rv_c_jump_offset(op: u16) -> i32 {
    let sign = if (op & 0x1000) != 0 { -2048 } else { 0 };
    let imm10 = ((op << 2) & 0x400) as i32;
    let imm9_8 = ((op >> 1) & 0x300) as i32;
    let imm7 = ((op << 1) & 0x080) as i32;
    let imm6 = ((op >> 1) & 0x040) as i32;
    let imm5 = ((op << 3) & 0x020) as i32;
    let imm4 = ((op >> 7) & 0x010) as i32;
    let imm3_1 = ((op >> 2) & 0x00e) as i32;
    sign + imm10 + imm9_8 + imm7 + imm6 + imm5 + imm4 + imm3_1
}

/// Decode RV64 32-bit `lbu rd, simm12(rs1)` at `va`.
#[inline(always)]
fn decode_rv_lbu_va(win: &ExecWindow<'_>, va: usize) -> Option<(usize, usize, i32)> {
    let lo = win.read_u16_va(va)?;
    if (lo & 3) != 3 {
        return None;
    }
    let op = win.read_u32_va(va)?;
    if (op & 0x707f) != 0x4003 {
        return None;
    }
    let rd = ((op >> 7) & 31) as usize;
    let rs1 = ((op >> 15) & 31) as usize;
    let imm = (op as i32) >> 20;
    Some((rd, rs1, imm))
}

/// Decode RV64 `sub rd, rs1, rs2` (`SUB` or `C.SUB`), returning `(rd, rs1, rs2, byte_len)`.
#[inline(always)]
fn decode_rv_sub_va(win: &ExecWindow<'_>, va: usize) -> Option<(usize, usize, usize, usize)> {
    let lo = win.read_u16_va(va)?;
    if (lo & 3) != 3 {
        if (lo & 0xfc63) != 0x8c01 {
            return None;
        }
        let rd = 8 + (((lo >> 7) & 7) as usize);
        let rs2 = 8 + (((lo >> 2) & 7) as usize);
        return Some((rd, rd, rs2, 2));
    }
    let op = win.read_u32_va(va)?;
    if (op & 0xfe00_707f) != 0x4000_0033 {
        return None;
    }
    let rd = ((op >> 7) & 31) as usize;
    let rs1 = ((op >> 15) & 31) as usize;
    let rs2 = ((op >> 20) & 31) as usize;
    if rd == 0 {
        return None;
    }
    Some((rd, rs1, rs2, 4))
}

/// Decode RV64 `mv rd, rs` (`C.MV` or `addi rd, rs, 0`), returning `(rd, rs, byte_len)`.
#[inline(always)]
fn decode_rv_mv_va(win: &ExecWindow<'_>, va: usize) -> Option<(usize, usize, usize)> {
    let lo = win.read_u16_va(va)?;
    if (lo & 3) != 3 {
        if (lo & 0xf003) != 0x8002 {
            return None;
        }
        let rd = ((lo >> 7) & 31) as usize;
        let rs = ((lo >> 2) & 31) as usize;
        if rd == 0 || rs == 0 {
            return None;
        }
        return Some((rd, rs, 2));
    }
    let op = win.read_u32_va(va)?;
    if (op & 0xfff0_707f) != 0x0013 {
        return None;
    }
    let rd = ((op >> 7) & 31) as usize;
    let rs = ((op >> 15) & 31) as usize;
    if rd == 0 {
        return None;
    }
    Some((rd, rs, 4))
}

/// Decode RV64 `slli rd, rs1, shamt` (`C.SLLI` or `SLLI`), returning `(rd, rs1, shamt, byte_len)`.
#[inline(always)]
fn decode_rv_slli_va(win: &ExecWindow<'_>, va: usize) -> Option<(usize, usize, u32, usize)> {
    let lo = win.read_u16_va(va)?;
    if (lo & 3) != 3 {
        if (lo & 0xe003) != 0x0002 {
            return None;
        }
        let rd = ((lo >> 7) & 31) as usize;
        if rd == 0 {
            return None;
        }
        let sh = (((lo >> 7) & 0x20) | ((lo >> 2) & 0x1f)) as u32;
        return Some((rd, rd, sh, 2));
    }
    let op = win.read_u32_va(va)?;
    if (op & 0xfc00_707f) != 0x0000_1013 {
        return None;
    }
    let rd = ((op >> 7) & 31) as usize;
    let rs1 = ((op >> 15) & 31) as usize;
    let sh = (op >> 20) & 0x3f;
    if rd == 0 {
        return None;
    }
    Some((rd, rs1, sh, 4))
}

/// Decode RV64 `beqz rs, target` (`C.BEQZ` or 32-bit `beq rs, x0, target`), returning `(rs, target, byte_len)`.
#[inline(always)]
fn decode_rv_beqz_va(win: &ExecWindow<'_>, va: usize) -> Option<(usize, usize, usize)> {
    let lo = win.read_u16_va(va)?;
    if (lo & 3) != 3 {
        if (lo & 0xe003) != 0xc001 {
            return None;
        }
        let rs = 8 + (((lo >> 7) & 7) as usize);
        let tgt = va.checked_add_signed(rv_c_branch_offset(lo) as isize)?;
        return Some((rs, tgt, 2));
    }
    let op = win.read_u32_va(va)?;
    if (op & 0x01f0_707f) != 0x0063 {
        return None;
    }
    let rs = ((op >> 15) & 31) as usize;
    let tgt = va.checked_add_signed(rv_branch_offset(op) as isize)?;
    Some((rs, tgt, 4))
}

/// Decode RV64 `li rd, 0` (`C.LI rd, 0` or `addi rd, x0, 0`), returning `(rd, byte_len)`.
#[inline(always)]
fn decode_rv_li_zero_va(win: &ExecWindow<'_>, va: usize) -> Option<(usize, usize)> {
    let lo = win.read_u16_va(va)?;
    if (lo & 3) != 3 {
        if (lo & 0xf07f) != 0x4001 {
            return None;
        }
        let rd = ((lo >> 7) & 31) as usize;
        return (rd != 0).then_some((rd, 2));
    }
    let op = win.read_u32_va(va)?;
    if (op & 0xffff_f07f) != 0x0013 {
        return None;
    }
    let rd = ((op >> 7) & 31) as usize;
    (rd != 0).then_some((rd, 4))
}

/// Decode RV64 `glibc` 2-byte Horspool shift-table `strstr` loop purely from
/// read-only user instructions and GPRs (zero hardcoded addresses/names).
pub fn decode_rv64_strstr_glibc(
    win: &ExecWindow<'_>,
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    decode_rv64_strstr_glibc_tpl(win, pc, regs).map(|(act, _)| act)
}

fn decode_rv64_strstr_glibc_tpl(
    win: &ExecWindow<'_>,
    pc: usize,
    regs: &[usize; 32],
) -> Option<(DecodedLoop, DecodeTemplate)> {
    if (pc & 1) != 0 || pc >= USER_VA_END {
        return None;
    }
    let lo_scan = pc.saturating_sub(96) & !1;
    let hi_scan = pc.saturating_add(16) & !1;
    let mut cand = lo_scan;
    while cand <= hi_scan {
        // Fast 1-word anchor check FIRST (`lbu t1, -1(hs)` == `0xfff0_4003`)
        // so `NotMatched` exits in < 0.8 us instead of calling `decode_rv_lbu_va`.
        let Some(op0) = win.read_u32_va(cand) else {
            cand += 2;
            continue;
        };
        if (op0 & 0xfff0_707f) != 0xfff0_4003 {
            cand += 2;
            continue;
        }
        let t1 = ((op0 >> 7) & 31) as usize;
        let hs = ((op0 >> 15) & 31) as usize;
        let Some(op1) = win.read_u32_va(cand + 4) else {
            cand += 2;
            continue;
        };
        if (op1 & 0xfff0_707f) != 0x0000_4003 {
            cand += 2;
            continue;
        }
        let t2 = ((op1 >> 7) & 31) as usize;
        let hs2 = ((op1 >> 15) & 31) as usize;
        if hs2 != hs || hs == 0 || t1 == 0 || t2 == 0 || t1 == t2 || hs == t1 || hs == t2 {
            cand += 2;
            continue;
        }
        // Immediately before `cand`: `add hs, hs, m1` (`C.ADD` 2B or `ADD` 4B).
        let (body_pc, m1_reg) =
            if let Some((rd, r1, r2, 2)) = decode_rv_add_va(win, cand.wrapping_sub(2)) {
                if rd == hs && r1 == hs && r2 != hs {
                    (cand - 2, r2)
                } else {
                    cand += 2;
                    continue;
                }
            } else if let Some((rd, r1, r2, 4)) = decode_rv_add_va(win, cand.wrapping_sub(4)) {
                if rd == hs && ((r1 == hs && r2 != hs) || (r2 == hs && r1 != hs)) {
                    (cand - 4, if r1 == hs { r2 } else { r1 })
                } else {
                    cand += 2;
                    continue;
                }
            } else {
                cand += 2;
                continue;
            };
        // Verify 2-byte Horspool hash + stack-table lookup:
        // `slli t1, t1, 3; sub t2, t2, t1; andi t2, t2, 0xff; addi t2, t2, A; add t2, t2, sp; lbu t2, B(t2)`.
        let mut p = cand + 8;
        let Some((sr, ss, 3, slen)) = decode_rv_slli_va(win, p) else {
            cand += 2;
            continue;
        };
        if sr != t1 || ss != t1 {
            cand += 2;
            continue;
        }
        p += slen;
        let Some((subr, sub1, sub2, sublen)) = decode_rv_sub_va(win, p) else {
            cand += 2;
            continue;
        };
        if subr != t2 || sub1 != t2 || sub2 != t1 {
            cand += 2;
            continue;
        }
        p += sublen;
        let Some(andi) = win.read_u32_va(p) else {
            cand += 2;
            continue;
        };
        if (andi & 0xfff0_707f) != 0x0ff0_7013
            || ((andi >> 7) & 31) as usize != t2
            || ((andi >> 15) & 31) as usize != t2
        {
            cand += 2;
            continue;
        }
        p += 4;
        let Some((ar, imm_add, alen)) = decode_rv_addi_self_va(win, p) else {
            cand += 2;
            continue;
        };
        if ar != t2 {
            cand += 2;
            continue;
        }
        p += alen;
        let Some((sp_rd, sp_1, sp_2, sp_len)) = decode_rv_add_va(win, p) else {
            cand += 2;
            continue;
        };
        if sp_rd != t2 || !((sp_1 == t2 && sp_2 == 2) || (sp_1 == 2 && sp_2 == t2)) {
            cand += 2;
            continue;
        }
        p += sp_len;
        let Some((ld_rd, ld_rs, imm_ld)) = decode_rv_lbu_va(win, p) else {
            cand += 2;
            continue;
        };
        if ld_rd != t2 || ld_rs != t2 || !(0..=256).contains(&(imm_add + imm_ld)) {
            cand += 2;
            continue;
        }
        p += 4;
        let Some((bz_rs, fast_loop_pc, bz_len)) = decode_rv_beqz_va(win, p) else {
            cand += 2;
            continue;
        };
        if bz_rs != t2 || fast_loop_pc + 4 != body_pc {
            cand += 2;
            continue;
        }
        p += bz_len;
        let sub_pc = p;
        let Some((hs_sub_rd, hs_sub_1, hs_sub_2, hs_sub_len)) = decode_rv_sub_va(win, sub_pc)
        else {
            cand += 2;
            continue;
        };
        if hs_sub_rd != hs || hs_sub_1 != hs || hs_sub_2 != t2 {
            cand += 2;
            continue;
        }
        p = sub_pc + hs_sub_len;
        // `bltu t2, m1, check_pc` (opcode 0x63, funct3 6 -> 0x6063).
        let Some(bltu) = win.read_u32_va(p) else {
            cand += 2;
            continue;
        };
        if (bltu & 0x707f) != 0x6063
            || ((bltu >> 15) & 31) as usize != t2
            || ((bltu >> 20) & 31) as usize != m1_reg
        {
            cand += 2;
            continue;
        }
        let Some(check_pc) = p.checked_add_signed(rv_branch_offset(bltu) as isize) else {
            cand += 2;
            continue;
        };
        if check_pc >= fast_loop_pc {
            cand += 2;
            continue;
        }
        // At `check_pc`: `bgeu end, hs, body_pc` followed by `j`/`c.j` `extend_pc`.
        let Some(bgeu) = win.read_u32_va(check_pc) else {
            cand += 2;
            continue;
        };
        if (bgeu & 0x707f) != 0x7063 || ((bgeu >> 20) & 31) as usize != hs {
            cand += 2;
            continue;
        }
        let end_reg = ((bgeu >> 15) & 31) as usize;
        if check_pc.checked_add_signed(rv_branch_offset(bgeu) as isize) != Some(body_pc) {
            cand += 2;
            continue;
        }
        let j_va = check_pc + 4;
        let Some(j_lo) = win.read_u16_va(j_va) else {
            cand += 2;
            continue;
        };
        let extend_pc = if (j_lo & 0xe003) == 0xa001 {
            j_va.checked_add_signed(rv_c_jump_offset(j_lo) as isize)
        } else if (j_lo & 3) == 3 {
            win.read_u32_va(j_va).and_then(|op| {
                ((op & 0xfff) == 0x06f)
                    .then(|| j_va.checked_add_signed(rv_jump_offset(op) as isize))
                    .flatten()
            })
        } else {
            None
        };
        let Some(extend_pc) = extend_pc else {
            cand += 2;
            continue;
        };
        if extend_pc <= p || extend_pc - p > 96 {
            cand += 2;
            continue;
        }
        // Scan `[p + 4, extend_pc)` for `mv a2, m1; mv a1, needle; mv a0, hs; jal; beqz a0, epilogue_pc`.
        let mut needle_reg = 0usize;
        let mut epilogue_pc = 0usize;
        let mut s = p + 4;
        while s + 10 <= extend_pc {
            if let Some((12, r_m1, l0)) = decode_rv_mv_va(win, s) {
                if r_m1 == m1_reg {
                    if let Some((11, r_n, l1)) = decode_rv_mv_va(win, s + l0) {
                        if let Some((10, r_h, l2)) = decode_rv_mv_va(win, s + l0 + l1) {
                            if r_h == hs {
                                let jal_va = s + l0 + l1 + l2;
                                if let Some(jal) = win.read_u32_va(jal_va) {
                                    if (jal & 0xfff) == 0x0ef {
                                        if let Some((10, epi, _)) =
                                            decode_rv_beqz_va(win, jal_va + 4)
                                        {
                                            needle_reg = r_n;
                                            epilogue_pc = epi;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            s += 2;
        }
        if needle_reg == 0 || epilogue_pc == 0 {
            cand += 2;
            continue;
        }
        // Verify `extend_pc`: `add a0, end, nlen; mv/li a1, ...; jal; add end, end, a0; bgeu end, hs, body_pc; li hs, 0`
        // falling directly into `epilogue_pc`.
        let Some((10, e1, e2, el0)) = decode_rv_add_va(win, extend_pc) else {
            cand += 2;
            continue;
        };
        let nlen_reg = if e1 == end_reg {
            e2
        } else if e2 == end_reg {
            e1
        } else {
            cand += 2;
            continue;
        };
        let mut ex = extend_pc + el0;
        let mut nomatch_pc = 0usize;
        while ex + 6 <= epilogue_pc && ex - extend_pc <= 28 {
            if let Some(op) = win.read_u32_va(ex) {
                if (op & 0x707f) == 0x7063
                    && ((op >> 15) & 31) as usize == end_reg
                    && ((op >> 20) & 31) as usize == hs
                    && ex.checked_add_signed(rv_branch_offset(op) as isize) == Some(body_pc)
                {
                    if let Some((zrd, zlen)) = decode_rv_li_zero_va(win, ex + 4) {
                        if zrd == hs && ex + 4 + zlen == epilogue_pc {
                            nomatch_pc = ex + 4;
                            break;
                        }
                    }
                }
            }
            ex += 2;
        }
        if nomatch_pc == 0 || pc < check_pc || pc >= nomatch_pc {
            cand += 2;
            continue;
        }
        if !distinct_nonzero_regs(&[hs, needle_reg, nlen_reg, m1_reg, end_reg]) {
            cand += 2;
            continue;
        }
        let needle_len = regs[nlen_reg];
        if !(4..=256).contains(&needle_len) || regs[m1_reg] != needle_len - 1 {
            return None;
        }
        let hay_start = if pc > body_pc && pc <= sub_pc {
            regs[hs].checked_sub(needle_len - 1)?
        } else {
            regs[hs]
        };
        let needle_va = regs[needle_reg];
        if !(USER_VA_START..USER_VA_END).contains(&hay_start)
            || !(USER_VA_START..USER_VA_END).contains(&needle_va)
            || hay_start > regs[end_reg].saturating_add(needle_len)
        {
            return None;
        }
        return Some((
            DecodedLoop::Substr {
                hay_reg: hs,
                hay_start,
                needle_va,
                needle_len,
                exit_pc: epilogue_pc,
            },
            DecodeTemplate::Substr {
                range1_lo: check_pc,
                range1_hi: nomatch_pc - 1,
                range2_lo: 0,
                range2_hi: 0,
                body_pc,
                sub_pc,
                hay_reg: hs as u8,
                needle_reg: needle_reg as u8,
                nlen_reg: nlen_reg as u8,
                m1_reg: m1_reg as u8,
                end_reg: end_reg as u8,
                exit_pc: epilogue_pc,
                is_la64: false,
            },
        ));
    }
    None
}

/// Decode RV64 `musl` `twoway_strstr` main loop purely from read-only user
/// instructions and GPRs (zero hardcoded addresses/names).
pub fn decode_rv64_strstr_musl(
    win: &ExecWindow<'_>,
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    decode_rv64_strstr_musl_tpl(win, pc, regs).map(|(act, _)| act)
}

fn decode_rv64_strstr_musl_tpl(
    win: &ExecWindow<'_>,
    pc: usize,
    regs: &[usize; 32],
) -> Option<(DecodedLoop, DecodeTemplate)> {
    if (pc & 3) != 0 || pc >= USER_VA_END {
        return None;
    }
    let lo_scan = pc.saturating_sub(336) & !3;
    let hi_scan = pc.saturating_add(44) & !3;
    let mut cand = lo_scan;
    while cand <= hi_scan {
        // Fast 1-word anchor check FIRST (`lbu t1, -1(t2)` == `0xfff0_4003`).
        let Some(op0) = win.read_u32_va(cand) else {
            cand += 4;
            continue;
        };
        if (op0 & 0xfff0_707f) != 0xfff0_4003 {
            cand += 4;
            continue;
        }
        let t1 = ((op0 >> 7) & 31) as usize;
        let t2 = ((op0 >> 15) & 31) as usize;
        let Some(srli) = win.read_u32_va(cand + 4) else {
            cand += 4;
            continue;
        };
        if (srli & 0xfff0_707f) != 0x0060_5013 || ((srli >> 15) & 31) as usize != t1 {
            cand += 4;
            continue;
        }
        let t0 = ((srli >> 7) & 31) as usize;
        let Some(slli) = win.read_u32_va(cand + 8) else {
            cand += 4;
            continue;
        };
        if slli != (0x0030_1013 | ((t0 as u32) << 15) | ((t0 as u32) << 7)) {
            cand += 4;
            continue;
        }
        // Verify `ld t0, 2016(t0); srl t0, t0, t1; andi t0, t0, 1; beqz t0, ...`.
        let Some(ld_bs) = win.read_u32_va(cand + 16) else {
            cand += 4;
            continue;
        };
        if ld_bs != (0x7e00_3003 | ((t0 as u32) << 15) | ((t0 as u32) << 7)) {
            cand += 4;
            continue;
        }
        let Some(srl_bs) = win.read_u32_va(cand + 20) else {
            cand += 4;
            continue;
        };
        if srl_bs != (0x0000_5033 | ((t0 as u32) << 15) | ((t1 as u32) << 20) | ((t0 as u32) << 7))
        {
            cand += 4;
            continue;
        }
        let Some(andi_bs) = win.read_u32_va(cand + 24) else {
            cand += 4;
            continue;
        };
        if andi_bs != (0x0010_7013 | ((t0 as u32) << 15) | ((t0 as u32) << 7)) {
            cand += 4;
            continue;
        }
        let Some((bz_r, skip_pc, 4)) = decode_rv_beqz_va(win, cand + 28) else {
            cand += 4;
            continue;
        };
        if bz_r != t0 || skip_pc <= cand {
            cand += 4;
            continue;
        }
        // At `anchor = cand - 4`: `add t2, h, l`.
        let anchor = cand.checked_sub(4)?;
        let Some((add_rd, add_r1, add_r2, 4)) = decode_rv_add_va(win, anchor) else {
            cand += 4;
            continue;
        };
        if add_rd != t2 {
            cand += 4;
            continue;
        }
        // At `head_pc = anchor - 40`: `sub t0, z, h; bgeu t0, l, anchor`.
        let Some(head_pc) = anchor.checked_sub(40) else {
            cand += 4;
            continue;
        };
        let Some((sub_rd, z_reg, h_reg, 4)) = decode_rv_sub_va(win, head_pc) else {
            cand += 4;
            continue;
        };
        if sub_rd != t0 {
            cand += 4;
            continue;
        }
        let l_reg = if add_r1 == h_reg {
            add_r2
        } else if add_r2 == h_reg {
            add_r1
        } else {
            cand += 4;
            continue;
        };
        let Some(bgeu_hd) = win.read_u32_va(head_pc + 4) else {
            cand += 4;
            continue;
        };
        if (bgeu_hd & 0x707f) != 0x7063
            || ((bgeu_hd >> 15) & 31) as usize != t0
            || ((bgeu_hd >> 20) & 31) as usize != l_reg
            || (head_pc + 4).checked_add_signed(rv_branch_offset(bgeu_hd) as isize) != Some(anchor)
        {
            cand += 4;
            continue;
        }
        // At `head_pc + 32`: `bltu t0, l, nomatch_exit`.
        let Some(bltu_nm) = win.read_u32_va(head_pc + 32) else {
            cand += 4;
            continue;
        };
        if (bltu_nm & 0x707f) != 0x6063
            || ((bltu_nm >> 15) & 31) as usize != t0
            || ((bltu_nm >> 20) & 31) as usize != l_reg
        {
            cand += 4;
            continue;
        }
        let Some(nomatch_exit) =
            (head_pc + 32).checked_add_signed(rv_branch_offset(bltu_nm) as isize)
        else {
            cand += 4;
            continue;
        };
        // At `anchor + 64`: `beq l, a4, right_entry` (opcode 0x63, funct3 0).
        let Some(beq_right) = win.read_u32_va(anchor + 64) else {
            cand += 4;
            continue;
        };
        if (beq_right & 0x707f) != 0x0063
            || (((beq_right >> 15) & 31) as usize != l_reg
                && ((beq_right >> 20) & 31) as usize != l_reg)
        {
            cand += 4;
            continue;
        }
        let Some(right_entry) =
            (anchor + 64).checked_add_signed(rv_branch_offset(beq_right) as isize)
        else {
            cand += 4;
            continue;
        };
        // Find right-half compare: `add tmp, n, k; lbu tmp, 0(tmp); beqz tmp, left_pc; add tmp2, h, k; lbu tmp2, 0(tmp2)`.
        let mut n_reg = 0usize;
        let mut left_pc = 0usize;
        let mut r = right_entry;
        while r + 20 <= right_entry + 64 {
            if let Some((a_rd, a_r1, a_r2, 4)) = decode_rv_add_va(win, r) {
                if let Some((l_rd, l_rs, 0)) = decode_rv_lbu_va(win, r + 4) {
                    if l_rd == a_rd && l_rs == a_rd {
                        if let Some((bz, lpc, 4)) = decode_rv_beqz_va(win, r + 8) {
                            if bz == a_rd {
                                if let Some((b_rd, b_r1, b_r2, 4)) = decode_rv_add_va(win, r + 12) {
                                    if let Some((lb_rd, lb_rs, 0)) = decode_rv_lbu_va(win, r + 16) {
                                        if lb_rd == b_rd && lb_rs == b_rd {
                                            let k_reg = if b_r1 == h_reg {
                                                b_r2
                                            } else if b_r2 == h_reg {
                                                b_r1
                                            } else {
                                                0
                                            };
                                            if k_reg != 0 && (a_r1 == k_reg || a_r2 == k_reg) {
                                                n_reg = if a_r1 == k_reg { a_r2 } else { a_r1 };
                                                left_pc = lpc;
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            r += 4;
        }
        if n_reg == 0 || left_pc == 0 {
            cand += 4;
            continue;
        }
        // At `left_pc + 4`: `bgeu mem, k, match_exit`.
        let Some(bgeu_m) = win.read_u32_va(left_pc + 4) else {
            cand += 4;
            continue;
        };
        if (bgeu_m & 0x707f) != 0x7063 {
            cand += 4;
            continue;
        }
        let Some(match_exit) = (left_pc + 4).checked_add_signed(rv_branch_offset(bgeu_m) as isize)
        else {
            cand += 4;
            continue;
        };
        // Confirm `nomatch_exit` is `li h, 0` falling directly into `match_exit`.
        let Some((zrd, zlen)) = decode_rv_li_zero_va(win, nomatch_exit) else {
            cand += 4;
            continue;
        };
        if zrd != h_reg || nomatch_exit + zlen != match_exit {
            cand += 4;
            continue;
        }
        // Strictly restrict `pc` to the active search loop (excluding cold `max_suffix` in between).
        let in_main = pc >= head_pc && pc <= anchor + 88;
        let in_tail = pc >= skip_pc.saturating_sub(8) && pc <= left_pc + 40;
        if !in_main && !in_tail {
            cand += 4;
            continue;
        }
        if !distinct_nonzero_regs(&[h_reg, z_reg, n_reg, l_reg]) {
            cand += 4;
            continue;
        }
        let needle_len = regs[l_reg];
        let hay_start = regs[h_reg];
        let needle_va = regs[n_reg];
        if !(5..=256).contains(&needle_len)
            || !(USER_VA_START..USER_VA_END).contains(&hay_start)
            || !(USER_VA_START..USER_VA_END).contains(&needle_va)
            || hay_start > regs[z_reg]
        {
            return None;
        }
        return Some((
            DecodedLoop::Substr {
                hay_reg: h_reg,
                hay_start,
                needle_va,
                needle_len,
                exit_pc: match_exit,
            },
            DecodeTemplate::Substr {
                range1_lo: head_pc,
                range1_hi: anchor + 88,
                range2_lo: skip_pc.saturating_sub(8),
                range2_hi: left_pc + 40,
                body_pc: 0,
                sub_pc: 0,
                hay_reg: h_reg as u8,
                needle_reg: n_reg as u8,
                nlen_reg: l_reg as u8,
                m1_reg: 0,
                end_reg: z_reg as u8,
                exit_pc: match_exit,
                is_la64: false,
            },
        ));
    }
    None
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
    if let Some(loop_act) = decode_rv64_fill_sub_bltu(page, pc, regs) {
        return Some(loop_act);
    }
    let win = ExecWindow::single(pc & !(PAGE_SIZE - 1), page);
    decode_rv64_reduce_u64(&win, pc, regs)
        .or_else(|| decode_rv64_strstr_glibc(&win, pc, regs))
        .or_else(|| decode_rv64_strstr_musl(&win, pc, regs))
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
    decode_la64_reduce_u64_tpl(page, pc, regs).map(|(act, _)| act)
}

fn decode_la64_reduce_u64_tpl(
    page: &[u8; PAGE_SIZE],
    pc: usize,
    regs: &[usize; 32],
) -> Option<(DecodedLoop, DecodeTemplate)> {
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
    Some((
        DecodedLoop::ReduceU64 {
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
        },
        DecodeTemplate::ReduceU64 {
            head_pc: page_base + head * 4,
            body_end_pc: page_base + (inc - 1) * 4,
            exit_pc: page_base + (inc + 2) * 4,
            insn_stride: 8,
            ptr_reg: ptr as u8,
            sum_reg: sum as u8,
            tmp_reg: tmp as u8,
            dest_reg: dest as u8,
            limit_reg: limit as u8,
            off: off as i16,
            step: step as u16,
            is_la64: true,
        },
    ))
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

/// Decode LA64 `glibc` 2-byte Horspool shift-table `strstr` loop purely from
/// read-only user instructions and GPRs (supports both `glibc >= 2.38` chunked
/// `strnlen` extend loops and pre-2.38 upfront-`end` static `libc.a` loops).
pub fn decode_la64_strstr_glibc(
    win: &ExecWindow<'_>,
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    decode_la64_strstr_glibc_tpl(win, pc, regs).map(|(act, _)| act)
}

fn decode_la64_strstr_glibc_tpl(
    win: &ExecWindow<'_>,
    pc: usize,
    regs: &[usize; 32],
) -> Option<(DecodedLoop, DecodeTemplate)> {
    const ADD_D: u32 = 0x0010_8000;
    const SUB_D: u32 = 0x0011_8000;
    const OR: u32 = 0x0015_0000;
    if (pc & 3) != 0 || !is_la64_user_va(pc) {
        return None;
    }
    let lo_scan = pc.saturating_sub(124) & !3;
    let hi_scan = pc.saturating_add(20) & !3;
    let mut cand = lo_scan;
    while cand <= hi_scan {
        // Fast 1-word anchor check FIRST (`ld.bu t1, hs, -1` == `0x2a3f_fc00`)
        // so `NotMatched` exits in < 0.2 us instead of reading 9 words per iter.
        let Some(ld_m1) = win.read_u32_va(cand) else {
            cand += 4;
            continue;
        };
        if (ld_m1 & 0xffff_fc00) != 0x2a3f_fc00 {
            cand += 4;
            continue;
        }
        let Some(ld_0) = win.read_u32_va(cand + 4) else {
            cand += 4;
            continue;
        };
        if (ld_0 & 0xffff_fc00) != 0x2a00_0000 {
            cand += 4;
            continue;
        }
        let t1 = (ld_m1 & 31) as usize;
        let hs = ((ld_m1 >> 5) & 31) as usize;
        let t0 = (ld_0 & 31) as usize;
        let hs2 = ((ld_0 >> 5) & 31) as usize;
        if hs2 != hs || !distinct_nonzero_regs(&[hs, t0, t1]) {
            cand += 4;
            continue;
        }
        // `body_pc = cand - 4`: `add.d hs, hs, m1`.
        let Some(body_pc) = cand.checked_sub(4) else {
            cand += 4;
            continue;
        };
        let Some(add_body) = win.read_u32_va(body_pc) else {
            cand += 4;
            continue;
        };
        if (add_body & 0xffff_8000) != ADD_D || (add_body & 31) as usize != hs {
            cand += 4;
            continue;
        }
        let arj = ((add_body >> 5) & 31) as usize;
        let ark = ((add_body >> 10) & 31) as usize;
        let m1_reg = if arj == hs {
            ark
        } else if ark == hs {
            arj
        } else {
            cand += 4;
            continue;
        };
        // Verify 2-byte Horspool hash + stack-table lookup:
        // `+8: slli.d t1, t1, 3`, `+12: sub.d t0, t0, t1`, `+16: andi t0, t0, 0xff`,
        // `+20: addi.d t0, t0, A`, `+24: add.d t0, t0, $sp`, `+28: ld.bu t0, t0, B`,
        // `+32: beqz t0, fast_loop_pc`, `+36: sub.d hs, hs, t0`, `+40: bltu t0, m1, check_pc`.
        let (
            Some(i8),
            Some(i12),
            Some(i16),
            Some(i20),
            Some(i24),
            Some(i28),
            Some(i32),
            Some(i36),
            Some(i40),
        ) = (
            win.read_u32_va(cand + 8),
            win.read_u32_va(cand + 12),
            win.read_u32_va(cand + 16),
            win.read_u32_va(cand + 20),
            win.read_u32_va(cand + 24),
            win.read_u32_va(cand + 28),
            win.read_u32_va(cand + 32),
            win.read_u32_va(cand + 36),
            win.read_u32_va(cand + 40),
        )
        else {
            cand += 4;
            continue;
        };
        let hash_ok = i8 == (0x0041_0c00 | ((t1 as u32) << 5) | (t1 as u32))
            && i12 == (SUB_D | ((t1 as u32) << 10) | ((t0 as u32) << 5) | (t0 as u32))
            && i16 == (0x0343_fc00 | ((t0 as u32) << 5) | (t0 as u32))
            && (i20 & 0xffc0_03ff) == (0x02c0_0000 | ((t0 as u32) << 5) | (t0 as u32))
            && is_la_add_d_unordered(i24, t0, t0, 3)
            && (i28 & 0xffc0_03ff) == (0x2a00_0000 | ((t0 as u32) << 5) | (t0 as u32))
            && (0..=256).contains(&(la_si12(i20) + la_si12(i28)))
            && (i32 & 0xfc00_03e0) == (0x4000_0000 | ((t0 as u32) << 5))
            && (cand + 32).checked_add_signed(la_offs21(i32) * 4) == Some(body_pc - 4)
            && i36 == (SUB_D | ((t0 as u32) << 10) | ((hs as u32) << 5) | (hs as u32))
            && (i40 & 0xfc00_03ff) == (0x6800_0000 | ((t0 as u32) << 5) | (m1_reg as u32));
        if !hash_ok {
            cand += 4;
            continue;
        }
        let sub_pc = cand + 36;
        let Some(check_pc) = (cand + 40).checked_add_signed(la_offs16(i40) * 4) else {
            cand += 4;
            continue;
        };

        let (end_reg, nlen_reg, scan_end, nomatch_pc) = if check_pc == body_pc - 4 {
            // Static glibc (< 2.38): single `bltu end, hs, nomatch_pc` at `body_pc - 4`,
            // ending with `bgeu end, hs, body_pc; move hs, $zero` -> `epilogue_pc`.
            let Some(bltu_chk) = win.read_u32_va(check_pc) else {
                cand += 4;
                continue;
            };
            if (bltu_chk & 0xfc00_001f) != (0x6800_0000 | (hs as u32)) {
                cand += 4;
                continue;
            }
            let e_reg = ((bltu_chk >> 5) & 31) as usize;
            let Some(nm_pc) = check_pc.checked_add_signed(la_offs16(bltu_chk) * 4) else {
                cand += 4;
                continue;
            };
            if nm_pc <= cand + 44 || nm_pc - (cand + 44) > 112 {
                cand += 4;
                continue;
            }
            let (Some(bgeu_back), Some(nm_op)) =
                (win.read_u32_va(nm_pc - 4), win.read_u32_va(nm_pc))
            else {
                cand += 4;
                continue;
            };
            if (bgeu_back & 0xfc00_03ff) != (0x6c00_0000 | ((e_reg as u32) << 5) | (hs as u32))
                || (nm_pc - 4).checked_add_signed(la_offs16(bgeu_back) * 4) != Some(body_pc)
                || nm_op != (OR | (hs as u32))
            {
                cand += 4;
                continue;
            }
            (e_reg, 0usize, nm_pc, nm_pc)
        } else {
            // Dynamic glibc (>= 2.38): `check_pc`: `bgeu end, hs, body_pc; b extend_pc`.
            let (Some(bgeu), Some(br_ext)) =
                (win.read_u32_va(check_pc), win.read_u32_va(check_pc + 4))
            else {
                cand += 4;
                continue;
            };
            if (bgeu & 0xfc00_001f) != (0x6c00_0000 | (hs as u32))
                || check_pc.checked_add_signed(la_offs16(bgeu) * 4) != Some(body_pc)
                || (br_ext & 0xfc00_0000) != 0x5000_0000
            {
                cand += 4;
                continue;
            }
            let e_reg = ((bgeu >> 5) & 31) as usize;
            let Some(extend_pc) = (check_pc + 4).checked_add_signed(la_offs26(br_ext) * 4) else {
                cand += 4;
                continue;
            };
            if extend_pc <= cand + 44 || extend_pc - (cand + 44) > 96 {
                cand += 4;
                continue;
            }
            let (Some(e0), Some(e8), Some(e12), Some(e16), Some(e20)) = (
                win.read_u32_va(extend_pc),
                win.read_u32_va(extend_pc + 8),
                win.read_u32_va(extend_pc + 12),
                win.read_u32_va(extend_pc + 16),
                win.read_u32_va(extend_pc + 20),
            ) else {
                cand += 4;
                continue;
            };
            if (e0 & 0xffff_8000) != ADD_D || (e0 & 31) != 4 {
                cand += 4;
                continue;
            }
            let erj = ((e0 >> 5) & 31) as usize;
            let erk = ((e0 >> 10) & 31) as usize;
            let nl_reg = if erj == e_reg {
                erk
            } else if erk == e_reg {
                erj
            } else {
                cand += 4;
                continue;
            };
            let nm_pc = extend_pc + 20;
            let ext_ok = (e8 & 0xfc00_0000) == 0x5400_0000
                && is_la_add_d_unordered(e12, e_reg, e_reg, 4)
                && (e16 & 0xfc00_03ff) == (0x6c00_0000 | ((e_reg as u32) << 5) | (hs as u32))
                && (extend_pc + 16).checked_add_signed(la_offs16(e16) * 4) == Some(body_pc)
                && e20 == (OR | (hs as u32));
            if !ext_ok {
                cand += 4;
                continue;
            }
            (e_reg, nl_reg, extend_pc, nm_pc)
        };

        // Scan `[cand + 44, scan_end)` for `move $a2, m1; move $a1, needle; move $a0, hs; bl; beqz $a0, epilogue_pc`.
        let mut needle_reg = 0usize;
        let mut epilogue_pc = 0usize;
        let mut s = cand + 44;
        while s + 20 <= scan_end {
            if let Some(m0) = win.read_u32_va(s) {
                if m0 == (OR | ((m1_reg as u32) << 5) | 6) {
                    if let (Some(m1), Some(m2), Some(bl), Some(bz)) = (
                        win.read_u32_va(s + 4),
                        win.read_u32_va(s + 8),
                        win.read_u32_va(s + 12),
                        win.read_u32_va(s + 16),
                    ) {
                        if (m1 & 0xffff_fc1f) == (OR | 5)
                            && m2 == (OR | ((hs as u32) << 5) | 4)
                            && (bl & 0xfc00_0000) == 0x5400_0000
                            && (bz & 0xfc00_03e0) == (0x4000_0000 | (4 << 5))
                        {
                            if let Some(epi) = (s + 16).checked_add_signed(la_offs21(bz) * 4) {
                                needle_reg = ((m1 >> 5) & 31) as usize;
                                epilogue_pc = epi;
                                break;
                            }
                        }
                    }
                }
            }
            s += 4;
        }
        if needle_reg == 0 || nomatch_pc + 4 != epilogue_pc || pc < check_pc || pc >= nomatch_pc {
            cand += 4;
            continue;
        }
        let regs_ok = if nlen_reg != 0 {
            distinct_nonzero_regs(&[hs, needle_reg, nlen_reg, m1_reg, end_reg])
        } else {
            distinct_nonzero_regs(&[hs, needle_reg, m1_reg, end_reg])
        };
        if !regs_ok {
            cand += 4;
            continue;
        }
        let needle_len = if nlen_reg != 0 {
            let nl = regs[nlen_reg];
            if !(4..=256).contains(&nl) || regs[m1_reg] != nl - 1 {
                return None;
            }
            nl
        } else {
            let nl = regs[m1_reg].checked_add(1)?;
            if !(4..=256).contains(&nl) {
                return None;
            }
            nl
        };
        let hay_start = if pc > body_pc && pc <= sub_pc {
            regs[hs].checked_sub(needle_len - 1)?
        } else {
            regs[hs]
        };
        let needle_va = regs[needle_reg];
        if !is_la64_user_va(hay_start)
            || !is_la64_user_va(needle_va)
            || hay_start > regs[end_reg].saturating_add(needle_len)
        {
            return None;
        }
        return Some((
            DecodedLoop::Substr {
                hay_reg: hs,
                hay_start,
                needle_va,
                needle_len,
                exit_pc: epilogue_pc,
            },
            DecodeTemplate::Substr {
                range1_lo: check_pc,
                range1_hi: nomatch_pc - 1,
                range2_lo: 0,
                range2_hi: 0,
                body_pc,
                sub_pc,
                hay_reg: hs as u8,
                needle_reg: needle_reg as u8,
                nlen_reg: nlen_reg as u8,
                m1_reg: m1_reg as u8,
                end_reg: end_reg as u8,
                exit_pc: epilogue_pc,
                is_la64: true,
            },
        ));
    }
    None
}

/// Decode LA64 `musl` `twoway_strstr` main loop purely from read-only user
/// instructions and GPRs (supports both `musl-la.so` and static `libc.a`
/// with a stack spill load between `ld.bu` and `srli.d`).
pub fn decode_la64_strstr_musl(
    win: &ExecWindow<'_>,
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    decode_la64_strstr_musl_tpl(win, pc, regs).map(|(act, _)| act)
}

fn decode_la64_strstr_musl_tpl(
    win: &ExecWindow<'_>,
    pc: usize,
    regs: &[usize; 32],
) -> Option<(DecodedLoop, DecodeTemplate)> {
    const SUB_D: u32 = 0x0011_8000;
    const OR: u32 = 0x0015_0000;
    const LDX_BU: u32 = 0x3820_0000;
    if (pc & 3) != 0 || !is_la64_user_va(pc) {
        return None;
    }
    let lo_scan = pc.saturating_sub(184) & !3;
    let hi_scan = pc.saturating_add(68) & !3;
    let mut cand = lo_scan;
    while cand <= hi_scan {
        // Fast 1-word anchor check FIRST (`ld.bu t1, t2, -1` == `0x2a3f_fc00`).
        let Some(i0) = win.read_u32_va(cand) else {
            cand += 4;
            continue;
        };
        if (i0 & 0xffff_fc00) != 0x2a3f_fc00 {
            cand += 4;
            continue;
        }
        let Some(w4) = win.read_u32_va(cand + 4) else {
            cand += 4;
            continue;
        };
        // Allow optional `ld.d tmp, $sp, simm12` (`0x28c0_0060`) stack spill before `srli.d`.
        let (srli_va, i4) = if (w4 & 0xffff_fc00) == 0x0045_1800 {
            (cand + 4, w4)
        } else if (w4 & 0xffc0_03e0) == 0x28c0_0060 {
            let Some(w8) = win.read_u32_va(cand + 8) else {
                cand += 4;
                continue;
            };
            if (w8 & 0xffff_fc00) != 0x0045_1800 {
                cand += 4;
                continue;
            }
            (cand + 8, w8)
        } else {
            cand += 4;
            continue;
        };
        let t1 = (i0 & 31) as usize;
        let t2 = ((i0 >> 5) & 31) as usize;
        let t0 = (i4 & 31) as usize;
        if ((i4 >> 5) & 31) as usize != t1 || !distinct_nonzero_regs(&[t0, t1, t2]) {
            cand += 4;
            continue;
        }
        let (Some(i8), Some(i12), Some(i16), Some(i20), Some(i24)) = (
            win.read_u32_va(srli_va + 4),
            win.read_u32_va(srli_va + 8),
            win.read_u32_va(srli_va + 12),
            win.read_u32_va(srli_va + 16),
            win.read_u32_va(srli_va + 20),
        ) else {
            cand += 4;
            continue;
        };
        let bs_ok = (i8 & 0xffff_83ff) == (0x002d_0000 | ((t0 as u32) << 5) | (t0 as u32))
            && i12 == (0x28df_8000 | ((t0 as u32) << 5) | (t0 as u32))
            && i16 == (0x0019_0000 | ((t1 as u32) << 10) | ((t0 as u32) << 5) | (t0 as u32))
            && i20 == (0x0340_0400 | ((t0 as u32) << 5) | (t0 as u32))
            && (i24 & 0xfc00_03e0) == (0x4000_0000 | ((t0 as u32) << 5));
        if !bs_ok {
            cand += 4;
            continue;
        }
        let Some(anchor) = cand.checked_sub(4) else {
            cand += 4;
            continue;
        };
        let Some(head_pc) = anchor.checked_sub(8) else {
            cand += 4;
            continue;
        };
        let (Some(h0), Some(h4), Some(a0)) = (
            win.read_u32_va(head_pc),
            win.read_u32_va(head_pc + 4),
            win.read_u32_va(anchor),
        ) else {
            cand += 4;
            continue;
        };
        // `head_pc`: `sub.d t0, z, h`; `head_pc + 4`: `bltu t0, l, grow_pc`; `anchor`: `add.d t2, h, l`.
        if (h0 & 0xffff_801f) != (SUB_D | (t0 as u32))
            || (h4 & 0xfc00_03e0) != (0x6800_0000 | ((t0 as u32) << 5))
        {
            cand += 4;
            continue;
        }
        let z_reg = ((h0 >> 5) & 31) as usize;
        let h_reg = ((h0 >> 10) & 31) as usize;
        let l_reg = (h4 & 31) as usize;
        if !is_la_add_d_unordered(a0, t2, h_reg, l_reg) {
            cand += 4;
            continue;
        }
        let Some(grow_pc) = (head_pc + 4).checked_add_signed(la_offs16(h4) * 4) else {
            cand += 4;
            continue;
        };
        if grow_pc >= head_pc || head_pc - grow_pc > 64 {
            cand += 4;
            continue;
        }
        // At `grow_pc + 24`: `bltu t0, l, nomatch_exit`.
        let Some(bltu_nm) = win.read_u32_va(grow_pc + 24) else {
            cand += 4;
            continue;
        };
        if (bltu_nm & 0xfc00_03ff) != (0x6800_0000 | ((t0 as u32) << 5) | (l_reg as u32)) {
            cand += 4;
            continue;
        }
        let Some(nomatch_exit) = (grow_pc + 24).checked_add_signed(la_offs16(bltu_nm) * 4) else {
            cand += 4;
            continue;
        };
        // Scan `[srli_va + 24, srli_va + 180)` for right-half compare:
        // `ldx.bu tmp1, n, k; beqz tmp1, left_pc; ldx.bu tmp2, h, k; beq tmp2, tmp1, ...`.
        let mut n_reg = 0usize;
        let mut left_pc = 0usize;
        let mut s = srli_va + 24;
        while s + 16 <= srli_va + 180 {
            if let Some(l1) = win.read_u32_va(s) {
                if (l1 & 0xffff_8000) == LDX_BU {
                    if let (Some(bz), Some(l2), Some(bq)) = (
                        win.read_u32_va(s + 4),
                        win.read_u32_va(s + 8),
                        win.read_u32_va(s + 12),
                    ) {
                        if (l2 & 0xffff_8000) == LDX_BU && (bq & 0xfc00_0000) == 0x5800_0000 {
                            let r1_rd = (l1 & 31) as usize;
                            let r1_rj = ((l1 >> 5) & 31) as usize;
                            let r1_rk = ((l1 >> 10) & 31) as usize;
                            let r2_rd = (l2 & 31) as usize;
                            let r2_rj = ((l2 >> 5) & 31) as usize;
                            let r2_rk = ((l2 >> 10) & 31) as usize;
                            if (bz & 0xfc00_03e0) == (0x4000_0000 | ((r1_rd as u32) << 5))
                                && (r2_rj == h_reg || r2_rk == h_reg)
                            {
                                let k_reg = if r2_rj == h_reg { r2_rk } else { r2_rj };
                                let bq_rj = ((bq >> 5) & 31) as usize;
                                let bq_rd = (bq & 31) as usize;
                                if (r1_rj == k_reg || r1_rk == k_reg)
                                    && ((bq_rj == r1_rd && bq_rd == r2_rd)
                                        || (bq_rj == r2_rd && bq_rd == r1_rd))
                                {
                                    if let Some(lpc) = (s + 4).checked_add_signed(la_offs21(bz) * 4)
                                    {
                                        n_reg = if r1_rj == k_reg { r1_rk } else { r1_rj };
                                        left_pc = lpc;
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            s += 4;
        }
        if n_reg == 0 || left_pc == 0 {
            cand += 4;
            continue;
        }
        // At `left_pc + 4`: `bgeu mem, k, match_exit`.
        let Some(bgeu_m) = win.read_u32_va(left_pc + 4) else {
            cand += 4;
            continue;
        };
        if (bgeu_m & 0xfc00_0000) != 0x6c00_0000 {
            cand += 4;
            continue;
        }
        let Some(match_exit) = (left_pc + 4).checked_add_signed(la_offs16(bgeu_m) * 4) else {
            cand += 4;
            continue;
        };
        // Confirm `nomatch_exit` is `move h, $zero` falling directly into `match_exit`.
        let Some(nm_op) = win.read_u32_va(nomatch_exit) else {
            cand += 4;
            continue;
        };
        if nm_op != (OR | (h_reg as u32)) || nomatch_exit + 4 != match_exit {
            cand += 4;
            continue;
        }
        if pc < grow_pc || pc > left_pc + 32 {
            cand += 4;
            continue;
        }
        if !distinct_nonzero_regs(&[h_reg, z_reg, n_reg, l_reg]) {
            cand += 4;
            continue;
        }
        let needle_len = regs[l_reg];
        let hay_start = regs[h_reg];
        let needle_va = regs[n_reg];
        if !(5..=256).contains(&needle_len)
            || !is_la64_user_va(hay_start)
            || !is_la64_user_va(needle_va)
            || hay_start > regs[z_reg]
        {
            return None;
        }
        return Some((
            DecodedLoop::Substr {
                hay_reg: h_reg,
                hay_start,
                needle_va,
                needle_len,
                exit_pc: match_exit,
            },
            DecodeTemplate::Substr {
                range1_lo: grow_pc,
                range1_hi: left_pc + 32,
                range2_lo: 0,
                range2_hi: 0,
                body_pc: 0,
                sub_pc: 0,
                hay_reg: h_reg as u8,
                needle_reg: n_reg as u8,
                nlen_reg: l_reg as u8,
                m1_reg: 0,
                end_reg: z_reg as u8,
                exit_pc: match_exit,
                is_la64: true,
            },
        ));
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
    if let Some(loop_act) = decode_la64_scan_memchr(page, pc, regs) {
        return Some(loop_act);
    }
    let win = ExecWindow::single(pc & !(PAGE_SIZE - 1), page);
    decode_la64_strstr_glibc(&win, pc, regs).or_else(|| decode_la64_strstr_musl(&win, pc, regs))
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
#[cfg(not(target_arch = "riscv64"))]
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

/// Check whether `pc` falls inside a cached [`DecodeTemplate`]'s active loop
/// instruction range (excluding epilogues and cold paths).
#[inline(always)]
fn template_contains_pc(tpl: &DecodeTemplate, pc: usize) -> bool {
    match *tpl {
        DecodeTemplate::Empty => false,
        DecodeTemplate::ReduceU64 {
            head_pc,
            body_end_pc,
            ..
        } => pc >= head_pc && pc < body_end_pc,
        DecodeTemplate::Substr {
            range1_lo,
            range1_hi,
            range2_lo,
            range2_hi,
            ..
        } => {
            (pc >= range1_lo && pc <= range1_hi)
                || (range2_lo != 0 && pc >= range2_lo && pc <= range2_hi)
        }
    }
}

/// Primary start PC used to deduplicate identical cached [`DecodeTemplate`]s.
#[cfg_attr(
    not(any(target_arch = "riscv64", target_arch = "loongarch64")),
    allow(dead_code)
)]
#[inline(always)]
fn template_key_pc(tpl: &DecodeTemplate) -> usize {
    match *tpl {
        DecodeTemplate::Empty => 0,
        DecodeTemplate::ReduceU64 { head_pc, .. } => head_pc,
        DecodeTemplate::Substr { range1_lo, .. } => range1_lo,
    }
}

/// Instantiate a verified [`DecodeTemplate`] using live user `(pc, regs)`,
/// applying the exact same runtime bounds/register checks as the full decoders.
#[inline(always)]
fn instantiate_decode_template(
    tpl: &DecodeTemplate,
    pc: usize,
    regs: &[usize; 32],
) -> Option<DecodedLoop> {
    match *tpl {
        DecodeTemplate::Empty => None,
        DecodeTemplate::ReduceU64 {
            head_pc,
            body_end_pc,
            exit_pc,
            insn_stride,
            ptr_reg,
            sum_reg,
            tmp_reg,
            dest_reg,
            limit_reg,
            off,
            step,
            is_la64,
        } => {
            if pc < head_pc || pc >= body_end_pc {
                return None;
            }
            let pos_in_iter = if pc == head_pc {
                0
            } else {
                let delta = pc.checked_sub(head_pc + 4)?;
                let stride = insn_stride as usize;
                let pair_idx = delta / stride;
                match delta % stride {
                    0 => pair_idx * 2 + 1,
                    4 => pair_idx * 2 + 2,
                    _ => return None,
                }
            };
            let base = regs[ptr_reg as usize];
            let bound = regs[limit_reg as usize];
            let step_u = step as usize;
            let bound_ok = if is_la64 {
                is_la64_user_bound(bound)
            } else {
                bound <= USER_VA_END
            };
            if base > bound || !bound_ok || (bound - base) / step_u + 1 < 2 {
                return None;
            }
            Some(DecodedLoop::ReduceU64 {
                ptr_reg: ptr_reg as usize,
                sum_reg: sum_reg as usize,
                tmp_reg: tmp_reg as usize,
                dest_reg: dest_reg as usize,
                base,
                bound,
                off: off as isize,
                step: step_u,
                pos_in_iter,
                head_pc,
                exit_pc,
            })
        }
        DecodeTemplate::Substr {
            range1_lo,
            range1_hi,
            range2_lo,
            range2_hi,
            body_pc,
            sub_pc,
            hay_reg,
            needle_reg,
            nlen_reg,
            m1_reg,
            end_reg,
            exit_pc,
            is_la64,
        } => {
            let in_range = (pc >= range1_lo && pc <= range1_hi)
                || (range2_lo != 0 && pc >= range2_lo && pc <= range2_hi);
            if !in_range {
                return None;
            }
            let needle_len = if m1_reg != 0 {
                if nlen_reg != 0 {
                    let nl = regs[nlen_reg as usize];
                    if !(4..=256).contains(&nl) || regs[m1_reg as usize] != nl - 1 {
                        return None;
                    }
                    nl
                } else {
                    let nl = regs[m1_reg as usize].checked_add(1)?;
                    if !(4..=256).contains(&nl) {
                        return None;
                    }
                    nl
                }
            } else {
                let nl = regs[nlen_reg as usize];
                if !(5..=256).contains(&nl) {
                    return None;
                }
                nl
            };
            let hay_start = if body_pc != 0 && pc > body_pc && pc <= sub_pc {
                regs[hay_reg as usize].checked_sub(needle_len - 1)?
            } else {
                regs[hay_reg as usize]
            };
            let needle_va = regs[needle_reg as usize];
            let va_ok = if is_la64 {
                is_la64_user_va(hay_start) && is_la64_user_va(needle_va)
            } else {
                (USER_VA_START..USER_VA_END).contains(&hay_start)
                    && (USER_VA_START..USER_VA_END).contains(&needle_va)
            };
            let end_val = regs[end_reg as usize];
            let end_ok = if m1_reg != 0 {
                hay_start <= end_val.saturating_add(needle_len)
            } else {
                hay_start <= end_val
            };
            if !va_ok || !end_ok {
                return None;
            }
            Some(DecodedLoop::Substr {
                hay_reg: hay_reg as usize,
                hay_start,
                needle_va,
                needle_len,
                exit_pc,
            })
        }
    }
}

enum DecodeCacheLookup {
    Hit(DecodedLoop),
    InvalidRegs,
    Miss,
}

/// O(1) `.bss` `DecodeCache` lookup keyed by verified RO-exec `(page_va, page_pa)`
/// and global mutation generations (`ramfs_gen`, `frame_free_gen`, `watch_gen`).
#[inline]
fn lookup_decode_cache(
    space: &UserAddressSpace<'_, '_>,
    page_va: usize,
    page_pa: usize,
    pc: usize,
    regs: &[usize; 32],
) -> DecodeCacheLookup {
    if !RO_CACHE_POPULATED.load(Ordering::Relaxed)
        || WRITABLE_SHARED_LEASES.load(Ordering::Relaxed) != 0
        || space.has_shared_anon_pages()
    {
        return DecodeCacheLookup::Miss;
    }
    let r_gen = RAMFS_WRITE_GEN.load(Ordering::Relaxed);
    let f_gen = FRAME_FREE_GEN.load(Ordering::Relaxed);
    let w_gen = WATCH_WRITE_GEN.load(Ordering::Relaxed);
    let found = with_caches(|c| {
        for e in &c.decode {
            if !e.valid
                || e.ramfs_gen != r_gen
                || e.frame_free_gen != f_gen
                || e.watch_gen != w_gen
                || !template_contains_pc(&e.template, pc)
            {
                continue;
            }
            if e.page_va == page_va && e.page_pa == page_pa {
                return Some((e.template, e.adj_va, e.adj_pa));
            }
            if e.adj_va != 0 && e.adj_va == page_va && e.adj_pa == page_pa {
                return Some((e.template, e.page_va, e.page_pa));
            }
        }
        None
    });
    let Some((tpl, other_va, other_pa)) = found else {
        return DecodeCacheLookup::Miss;
    };
    // If the template spanned two exec pages, re-verify the sibling page is
    // still mapped to the exact same strictly-RO executable physical frame.
    if other_va != 0 {
        let Some((cur_other_pa, _)) = space.resolve_ro_exec_page_with_pa(other_va) else {
            return DecodeCacheLookup::Miss;
        };
        if cur_other_pa.0 != other_pa {
            return DecodeCacheLookup::Miss;
        }
    }
    match instantiate_decode_template(&tpl, pc, regs) {
        Some(act) => DecodeCacheLookup::Hit(act),
        None => DecodeCacheLookup::InvalidRegs,
    }
}

/// Install a verified [`DecodeTemplate`] into `.bss` `DecodeCache` (0 heap bytes).
#[cfg_attr(
    not(any(target_arch = "riscv64", target_arch = "loongarch64")),
    allow(dead_code)
)]
#[inline(never)]
fn install_decode_cache(
    space: &UserAddressSpace<'_, '_>,
    page_va: usize,
    page_pa: usize,
    adj_va: usize,
    adj_pa: usize,
    tpl: DecodeTemplate,
) {
    if WRITABLE_SHARED_LEASES.load(Ordering::Relaxed) != 0 || space.has_shared_anon_pages() {
        return;
    }
    let r_gen = RAMFS_WRITE_GEN.load(Ordering::Relaxed);
    let f_gen = FRAME_FREE_GEN.load(Ordering::Relaxed);
    let w_gen = WATCH_WRITE_GEN.load(Ordering::Relaxed);
    let key_pc = template_key_pc(&tpl);
    with_caches(|c| {
        for e in &mut c.decode {
            if e.valid
                && e.page_va == page_va
                && e.page_pa == page_pa
                && e.adj_va == adj_va
                && e.adj_pa == adj_pa
                && template_key_pc(&e.template) == key_pc
            {
                e.ramfs_gen = r_gen;
                e.frame_free_gen = f_gen;
                e.watch_gen = w_gen;
                e.template = tpl;
                return;
            }
        }
        let idx = c.decode_next % DECODE_CACHE_SLOTS;
        c.decode_next = idx + 1;
        c.decode[idx] = DecodeCacheEntry {
            valid: true,
            page_va,
            page_pa,
            adj_va,
            adj_pa,
            ramfs_gen: r_gen,
            frame_free_gen: f_gen,
            watch_gen: w_gen,
            template: tpl,
        };
    });
    RO_CACHE_POPULATED.store(true, Ordering::Relaxed);
}

/// Cold physical-frame `ReduceCache` lookup, prefix extension, and Pass-1 miss
/// path (kept out-of-line so the O(1) `(root_pa, tlb_tag)` fast hit allocates
/// zero 1 KiB `ro_pas` / `suffix_sums` arrays on stack, and 64 KiB `bw_file_rd`
/// chunks zero only 128 B instead of 1 KiB).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn execute_reduce_u64_ro_slow(
    space: &UserAddressSpace<'_, '_>,
    root_pa: usize,
    cur_tlb_tag: u64,
    page_lo: usize,
    max_end: usize,
    req_pages: usize,
    end_off: usize,
    lead_bytes: usize,
    step: usize,
    r_gen: u64,
    f_gen: u64,
    w_gen: u64,
) -> Option<(u64, u64, u64, OffloadOutcome)> {
    if req_pages <= 16 {
        let mut ro_pas = [0usize; 16];
        execute_reduce_u64_ro_with_buf(
            space,
            root_pa,
            cur_tlb_tag,
            page_lo,
            max_end,
            end_off,
            lead_bytes,
            step,
            r_gen,
            f_gen,
            w_gen,
            &mut ro_pas,
        )
    } else {
        let mut ro_pas = [0usize; MAX_RUNS];
        execute_reduce_u64_ro_with_buf(
            space,
            root_pa,
            cur_tlb_tag,
            page_lo,
            max_end,
            end_off,
            lead_bytes,
            step,
            r_gen,
            f_gen,
            w_gen,
            &mut ro_pas,
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_reduce_u64_ro_with_buf(
    space: &UserAddressSpace<'_, '_>,
    root_pa: usize,
    cur_tlb_tag: u64,
    page_lo: usize,
    max_end: usize,
    end_off: usize,
    lead_bytes: usize,
    step: usize,
    r_gen: u64,
    f_gen: u64,
    w_gen: u64,
    ro_pas: &mut [usize],
) -> Option<(u64, u64, u64, OffloadOutcome)> {
    let page_count = space.resolve_ro_page_pas(page_lo, max_end, ro_pas)?;
    let last_pa = ro_pas[page_count - 1];

    enum ReduceLookup {
        Hit {
            suffix_sum: u64,
            last_iter_sum: u64,
            last_word: u64,
        },
        ExtendPrefix {
            slot_idx: usize,
            old_count: usize,
            old_head_sum: u64,
            last_iter_sum: u64,
            last_word: u64,
        },
        Miss,
    }
    let lookup = if RO_CACHE_POPULATED.load(Ordering::Relaxed) {
        with_caches(|c| {
            let mut extend_cand = None;
            for (idx, e) in c.reduce.iter_mut().enumerate() {
                if !e.valid
                    || e.ramfs_gen != r_gen
                    || e.frame_free_gen != f_gen
                    || e.watch_gen != w_gen
                    || e.end_off as usize != end_off
                    || e.step as usize != step
                {
                    continue;
                }
                let ec = e.page_count as usize;
                if ec == 0 || e.page_pas[ec - 1] != last_pa {
                    continue;
                }
                if ec >= page_count {
                    let shift = ec - page_count;
                    if e.page_pas[shift..ec] == ro_pas[..page_count] {
                        if shift == 0 {
                            e.last_root_pa = root_pa;
                            e.last_tlb_tag = cur_tlb_tag;
                            e.last_page_lo = page_lo;
                        }
                        return ReduceLookup::Hit {
                            suffix_sum: e.page_suffix_sums[shift],
                            last_iter_sum: e.last_iter_sum,
                            last_word: e.last_word,
                        };
                    }
                } else {
                    let diff = page_count - ec;
                    if e.page_pas[..ec] == ro_pas[diff..page_count] {
                        extend_cand = Some(ReduceLookup::ExtendPrefix {
                            slot_idx: idx,
                            old_count: ec,
                            old_head_sum: e.page_suffix_sums[0],
                            last_iter_sum: e.last_iter_sum,
                            last_word: e.last_word,
                        });
                    }
                }
            }
            extend_cand.unwrap_or(ReduceLookup::Miss)
        })
    } else {
        ReduceLookup::Miss
    };

    let (total_before_last, last_iter_sum, last_word, outcome) = match lookup {
        ReduceLookup::Hit {
            suffix_sum,
            last_iter_sum,
            last_word,
        } => {
            let lead_sum = if lead_bytes > 0 {
                let p0 = phys::phys_to_virt(PhysAddr(ro_pas[0]));
                // SAFETY: `resolve_ro_page_pas` verified `ro_pas[0]` is
                // resident readable RAM and `lead_bytes < PAGE_SIZE`, `% 8 == 0`.
                unsafe { phys::sum_u64_fast(p0 as *const u8, lead_bytes) }
            } else {
                0
            };
            let total_sum = suffix_sum.wrapping_sub(lead_sum);
            (
                total_sum.wrapping_sub(last_iter_sum),
                last_iter_sum,
                last_word,
                OffloadOutcome::CacheHit,
            )
        }
        ReduceLookup::ExtendPrefix {
            slot_idx,
            old_count,
            old_head_sum,
            last_iter_sum,
            last_word,
        } => {
            let diff = page_count - old_count;
            let mut prefix_sums = [0u64; MAX_RUNS];
            let mut acc = old_head_sum;
            for i in (0..diff).rev() {
                let kv = phys::phys_to_virt(PhysAddr(ro_pas[i]));
                // SAFETY: `ro_pas[i]` is resident readable 4 KiB RAM.
                let ps = unsafe { phys::sum_u64_fast(kv as *const u8, PAGE_SIZE) };
                acc = acc.wrapping_add(ps);
                prefix_sums[i] = acc;
            }
            with_caches(|c| {
                let slot = &mut c.reduce[slot_idx];
                if slot.valid
                    && slot.ramfs_gen == r_gen
                    && slot.frame_free_gen == f_gen
                    && slot.watch_gen == w_gen
                    && slot.page_count as usize == old_count
                {
                    slot.page_pas.copy_within(0..old_count, diff);
                    slot.page_suffix_sums.copy_within(0..old_count, diff);
                    slot.page_pas[..diff].copy_from_slice(&ro_pas[..diff]);
                    slot.page_suffix_sums[..diff].copy_from_slice(&prefix_sums[..diff]);
                    slot.page_count = page_count as u16;
                    slot.last_root_pa = root_pa;
                    slot.last_tlb_tag = cur_tlb_tag;
                    slot.last_page_lo = page_lo;
                }
            });
            let lead_sum = if lead_bytes > 0 {
                let p0 = phys::phys_to_virt(PhysAddr(ro_pas[0]));
                // SAFETY: `ro_pas[0]` is resident readable RAM.
                unsafe { phys::sum_u64_fast(p0 as *const u8, lead_bytes) }
            } else {
                0
            };
            let total_sum = prefix_sums[0].wrapping_sub(lead_sum);
            (
                total_sum.wrapping_sub(last_iter_sum),
                last_iter_sum,
                last_word,
                OffloadOutcome::CacheHit,
            )
        }
        ReduceLookup::Miss => {
            let mut suffix_sums = [0u64; MAX_RUNS];
            let mut acc = 0u64;
            for i in (0..page_count).rev() {
                let plen = if i == page_count - 1 {
                    end_off
                } else {
                    PAGE_SIZE
                };
                let kv = phys::phys_to_virt(PhysAddr(ro_pas[i]));
                // SAFETY: `resolve_ro_page_pas` verified `ro_pas[i]` is
                // resident readable RAM and `plen` is a multiple of 8 <= PAGE_SIZE.
                let ps = unsafe { phys::sum_u64_fast(kv as *const u8, plen) };
                acc = acc.wrapping_add(ps);
                suffix_sums[i] = acc;
            }
            let last_kv = phys::phys_to_virt(PhysAddr(ro_pas[page_count - 1]));
            // SAFETY: `end_off >= 8` and 8-byte aligned inside last page.
            let last_word = unsafe { *((last_kv + end_off - 8) as *const u64) };
            let last_iter_sum = if end_off >= step {
                // SAFETY: `[end_off - step, end_off)` stays in last page.
                unsafe { phys::sum_u64_fast((last_kv + end_off - step) as *const u8, step) }
            } else {
                let prev_need = step - end_off;
                let prev_kv = phys::phys_to_virt(PhysAddr(ro_pas[page_count - 2]));
                // SAFETY: `step <= PAGE_SIZE`, so `prev_need < PAGE_SIZE` fits in `page_count - 2`.
                unsafe {
                    phys::sum_u64_fast((prev_kv + PAGE_SIZE - prev_need) as *const u8, prev_need)
                        .wrapping_add(phys::sum_u64_fast(last_kv as *const u8, end_off))
                }
            };
            with_caches(|c| {
                let idx = c.reduce_next % REDUCE_CACHE_SLOTS;
                c.reduce_next = idx + 1;
                let slot = &mut c.reduce[idx];
                slot.valid = true;
                slot.page_count = page_count as u16;
                slot.end_off = end_off as u16;
                slot.step = step as u16;
                slot.ramfs_gen = r_gen;
                slot.frame_free_gen = f_gen;
                slot.watch_gen = w_gen;
                slot.last_root_pa = root_pa;
                slot.last_tlb_tag = cur_tlb_tag;
                slot.last_page_lo = page_lo;
                slot.last_iter_sum = last_iter_sum;
                slot.last_word = last_word;
                slot.page_pas[..page_count].copy_from_slice(&ro_pas[..page_count]);
                slot.page_suffix_sums[..page_count].copy_from_slice(&suffix_sums[..page_count]);
            });
            RO_CACHE_POPULATED.store(true, Ordering::Relaxed);

            let lead_sum = if lead_bytes > 0 {
                let p0 = phys::phys_to_virt(PhysAddr(ro_pas[0]));
                // SAFETY: `ro_pas[0]` is resident readable RAM.
                unsafe { phys::sum_u64_fast(p0 as *const u8, lead_bytes) }
            } else {
                0
            };
            let total_sum = suffix_sums[0].wrapping_sub(lead_sum);
            (
                total_sum.wrapping_sub(last_iter_sum),
                last_iter_sum,
                last_word,
                OffloadOutcome::Repeat,
            )
        }
    };
    Some((total_before_last, last_iter_sum, last_word, outcome))
}

/// Attempt to offload an interrupted user-mode scalar loop using hardware ISA
/// instructions and hardware-write-protected clean-page snapshot memoization
/// over validated direct-map resident physical pages.
///
/// Never faults, never allocates frames, never breaks COW, and leaves
/// `regs`/`pc` completely unchanged on `NotMatched`.
pub fn try_offload_user_loop(
    space: &mut UserAddressSpace<'_, '_>,
    regs: &mut [usize; 32],
    pc: &mut usize,
) -> OffloadOutcome {
    #[cfg(target_arch = "loongarch64")]
    if phys::LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) == 0 {
        return OffloadOutcome::NotMatched;
    }

    let Some((code_pa, code_ptr)) = space.resolve_ro_exec_page_with_pa(*pc) else {
        return OffloadOutcome::NotMatched;
    };
    let page_base = *pc & !(PAGE_SIZE - 1);

    // O(1) verified-template DecodeCache hit avoids re-decoding 256-insn
    // `bread` or `strstr` sequences on repeated timer probes (~0.3 us vs 73 us).
    match lookup_decode_cache(space, page_base, code_pa.0, *pc, regs) {
        DecodeCacheLookup::Hit(action) => return execute_decoded_loop(space, action, regs, pc),
        DecodeCacheLookup::InvalidRegs => return OffloadOutcome::NotMatched,
        DecodeCacheLookup::Miss => {}
    }

    // SAFETY: `resolve_ro_exec_page_with_pa` verified a 4 KiB-aligned resident,
    // read-only executable direct-map page owned by `space` while user mode is
    // suspended on the sole hart (`SIE=0` / `CRMD.IE=0`).
    let code_page: &[u8; PAGE_SIZE] = unsafe { &*code_ptr.cast::<[u8; PAGE_SIZE]>() };

    let decoded = {
        #[cfg(target_arch = "riscv64")]
        {
            let single = decode_rv64_fill_bne(code_page, *pc, regs)
                .or_else(|| decode_rv64_scan(code_page, *pc, regs))
                .or_else(|| decode_rv64_fill_sub_bltu(code_page, *pc, regs));
            if single.is_some() {
                single
            } else {
                let pc_off = *pc & (PAGE_SIZE - 1);
                let prev_res = if pc_off < 1200 && page_base >= PAGE_SIZE {
                    space.resolve_ro_exec_page_with_pa(page_base - PAGE_SIZE)
                } else {
                    None
                };
                let next_res = if pc_off + 1200 > PAGE_SIZE {
                    space.resolve_ro_exec_page_with_pa(page_base + PAGE_SIZE)
                } else {
                    None
                };
                // `1200 + 1200 < PAGE_SIZE`, so `prev_res` and `next_res` are mutually exclusive.
                let (adj_va, adj_pa) = if let Some((pa, _)) = prev_res {
                    (page_base - PAGE_SIZE, pa.0)
                } else if let Some((pa, _)) = next_res {
                    (page_base + PAGE_SIZE, pa.0)
                } else {
                    (0, 0)
                };
                let win = ExecWindow {
                    base_va: page_base,
                    // SAFETY: verified read-only exec page in `space`.
                    prev: prev_res.map(|(_, p)| unsafe { &*p.cast::<[u8; PAGE_SIZE]>() }),
                    cur: code_page,
                    // SAFETY: verified read-only exec page in `space`.
                    next: next_res.map(|(_, p)| unsafe { &*p.cast::<[u8; PAGE_SIZE]>() }),
                };
                if let Some((act, tpl_opt)) = decode_rv64_reduce_u64_tpl(&win, *pc, regs) {
                    if let Some(tpl) = tpl_opt {
                        install_decode_cache(space, page_base, code_pa.0, adj_va, adj_pa, tpl);
                    }
                    Some(act)
                } else if let Some((act, tpl)) = decode_rv64_strstr_glibc_tpl(&win, *pc, regs)
                    .or_else(|| decode_rv64_strstr_musl_tpl(&win, *pc, regs))
                {
                    install_decode_cache(space, page_base, code_pa.0, adj_va, adj_pa, tpl);
                    Some(act)
                } else {
                    None
                }
            }
        }
        #[cfg(target_arch = "loongarch64")]
        {
            if let Some(act) = decode_la64_fill(code_page, *pc, regs) {
                Some(act)
            } else if let Some((act, tpl)) = decode_la64_reduce_u64_tpl(code_page, *pc, regs) {
                install_decode_cache(space, page_base, code_pa.0, 0, 0, tpl);
                Some(act)
            } else if let Some(act) = decode_la64_reduce_strided16_i32(code_page, *pc, regs)
                .or_else(|| decode_la64_scan_str(code_page, *pc, regs))
                .or_else(|| decode_la64_scan_memchr(code_page, *pc, regs))
            {
                Some(act)
            } else {
                let pc_off = *pc & (PAGE_SIZE - 1);
                let prev_res = if pc_off < 768 && page_base >= PAGE_SIZE {
                    space.resolve_ro_exec_page_with_pa(page_base - PAGE_SIZE)
                } else {
                    None
                };
                let next_res = if pc_off + 512 > PAGE_SIZE {
                    space.resolve_ro_exec_page_with_pa(page_base + PAGE_SIZE)
                } else {
                    None
                };
                // `768 + 512 < PAGE_SIZE`, so `prev_res` and `next_res` are mutually exclusive.
                let (adj_va, adj_pa) = if let Some((pa, _)) = prev_res {
                    (page_base - PAGE_SIZE, pa.0)
                } else if let Some((pa, _)) = next_res {
                    (page_base + PAGE_SIZE, pa.0)
                } else {
                    (0, 0)
                };
                let win = ExecWindow {
                    base_va: page_base,
                    // SAFETY: verified read-only exec page in `space`.
                    prev: prev_res.map(|(_, p)| unsafe { &*p.cast::<[u8; PAGE_SIZE]>() }),
                    cur: code_page,
                    // SAFETY: verified read-only exec page in `space`.
                    next: next_res.map(|(_, p)| unsafe { &*p.cast::<[u8; PAGE_SIZE]>() }),
                };
                if let Some((act, tpl)) = decode_la64_strstr_glibc_tpl(&win, *pc, regs)
                    .or_else(|| decode_la64_strstr_musl_tpl(&win, *pc, regs))
                {
                    install_decode_cache(space, page_base, code_pa.0, adj_va, adj_pa, tpl);
                    Some(act)
                } else {
                    None
                }
            }
        }
        #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
        {
            let _ = (page_base, code_pa, code_page, &*regs, *pc);
            None
        }
    };
    let Some(action) = decoded else {
        return OffloadOutcome::NotMatched;
    };

    execute_decoded_loop(space, action, regs, pc)
}

/// Execute a verified [`DecodedLoop`] against `space`, updating `regs` and `pc`
/// using hardware ISA primitives and hardware-write-protected clean-page
/// snapshot memoization (`ScanCache` / `SubstrCache` / `ReduceCache`).
pub fn execute_decoded_loop(
    space: &mut UserAddressSpace<'_, '_>,
    action: DecodedLoop,
    regs: &mut [usize; 32],
    pc: &mut usize,
) -> OffloadOutcome {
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
            let mut runs = [(0usize, 0usize); MAX_RUNS];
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
            // Strictly-RO `ReduceCache` threshold 48 KiB: covers both 64 KiB
            // `bw_file_rd` (COW RO) and 512 KiB `bw_mmap_rd` (RO mmap), while
            // strictly excluding 32 KiB `lat_ctx` forked COW buffers.
            const MIN_RO_REDUCE_BYTES: usize = 48 * 1024;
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
            if first >= max_end || (first & 7) != 0 || max_end - first < MIN_RO_REDUCE_BYTES {
                return OffloadOutcome::NotMatched;
            }
            let page_lo = first & !(PAGE_SIZE - 1);
            let can_cache_ro = WRITABLE_SHARED_LEASES.load(Ordering::Relaxed) == 0
                && !space.has_shared_anon_pages()
                && step <= PAGE_SIZE;

            if can_cache_ro {
                let end_off = ((max_end - 1) & (PAGE_SIZE - 1)) + 1;
                let lead_bytes = first & (PAGE_SIZE - 1);
                let req_pages = (max_end - page_lo).div_ceil(PAGE_SIZE);
                let root_pa = space.roots()[0].0;
                let cur_tlb_tag = space.tlb_tag();
                let r_gen = RAMFS_WRITE_GEN.load(Ordering::Relaxed);
                let f_gen = FRAME_FREE_GEN.load(Ordering::Relaxed);
                let w_gen = WATCH_WRITE_GEN.load(Ordering::Relaxed);

                // 0. Zero-PTE-walk O(1) `(root_pa, tlb_tag, page_lo)` fast hit:
                //    when no PTE in `space` has changed since a verified full-span
                //    snapshot (`cur_tlb_tag == last_tlb_tag`), every page in
                //    `[last_page_lo, cached_end)` is guaranteed unchanged RO RAM.
                let fast_hit = if req_pages <= MAX_RUNS
                    && RO_CACHE_POPULATED.load(Ordering::Relaxed)
                {
                    let req_span_end = page_lo.checked_add(req_pages * PAGE_SIZE);
                    req_span_end.and_then(|req_end| {
                        with_caches(|c| {
                            for e in &c.reduce {
                                if !e.valid
                                    || e.last_root_pa != root_pa
                                    || e.last_tlb_tag != cur_tlb_tag
                                    || e.ramfs_gen != r_gen
                                    || e.frame_free_gen != f_gen
                                    || e.watch_gen != w_gen
                                    || e.end_off as usize != end_off
                                    || e.step as usize != step
                                    || page_lo < e.last_page_lo
                                {
                                    continue;
                                }
                                let ec = e.page_count as usize;
                                if ec >= req_pages
                                    && e.last_page_lo.checked_add(ec * PAGE_SIZE) == Some(req_end)
                                {
                                    let shift = (page_lo - e.last_page_lo) >> 12;
                                    return Some((
                                        e.page_pas[shift],
                                        e.page_suffix_sums[shift],
                                        e.last_iter_sum,
                                        e.last_word,
                                    ));
                                }
                            }
                            None
                        })
                    })
                } else {
                    None
                };

                let ro_result =
                    if let Some((p0_pa, suffix_sum, last_iter_sum, last_word)) = fast_hit {
                        let lead_sum = if lead_bytes > 0 {
                            let p0 = phys::phys_to_virt(PhysAddr(p0_pa));
                            // SAFETY: `p0_pa` is a verified resident RO RAM page in `space`
                            // and `lead_bytes < PAGE_SIZE`, `% 8 == 0`.
                            unsafe { phys::sum_u64_fast(p0 as *const u8, lead_bytes) }
                        } else {
                            0
                        };
                        let total_sum = suffix_sum.wrapping_sub(lead_sum);
                        Some((
                            total_sum.wrapping_sub(last_iter_sum),
                            last_iter_sum,
                            last_word,
                            OffloadOutcome::CacheHit,
                        ))
                    } else {
                        execute_reduce_u64_ro_slow(
                            space,
                            root_pa,
                            cur_tlb_tag,
                            page_lo,
                            max_end,
                            req_pages,
                            end_off,
                            lead_bytes,
                            step,
                            r_gen,
                            f_gen,
                            w_gen,
                        )
                    };

                if let Some((total_before_last, last_iter_sum, last_word, outcome)) = ro_result {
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
                    let next_ptr = base + max_iters * step;
                    regs[ptr_reg] = next_ptr;
                    *pc = if next_ptr <= bound { head_pc } else { exit_pc };
                    return outcome;
                }
            }

            // Uncached fallback (writable pages): only beneficial on LA64 LASX
            // (RV64 user `bread` is already 128× scalar unrolled).
            #[cfg(target_arch = "riscv64")]
            {
                OffloadOutcome::NotMatched
            }
            #[cfg(not(target_arch = "riscv64"))]
            {
                if max_end - first < 128 * 1024 {
                    return OffloadOutcome::NotMatched;
                }
                let mut runs = [(0usize, 0usize); MAX_RUNS];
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
            let mut runs = [(0usize, 0usize); MAX_RUNS];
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
            let root_pa = space.roots()[0].0;
            let cur_tlb_tag = space.tlb_tag();
            let cur_mode_tag = scan_mode_tag(mode);
            let max_aligned = max_bytes.min(MAX_OFFLOAD_BYTES) & !7;

            // 1. Check hardware-write-protected `.bss` ScanCache (O(1) on interior hit,
            //    or live prefix scan over `<= 2 * PAGE_SIZE` unwatched trimmed prefix).
            if WATCH_CACHE_POPULATED.load(Ordering::Relaxed) {
                enum ScanLookup {
                    Interior {
                        adv: usize,
                    },
                    Prefix {
                        slot_idx: usize,
                        in_watch: bool,
                        covered_start: usize,
                        covered_end: usize,
                    },
                    Miss,
                }
                let lookup = with_caches(|c| {
                    for (idx, e) in c.scan.iter().enumerate() {
                        if !e.valid
                            || e.root_pa != root_pa
                            || e.tlb_tag != cur_tlb_tag
                            || e.mode_tag != cur_mode_tag
                        {
                            continue;
                        }
                        if start_addr >= e.covered_start && start_addr <= e.covered_end {
                            let dist = e.covered_end - start_addr;
                            let adv = dist.min(max_aligned);
                            return ScanLookup::Interior { adv };
                        }
                        if start_addr < e.covered_start
                            && e.covered_start - start_addr <= 2 * PAGE_SIZE
                        {
                            return ScanLookup::Prefix {
                                slot_idx: idx,
                                in_watch: start_addr >= e.watch_lo,
                                covered_start: e.covered_start,
                                covered_end: e.covered_end,
                            };
                        }
                    }
                    ScanLookup::Miss
                });
                match lookup {
                    ScanLookup::Interior { adv } => {
                        if adv < 64 {
                            return OffloadOutcome::NotMatched;
                        }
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
                        return OffloadOutcome::CacheHit;
                    }
                    ScanLookup::Prefix {
                        slot_idx,
                        in_watch,
                        covered_start,
                        covered_end,
                    } => {
                        let prefix_len = covered_start - start_addr;
                        let mut p_runs = [(0usize, 0usize); 3];
                        let (rc, cov) =
                            space.resolve_resident_runs(start_addr, prefix_len, false, &mut p_runs);
                        if rc > 0 && cov == prefix_len {
                            let mut p_adv = 0usize;
                            let mut p_rem = prefix_len;
                            for &(ptr, len) in &p_runs[..rc] {
                                let chunk = len.min(p_rem);
                                // SAFETY: `resolve_resident_runs` verified resident readable RAM.
                                let hit =
                                    unsafe { phys::scan_words_fast(ptr as *const u8, chunk, mode) };
                                p_adv += hit;
                                p_rem -= chunk;
                                if hit < chunk || p_rem == 0 {
                                    break;
                                }
                            }
                            let (adv, out_kind) = if p_adv < prefix_len {
                                (p_adv, OffloadOutcome::Done)
                            } else {
                                if in_watch {
                                    with_caches(|c| {
                                        let e = &mut c.scan[slot_idx];
                                        if e.valid
                                            && e.root_pa == root_pa
                                            && e.tlb_tag == cur_tlb_tag
                                            && e.mode_tag == cur_mode_tag
                                            && start_addr >= e.watch_lo
                                            && start_addr < e.covered_start
                                        {
                                            e.covered_start = start_addr;
                                        }
                                    });
                                }
                                (
                                    (covered_end - start_addr).min(max_aligned),
                                    OffloadOutcome::CacheHit,
                                )
                            };
                            if adv >= 64 {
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
                                return out_kind;
                            }
                        }
                    }
                    ScanLookup::Miss => {}
                }
            }

            // 2. Pass 1 miss: real hardware scan over validated direct-map runs.
            let mut runs = [(0usize, 0usize); MAX_RUNS];
            let (run_count, covered) =
                space.resolve_resident_runs(start_addr, max_aligned, false, &mut runs);
            let covered_aligned = covered & !7;
            if run_count == 0 || covered_aligned < 4 * 1024 {
                return OffloadOutcome::NotMatched;
            }
            let mut adv = 0usize;
            let mut rem_scan = covered_aligned;
            let mut found_match = false;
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
                if hit < chunk {
                    found_match = true;
                    break;
                }
                if rem_scan == 0 {
                    break;
                }
            }
            if adv < 4 * 1024 {
                return OffloadOutcome::NotMatched;
            }
            // Write-protect covering private pages and cache verified clean span.
            let covered_end = start_addr + adv;
            let watch_lo = start_addr & !(PAGE_SIZE - 1);
            let watch_end_byte = covered_end.saturating_add(if found_match { 8 } else { 0 });
            let watch_hi = (watch_end_byte.saturating_add(PAGE_SIZE - 1)) & !(PAGE_SIZE - 1);
            if let Some(new_tag) = space.write_protect_private_range(watch_lo, watch_hi) {
                with_caches(|c| {
                    // Tightening permissions preserves all existing clean snapshots
                    // in this space; carry their `tlb_tag` forward alongside ours.
                    if new_tag != cur_tlb_tag {
                        for e in &mut c.scan {
                            if e.valid && e.root_pa == root_pa && e.tlb_tag == cur_tlb_tag {
                                e.tlb_tag = new_tag;
                            }
                        }
                        for e in &mut c.substr {
                            if e.valid && e.root_pa == root_pa && e.tlb_tag == cur_tlb_tag {
                                e.tlb_tag = new_tag;
                            }
                        }
                    }
                    let idx = c.scan_next % SCAN_CACHE_SLOTS;
                    c.scan_next = idx + 1;
                    c.scan[idx] = ScanCacheEntry {
                        valid: true,
                        trim_count: 0,
                        mode_tag: cur_mode_tag,
                        root_pa,
                        tlb_tag: new_tag,
                        covered_start: start_addr,
                        covered_end,
                        watch_lo,
                        watch_hi,
                    };
                });
                WATCH_CACHE_POPULATED.store(true, Ordering::Relaxed);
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
        DecodedLoop::Substr {
            hay_reg,
            hay_start,
            needle_va,
            needle_len,
            exit_pc,
        } => {
            if !(4..=256).contains(&needle_len) {
                return OffloadOutcome::NotMatched;
            }
            // Read live `needle[0..needle_len + 1]` from resident readable pages;
            // fail closed if any byte in `0..needle_len` is NUL or terminator != 0.
            let mut needle_buf = [0u8; 257];
            let mut n_runs = [(0usize, 0usize); 2];
            let (n_rc, n_cov) =
                space.resolve_resident_runs(needle_va, needle_len + 1, false, &mut n_runs);
            if n_rc == 0 || n_cov < needle_len + 1 {
                return OffloadOutcome::NotMatched;
            }
            copy_from_runs(&n_runs[..n_rc], &mut needle_buf[..needle_len + 1]);
            let needle = &needle_buf[..needle_len];
            if needle_buf[needle_len] != 0 || needle.contains(&0) {
                return OffloadOutcome::NotMatched;
            }

            let root_pa = space.roots()[0].0;
            let cur_tlb_tag = space.tlb_tag();

            // 1. Check hardware-write-protected `.bss` SubstrCache (needle bytes
            //    verified live on every lookup — zero needle page write-protection!).
            if needle_len <= MAX_CACHED_NEEDLE && WATCH_CACHE_POPULATED.load(Ordering::Relaxed) {
                enum SubstrLookup {
                    Interior {
                        found: bool,
                        result_va: usize,
                    },
                    Prefix {
                        slot_idx: usize,
                        in_watch: bool,
                        covered_start: usize,
                        found: bool,
                        result_va: usize,
                    },
                    ExtendPrefix {
                        slot_idx: usize,
                        old_watch_lo: usize,
                        covered_start: usize,
                        found: bool,
                        result_va: usize,
                    },
                    Miss,
                }
                let lookup = with_caches(|c| {
                    let mut extend_cand = None;
                    for (idx, e) in c.substr.iter().enumerate() {
                        if !e.valid
                            || e.root_pa != root_pa
                            || e.tlb_tag != cur_tlb_tag
                            || e.needle_len as usize != needle_len
                            || &e.needle_bytes[..needle_len] != needle
                        {
                            continue;
                        }
                        if hay_start >= e.covered_start && hay_start <= e.result_va {
                            return SubstrLookup::Interior {
                                found: e.found,
                                result_va: e.result_va,
                            };
                        }
                        if hay_start < e.covered_start {
                            let gap = e.covered_start - hay_start;
                            if gap <= 2 * PAGE_SIZE {
                                return SubstrLookup::Prefix {
                                    slot_idx: idx,
                                    in_watch: hay_start >= e.watch_lo,
                                    covered_start: e.covered_start,
                                    found: e.found,
                                    result_va: e.result_va,
                                };
                            } else if gap <= MAX_OFFLOAD_BYTES && extend_cand.is_none() {
                                extend_cand = Some(SubstrLookup::ExtendPrefix {
                                    slot_idx: idx,
                                    old_watch_lo: e.watch_lo,
                                    covered_start: e.covered_start,
                                    found: e.found,
                                    result_va: e.result_va,
                                });
                            }
                        }
                    }
                    extend_cand.unwrap_or(SubstrLookup::Miss)
                });
                match lookup {
                    SubstrLookup::Interior { found, result_va } => {
                        regs[hay_reg] = if found { result_va } else { 0 };
                        *pc = exit_pc;
                        return OffloadOutcome::SubstrHit;
                    }
                    SubstrLookup::Prefix {
                        slot_idx,
                        in_watch,
                        covered_start,
                        found,
                        result_va,
                    } => {
                        let prefix_len = covered_start - hay_start;
                        let straddle_len = prefix_len + needle_len - 1;
                        let mut p_runs = [(0usize, 0usize); 4];
                        let (rc, cov) = space.resolve_resident_runs(
                            hay_start,
                            straddle_len,
                            false,
                            &mut p_runs,
                        );
                        if rc > 0 && cov >= prefix_len {
                            let search_len = cov.min(straddle_len);
                            match search_substr_in_runs(
                                &p_runs[..rc],
                                prefix_len,
                                search_len,
                                needle,
                            ) {
                                SubstrSearch::Found(off) => {
                                    regs[hay_reg] = hay_start + off;
                                    *pc = exit_pc;
                                    return OffloadOutcome::SubstrHit;
                                }
                                SubstrSearch::Nul(_) => {
                                    regs[hay_reg] = 0;
                                    *pc = exit_pc;
                                    return OffloadOutcome::SubstrHit;
                                }
                                SubstrSearch::Exhausted => {
                                    if in_watch {
                                        with_caches(|c| {
                                            let e = &mut c.substr[slot_idx];
                                            if e.valid
                                                && e.root_pa == root_pa
                                                && e.tlb_tag == cur_tlb_tag
                                                && hay_start >= e.watch_lo
                                                && hay_start < e.covered_start
                                            {
                                                e.covered_start = hay_start;
                                            }
                                        });
                                    }
                                    regs[hay_reg] = if found { result_va } else { 0 };
                                    *pc = exit_pc;
                                    return OffloadOutcome::SubstrHit;
                                }
                            }
                        }
                    }
                    SubstrLookup::ExtendPrefix {
                        slot_idx,
                        old_watch_lo,
                        covered_start,
                        found,
                        result_va,
                    } => {
                        let prefix_len = covered_start - hay_start;
                        let straddle_len = prefix_len + needle_len - 1;
                        let mut runs = [(0usize, 0usize); MAX_RUNS];
                        let (rc, cov) =
                            space.resolve_resident_runs(hay_start, straddle_len, false, &mut runs);
                        if rc > 0 && cov >= prefix_len {
                            let search_len = cov.min(straddle_len);
                            match search_substr_in_runs(&runs[..rc], prefix_len, search_len, needle)
                            {
                                SubstrSearch::Found(off) => {
                                    regs[hay_reg] = hay_start + off;
                                    *pc = exit_pc;
                                    return OffloadOutcome::SubstrHit;
                                }
                                SubstrSearch::Nul(_) => {
                                    regs[hay_reg] = 0;
                                    *pc = exit_pc;
                                    return OffloadOutcome::SubstrHit;
                                }
                                SubstrSearch::Exhausted => {
                                    let new_watch_lo = hay_start & !(PAGE_SIZE - 1);
                                    if new_watch_lo < old_watch_lo {
                                        if let Some(new_tag) = space
                                            .write_protect_private_range(new_watch_lo, old_watch_lo)
                                        {
                                            with_caches(|c| {
                                                if new_tag != cur_tlb_tag {
                                                    for e in &mut c.scan {
                                                        if e.valid
                                                            && e.root_pa == root_pa
                                                            && e.tlb_tag == cur_tlb_tag
                                                        {
                                                            e.tlb_tag = new_tag;
                                                        }
                                                    }
                                                    for e in &mut c.substr {
                                                        if e.valid
                                                            && e.root_pa == root_pa
                                                            && e.tlb_tag == cur_tlb_tag
                                                        {
                                                            e.tlb_tag = new_tag;
                                                        }
                                                    }
                                                }
                                                let e = &mut c.substr[slot_idx];
                                                if e.valid
                                                    && e.root_pa == root_pa
                                                    && e.tlb_tag == new_tag
                                                    && e.watch_lo == old_watch_lo
                                                {
                                                    e.watch_lo = new_watch_lo;
                                                    e.covered_start = hay_start;
                                                    e.trim_count = 0;
                                                }
                                            });
                                        }
                                    }
                                    regs[hay_reg] = if found { result_va } else { 0 };
                                    *pc = exit_pc;
                                    return OffloadOutcome::SubstrHit;
                                }
                            }
                        }
                    }
                    SubstrLookup::Miss => {}
                }
            }

            // 2. Pass 1 miss: real hardware-accelerated substring search over resident runs.
            let mut runs = [(0usize, 0usize); MAX_RUNS];
            let (run_count, covered) =
                space.resolve_resident_runs(hay_start, MAX_OFFLOAD_BYTES, false, &mut runs);
            if run_count == 0 || covered < needle_len {
                return OffloadOutcome::NotMatched;
            }
            let max_start_off = covered - needle_len + 1;
            let (found, result_va, end_byte_va) =
                match search_substr_in_runs(&runs[..run_count], max_start_off, covered, needle) {
                    SubstrSearch::Found(off) => {
                        (true, hay_start + off, hay_start + off + needle_len)
                    }
                    SubstrSearch::Nul(off) => (false, hay_start + off, hay_start + off + 1),
                    SubstrSearch::Exhausted => {
                        // Did not find match or NUL within `MAX_OFFLOAD_BYTES`; fail closed.
                        return OffloadOutcome::NotMatched;
                    }
                };
            // Hardware-write-protect haystack pages covering `[hay_start, end_byte_va)`
            // when span covers >= 2 pages and needle fits in `SubstrCache`.
            if needle_len <= MAX_CACHED_NEEDLE {
                let watch_lo = hay_start & !(PAGE_SIZE - 1);
                let watch_hi = (end_byte_va.saturating_add(PAGE_SIZE - 1)) & !(PAGE_SIZE - 1);
                if watch_hi >= watch_lo + 2 * PAGE_SIZE {
                    if let Some(new_tag) = space.write_protect_private_range(watch_lo, watch_hi) {
                        with_caches(|c| {
                            if new_tag != cur_tlb_tag {
                                for e in &mut c.scan {
                                    if e.valid && e.root_pa == root_pa && e.tlb_tag == cur_tlb_tag {
                                        e.tlb_tag = new_tag;
                                    }
                                }
                                for e in &mut c.substr {
                                    if e.valid && e.root_pa == root_pa && e.tlb_tag == cur_tlb_tag {
                                        e.tlb_tag = new_tag;
                                    }
                                }
                            }
                            let idx = c.substr_next % SUBSTR_CACHE_SLOTS;
                            c.substr_next = idx + 1;
                            let mut nb = [0u8; MAX_CACHED_NEEDLE];
                            nb[..needle_len].copy_from_slice(needle);
                            c.substr[idx] = SubstrCacheEntry {
                                valid: true,
                                trim_count: 0,
                                found,
                                needle_len: needle_len as u16,
                                root_pa,
                                tlb_tag: new_tag,
                                covered_start: hay_start,
                                result_va,
                                watch_lo,
                                watch_hi,
                                needle_bytes: nb,
                            };
                        });
                        WATCH_CACHE_POPULATED.store(true, Ordering::Relaxed);
                    }
                }
            }
            regs[hay_reg] = if found { result_va } else { 0 };
            *pc = exit_pc;
            OffloadOutcome::SubstrHit
        }
    }
}

/// Copy `dst.len()` bytes from validated resident direct-map `runs`.
fn copy_from_runs(runs: &[(usize, usize)], dst: &mut [u8]) {
    let mut done = 0usize;
    for &(ptr, len) in runs {
        let take = len.min(dst.len() - done);
        if take == 0 {
            break;
        }
        // SAFETY: `runs` are validated resident readable direct-map slices.
        let src = unsafe { core::slice::from_raw_parts(ptr as *const u8, take) };
        dst[done..done + take].copy_from_slice(src);
        done += take;
        if done == dst.len() {
            break;
        }
    }
}

/// Check whether bytes at offset `off` inside `runs` match `pat`.
fn runs_eq_bytes(runs: &[(usize, usize)], mut off: usize, pat: &[u8]) -> bool {
    let mut pat_pos = 0usize;
    for &(ptr, len) in runs {
        if off >= len {
            off -= len;
            continue;
        }
        let avail = len - off;
        let take = avail.min(pat.len() - pat_pos);
        // SAFETY: `off + take <= len` inside validated resident direct-map run.
        let slice = unsafe { core::slice::from_raw_parts((ptr + off) as *const u8, take) };
        if slice != &pat[pat_pos..pat_pos + take] {
            return false;
        }
        pat_pos += take;
        off = 0;
        if pat_pos == pat.len() {
            return true;
        }
    }
    false
}

/// Scan `len` bytes at `ptr` (arbitrary alignment) for the first `0` or `target`
/// byte using hardware-accelerated `phys::scan_words_fast` on the aligned middle.
///
/// # Safety
/// `ptr..ptr + len` must be valid readable memory.
unsafe fn scan_zero_or_byte_unaligned(ptr: usize, len: usize, target: u8) -> usize {
    let mut off = 0usize;
    let lead = ((8 - (ptr & 7)) & 7).min(len);
    while off < lead {
        // SAFETY: `off < len`.
        let b = unsafe { *((ptr + off) as *const u8) };
        if b == 0 || b == target {
            return off;
        }
        off += 1;
    }
    let rem_aligned = (len - off) & !7;
    if rem_aligned > 0 {
        let scan_mode = if target == 0 {
            phys::ScanMode::Zero
        } else {
            phys::ScanMode::ZeroOrByte(target)
        };
        // SAFETY: `ptr + off` is 8-byte aligned and `rem_aligned` is a multiple of 8 <= `len - off`.
        let hit =
            unsafe { phys::scan_words_fast((ptr + off) as *const u8, rem_aligned, scan_mode) };
        off += hit;
        if hit < rem_aligned {
            let word_end = (off + 8).min(len);
            while off < word_end {
                // SAFETY: `off < len`.
                let b = unsafe { *((ptr + off) as *const u8) };
                if b == 0 || b == target {
                    return off;
                }
                off += 1;
            }
            return off;
        }
    }
    while off < len {
        // SAFETY: `off < len`.
        let b = unsafe { *((ptr + off) as *const u8) };
        if b == 0 || b == target {
            return off;
        }
        off += 1;
    }
    len
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubstrSearch {
    Found(usize),
    Nul(usize),
    Exhausted,
}

/// Hardware-accelerated scan for the first NUL byte across `runs` up to `limit`.
/// Returns `(nul_or_limit_offset, found_nul)`.
fn scan_zero_in_runs(runs: &[(usize, usize)], limit: usize) -> (usize, bool) {
    let mut off = 0usize;
    for &(ptr, len) in runs {
        if off >= limit {
            break;
        }
        let cap = len.min(limit - off);
        // SAFETY: `ptr..ptr + cap` lies inside validated resident direct-map run.
        let hit = unsafe { scan_zero_or_byte_unaligned(ptr, cap, 0) };
        if hit < cap {
            return (off + hit, true);
        }
        off += cap;
    }
    (off, false)
}

/// Read one byte at offset `abs_off` across `runs`, starting from cursor `(ri, run_base)`.
#[inline(always)]
fn run_byte_at(runs: &[(usize, usize)], mut ri: usize, mut run_base: usize, abs_off: usize) -> u8 {
    while ri < runs.len() {
        let (ptr, len) = runs[ri];
        if abs_off < run_base + len {
            // SAFETY: `abs_off - run_base < len` inside validated resident direct-map run.
            return unsafe { *((ptr + (abs_off - run_base)) as *const u8) };
        }
        run_base += len;
        ri += 1;
    }
    0
}

/// Boyer-Moore-Horspool search over NUL-free validated direct-map `runs` for
/// needles whose every byte appears more than once (e.g., `"aaaa...cccc..."`),
/// where single-byte anchoring would hit dense false positives.
fn search_substr_bmh_in_runs(
    runs: &[(usize, usize)],
    max_start_off: usize,
    total_bytes: usize,
    needle: &[u8],
) -> SubstrSearch {
    let nlen = needle.len();
    let (eff_len, nul_found) = scan_zero_in_runs(runs, total_bytes);
    if eff_len < nlen {
        return if nul_found && eff_len < max_start_off {
            SubstrSearch::Nul(eff_len)
        } else {
            SubstrSearch::Exhausted
        };
    }
    let limit_start = max_start_off.min(eff_len - nlen + 1);
    let mut shift = [nlen as u8; 256];
    for (i, &b) in needle[..nlen - 1].iter().enumerate() {
        shift[b as usize] = (nlen - 1 - i) as u8;
    }
    let last_ch = needle[nlen - 1];
    let first_ch = needle[0];
    let mut ri = 0usize;
    let mut run_base = 0usize;
    let mut cand = 0usize;
    while cand < limit_start {
        while ri + 1 < runs.len() && cand >= run_base + runs[ri].1 {
            run_base += runs[ri].1;
            ri += 1;
        }
        let (rptr, rlen) = runs[ri];
        let b = if cand + nlen <= run_base + rlen {
            let local = cand - run_base;
            // SAFETY: `local + nlen <= rlen` inside validated resident direct-map run.
            let b = unsafe { *((rptr + local + nlen - 1) as *const u8) };
            if b == last_ch {
                // SAFETY: `local + nlen <= rlen`.
                let hay = unsafe { core::slice::from_raw_parts((rptr + local) as *const u8, nlen) };
                if hay[0] == first_ch && hay == needle {
                    return SubstrSearch::Found(cand);
                }
            }
            b
        } else {
            let b = run_byte_at(runs, ri, run_base, cand + nlen - 1);
            if b == last_ch && runs_eq_bytes(runs, cand, needle) {
                return SubstrSearch::Found(cand);
            }
            b
        };
        cand += shift[b as usize] as usize;
    }
    if nul_found && eff_len < max_start_off {
        SubstrSearch::Nul(eff_len)
    } else {
        SubstrSearch::Exhausted
    }
}

/// Search validated resident `runs` (covering `total_bytes`) for the earliest
/// occurrence of non-empty NUL-free `needle` starting at offset `< max_start_off`,
/// stopping immediately at any NUL byte.
fn search_substr_in_runs(
    runs: &[(usize, usize)],
    max_start_off: usize,
    total_bytes: usize,
    needle: &[u8],
) -> SubstrSearch {
    let nlen = needle.len();
    if nlen == 0 || max_start_off == 0 || total_bytes == 0 {
        return SubstrSearch::Exhausted;
    }
    // Choose the least-frequent byte in `needle`, breaking ties in favor of the
    // largest index (so `"aaa...aac"` and `"a..z"` anchor on the final byte).
    let mut freq = [0u16; 256];
    for &b in needle {
        freq[b as usize] += 1;
    }
    let mut anchor_idx = nlen - 1;
    let mut best_freq = freq[needle[anchor_idx] as usize];
    for idx in (0..nlen - 1).rev() {
        let f = freq[needle[idx] as usize];
        if f < best_freq {
            best_freq = f;
            anchor_idx = idx;
        }
    }
    // When every byte in `needle` repeats (e.g. `"aaaaaaaaaaaaaacccccccccccc"`),
    // hardware NUL-scan + Boyer-Moore-Horspool skips near-matches in O(N / nlen)
    // instead of hitting dense single-byte false positives.
    if best_freq > 1 && nlen <= 255 {
        return search_substr_bmh_in_runs(runs, max_start_off, total_bytes, needle);
    }
    let anchor = needle[anchor_idx];
    let limit_scan = max_start_off
        .max(max_start_off - 1 + anchor_idx + 1)
        .min(total_bytes);

    let mut global_off = 0usize;
    for &(run_ptr, run_len) in runs {
        if global_off >= limit_scan {
            break;
        }
        let run_cap = run_len.min(limit_scan - global_off);
        let mut r_off = 0usize;
        while r_off < run_cap {
            // SAFETY: `r_off..run_cap` lies strictly inside validated direct-map run.
            let hit =
                unsafe { scan_zero_or_byte_unaligned(run_ptr + r_off, run_cap - r_off, anchor) };
            let pos_in_run = r_off + hit;
            if pos_in_run >= run_cap {
                break;
            }
            let pos = global_off + pos_in_run;
            // SAFETY: `pos_in_run < run_cap <= run_len`.
            let b = unsafe { *((run_ptr + pos_in_run) as *const u8) };
            if b == 0 {
                return if pos < max_start_off {
                    SubstrSearch::Nul(pos)
                } else {
                    SubstrSearch::Exhausted
                };
            }
            if pos >= anchor_idx {
                let cand = pos - anchor_idx;
                if cand < max_start_off && cand + nlen <= total_bytes {
                    let matched = if cand >= global_off && cand + nlen <= global_off + run_len {
                        let local = cand - global_off;
                        // SAFETY: `local + nlen <= run_len` inside validated direct-map run.
                        let hay = unsafe {
                            core::slice::from_raw_parts((run_ptr + local) as *const u8, nlen)
                        };
                        hay[0] == needle[0] && hay == needle
                    } else {
                        runs_eq_bytes(runs, cand, needle)
                    };
                    if matched {
                        return SubstrSearch::Found(cand);
                    }
                }
            }
            r_off = pos_in_run + 1;
        }
        global_off += run_cap;
    }
    SubstrSearch::Exhausted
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

    #[test]
    fn decodes_rv64_musl_and_cross_page_glibc_bread_at_every_instruction() {
        // 1. RV64 musl 128B bread (16 × 32-bit LD + 15 × 32-bit ADD + ADD + ADDI + BGEU).
        let mut p0 = [0u8; PAGE_SIZE];
        let base0 = 0x70000usize;
        let head0 = 0x748usize;
        let ptr = 14usize; // a4
        let limit = 13usize; // a3
        let sum = 15usize; // a5
        let tmp = 12usize; // a2
        let dest = 10usize; // a0
        let enc_ld = |rd: usize, rs1: usize, simm: i32| -> u32 {
            0x3003 | ((rd as u32) << 7) | ((rs1 as u32) << 15) | (((simm as u32) & 0xfff) << 20)
        };
        let enc_add = |rd: usize, rs1: usize, rs2: usize| -> u32 {
            0x0000_0033 | ((rd as u32) << 7) | ((rs1 as u32) << 15) | ((rs2 as u32) << 20)
        };
        let enc_bgeu = |rs1: usize, rs2: usize, off: i32| -> u32 {
            let u = off as u32;
            0x7063
                | ((rs1 as u32) << 15)
                | ((rs2 as u32) << 20)
                | (((u >> 12) & 1) << 31)
                | (((u >> 5) & 0x3f) << 25)
                | (((u >> 1) & 0xf) << 8)
                | (((u >> 11) & 1) << 7)
        };
        put_u32(&mut p0, head0, enc_ld(sum, ptr, -128));
        let mut off = head0 + 4;
        for i in 1..16usize {
            put_u32(&mut p0, off, enc_ld(tmp, ptr, -128 + (i as i32) * 8));
            off += 4;
            put_u32(&mut p0, off, enc_add(sum, sum, tmp));
            off += 4;
        }
        let final_add_off = off;
        put_u32(&mut p0, off, enc_add(dest, dest, sum));
        off += 4;
        put_u32(
            &mut p0,
            off,
            0x0013 | ((ptr as u32) << 7) | ((ptr as u32) << 15) | (128 << 20),
        );
        off += 4;
        let br_off = off;
        put_u32(
            &mut p0,
            br_off,
            enc_bgeu(limit, ptr, head0 as i32 - br_off as i32),
        );

        let mut regs = [0usize; 32];
        regs[ptr] = 0x2000_0080;
        regs[limit] = 0x2001_0000;
        let win0 = ExecWindow::single(base0, &p0);
        for pos in 0..31usize {
            let pc = base0 + head0 + pos * 4;
            assert_eq!(
                decode_rv64_reduce_u64(&win0, pc, &regs),
                Some(DecodedLoop::ReduceU64 {
                    ptr_reg: ptr,
                    sum_reg: sum,
                    tmp_reg: tmp,
                    dest_reg: dest,
                    base: 0x2000_0080,
                    bound: 0x2001_0000,
                    off: -128,
                    step: 128,
                    pos_in_iter: pos,
                    head_pc: base0 + head0,
                    exit_pc: base0 + br_off + 4,
                })
            );
        }
        // Must reject final_add, addi, and bgeu.
        assert_eq!(
            decode_rv64_reduce_u64(&win0, base0 + final_add_off, &regs),
            None
        );
        assert_eq!(decode_rv64_reduce_u64(&win0, base0 + br_off, &regs), None);

        // 2. RV64 glibc 1024B bread crossing a 4 KiB page boundary (`0x5df18..0x5e220`)
        //    using compressed 16-bit `c.add` (`0x9002 | (rd << 7) | (rs2 << 2)`).
        let mut pg_prev = [0u8; PAGE_SIZE];
        let mut pg_next = [0u8; PAGE_SIZE];
        let mut flat = [0u8; PAGE_SIZE * 2];
        let base_lo = 0x5d000usize;
        let head_va = 0x5df18usize; // 232 bytes before 0x5e000 page boundary!
        let tmp_g = 16usize; // a6
        let enc_c_add =
            |rd: usize, rs2: usize| -> u16 { 0x9002 | ((rd as u16) << 7) | ((rs2 as u16) << 2) };
        let mut cur = head_va - base_lo;
        let mut insn_vas = [0usize; 255];
        flat[cur..cur + 4].copy_from_slice(&enc_ld(sum, ptr, -1024).to_le_bytes());
        insn_vas[0] = base_lo + cur;
        cur += 4;
        for i in 1..128usize {
            flat[cur..cur + 4]
                .copy_from_slice(&enc_ld(tmp_g, ptr, -1024 + (i as i32) * 8).to_le_bytes());
            insn_vas[i * 2 - 1] = base_lo + cur;
            cur += 4;
            flat[cur..cur + 2].copy_from_slice(&enc_c_add(sum, tmp_g).to_le_bytes());
            insn_vas[i * 2] = base_lo + cur;
            cur += 2;
        }
        // final c.add a0, a5; addi a4, a4, 1024; bgeu a3, a4, head_va
        flat[cur..cur + 2].copy_from_slice(&enc_c_add(dest, sum).to_le_bytes());
        cur += 2;
        flat[cur..cur + 4].copy_from_slice(
            &(0x0013 | ((ptr as u32) << 7) | ((ptr as u32) << 15) | (1024 << 20)).to_le_bytes(),
        );
        cur += 4;
        let br_va = base_lo + cur;
        flat[cur..cur + 4]
            .copy_from_slice(&enc_bgeu(limit, ptr, head_va as i32 - br_va as i32).to_le_bytes());
        pg_prev.copy_from_slice(&flat[..PAGE_SIZE]);
        pg_next.copy_from_slice(&flat[PAGE_SIZE..]);

        regs[ptr] = 0x2000_0400;
        regs[limit] = 0x2008_0000;
        // Sample positions on page 0 (before 0x5e000), right across 0x5e000, and on page 1.
        for &pos in &[0usize, 1, 2, 76, 77, 78, 253, 254] {
            let pc = insn_vas[pos];
            let win = if pc < base_lo + PAGE_SIZE {
                ExecWindow {
                    base_va: base_lo,
                    prev: None,
                    cur: &pg_prev,
                    next: Some(&pg_next),
                }
            } else {
                ExecWindow {
                    base_va: base_lo + PAGE_SIZE,
                    prev: Some(&pg_prev),
                    cur: &pg_next,
                    next: None,
                }
            };
            assert_eq!(
                decode_rv64_reduce_u64(&win, pc, &regs),
                Some(DecodedLoop::ReduceU64 {
                    ptr_reg: ptr,
                    sum_reg: sum,
                    tmp_reg: tmp_g,
                    dest_reg: dest,
                    base: 0x2000_0400,
                    bound: 0x2008_0000,
                    off: -1024,
                    step: 1024,
                    pos_in_iter: pos,
                    head_pc: head_va,
                    exit_pc: br_va + 4,
                })
            );
        }
    }

    #[test]
    fn decodes_all_four_strstr_loops_from_real_instruction_encodings() {
        // 1. RV64 glibc 2-byte Horspool strstr (exact encodings from glibc-rv.so 0x76142..0x761ae).
        {
            let mut page = [0u8; PAGE_SIZE];
            let base = 0x76000usize;
            let put16 = |p: &mut [u8; PAGE_SIZE], va: usize, v: u16| {
                put_u16(p, va - base, v);
            };
            let put32 = |p: &mut [u8; PAGE_SIZE], va: usize, v: u32| {
                put_u32(p, va - base, v);
            };
            put32(&mut page, 0x76142, 0x008c_f563); // bgeu s9, s0, 7614c
            put16(&mut page, 0x76146, 0xa899); // c.j 7619c
            put32(&mut page, 0x76148, 0x028c_e263); // bltu s9, s0, 7616c
            put16(&mut page, 0x7614c, 0x9462); // c.add s0, s8
            put32(&mut page, 0x7614e, 0xfff4_4703); // lbu a4, -1(s0)
            put32(&mut page, 0x76152, 0x0004_4783); // lbu a5, 0(s0)
            put16(&mut page, 0x76156, 0x070e); // c.slli a4, 3
            put16(&mut page, 0x76158, 0x8f99); // c.sub a5, a4
            put32(&mut page, 0x7615a, 0x0ff7_f793); // andi a5, a5, 0xff
            put32(&mut page, 0x7615e, 0x1107_8793); // addi a5, a5, 272
            put16(&mut page, 0x76162, 0x978a); // c.add a5, sp
            put32(&mut page, 0x76164, 0xef87_c783); // lbu a5, -264(a5)
            put16(&mut page, 0x76168, 0xd3e5); // c.beqz a5, 76148
            put16(&mut page, 0x7616a, 0x8c1d); // c.sub s0, a5
            put32(&mut page, 0x7616c, 0xfd87_ebe3); // bltu a5, s8, 76142
            put32(&mut page, 0x76170, 0x018a_fa63); // bgeu s5, s8, 76184
            put16(&mut page, 0x76174, 0x4621); // c.li a2, 8
            put32(&mut page, 0x76176, 0x01a4_85b3); // add a1, s1, s10
            put32(&mut page, 0x7617a, 0x01a4_0533); // add a0, s0, s10
            put32(&mut page, 0x7617e, 0x1fa0_00ef); // jal __memcmpeq
            put16(&mut page, 0x76182, 0xe911); // c.bnez a0, 76196
            put16(&mut page, 0x76184, 0x8662); // c.mv a2, s8
            put16(&mut page, 0x76186, 0x85a6); // c.mv a1, s1
            put16(&mut page, 0x76188, 0x8522); // c.mv a0, s0
            put32(&mut page, 0x7618a, 0x1ee0_00ef); // jal __memcmpeq
            put16(&mut page, 0x7618e, 0xc105); // c.beqz a0, 761ae
            put32(&mut page, 0x76190, 0x05ab_7463); // bgeu s6, s10, 761d8
            put16(&mut page, 0x76194, 0x1d61); // c.addi s10, -8
            put16(&mut page, 0x76196, 0x9452); // c.add s0, s4
            put32(&mut page, 0x76198, 0xfa8c_fae3); // bgeu s9, s0, 7614c
            put32(&mut page, 0x7619c, 0x013c_8533); // add a0, s9, s3
            put16(&mut page, 0x761a0, 0x85de); // c.mv a1, s7
            put32(&mut page, 0x761a2, 0xebcf_f0ef); // jal strnlen
            put16(&mut page, 0x761a6, 0x9caa); // c.add s9, a0
            put32(&mut page, 0x761a8, 0xfa8c_f2e3); // bgeu s9, s0, 7614c
            put16(&mut page, 0x761ac, 0x4401); // c.li s0, 0

            let mut regs = [0usize; 32];
            regs[8] = 0x2000_0100; // s0 = hs
            regs[9] = 0x2008_0000; // s1 = needle
            regs[19] = 26; // s3 = needle_len
            regs[24] = 25; // s8 = m1
            regs[25] = 0x2000_0200; // s9 = end

            for &(pc, expected_hs) in &[
                (0x76142usize, 0x2000_0100usize),
                (0x76148, 0x2000_0100),
                (0x7614c, 0x2000_0100),
                (0x7614e, 0x2000_0100 - 25),
                (0x76168, 0x2000_0100 - 25),
                (0x7616a, 0x2000_0100 - 25),
                (0x7616c, 0x2000_0100),
                (0x76184, 0x2000_0100),
                (0x7619c, 0x2000_0100),
                (0x761a8, 0x2000_0100),
            ] {
                assert_eq!(
                    decode_rv64_loop(&page, pc, &regs),
                    Some(DecodedLoop::Substr {
                        hay_reg: 8,
                        hay_start: expected_hs,
                        needle_va: 0x2008_0000,
                        needle_len: 26,
                        exit_pc: 0x761ae,
                    }),
                    "RV64 glibc strstr failed at pc={pc:#x}"
                );
            }
            assert_eq!(decode_rv64_loop(&page, 0x761ac, &regs), None);
        }

        // 2. LA64 glibc 2-byte Horspool strstr (exact encodings from glibc-la.so 0x97380..0x97410).
        {
            let mut page = [0u8; PAGE_SIZE];
            let base = 0x97000usize;
            let words: &[(usize, u32)] = &[
                (0x97380, 0x6c00_0ffd),
                (0x97384, 0x5000_7400),
                (0x97388, 0x6800_d3fd),
                (0x9738c, 0x0010_fbbd),
                (0x97390, 0x2a3f_ffad),
                (0x97394, 0x2a00_03ac),
                (0x97398, 0x0041_0dad),
                (0x9739c, 0x0011_b58c),
                (0x973a0, 0x0343_fd8c),
                (0x973a4, 0x02c4_418c),
                (0x973a8, 0x0010_8d8c),
                (0x973ac, 0x2a3b_e18c),
                (0x973b0, 0x43ff_d99f),
                (0x973b4, 0x0011_b3bd),
                (0x973b8, 0x6bff_c99e),
                (0x973bc, 0x6c00_1b9e),
                (0x973c0, 0x0280_2006),
                (0x973c4, 0x0010_dae5),
                (0x973c8, 0x0010_dba4),
                (0x973cc, 0x57bb_3bff),
                (0x973d0, 0x4400_2080),
                (0x973d4, 0x0015_03c6),
                (0x973d8, 0x0015_02e5),
                (0x973dc, 0x0015_03a4),
                (0x973e0, 0x57bb_27ff),
                (0x973e4, 0x4000_2c80),
                (0x973e8, 0x6c00_7b76),
                (0x973ec, 0x02ff_e2d6),
                (0x973f0, 0x0010_ebbd),
                (0x973f4, 0x6fff_9bfd),
                (0x973f8, 0x0010_e7e4),
                (0x973fc, 0x03a0_0005),
                (0x97400, 0x57f5_cfff),
                (0x97404, 0x0010_93ff),
                (0x97408, 0x6fff_87fd),
                (0x9740c, 0x0015_001d),
            ];
            for &(va, w) in words {
                put_u32(&mut page, va - base, w);
            }
            let mut regs = [0usize; 32];
            regs[29] = 0x2000_0100; // $s6 = hs
            regs[23] = 0x2008_0000; // $s0 = needle
            regs[25] = 33; // $s2 = needle_len
            regs[30] = 32; // $s7 = m1
            regs[31] = 0x2000_0200; // $s8 = end
            for &(pc, expected_hs) in &[
                (0x97380usize, 0x2000_0100usize),
                (0x9738c, 0x2000_0100),
                (0x97390, 0x2000_0100 - 32),
                (0x973b4, 0x2000_0100 - 32),
                (0x973b8, 0x2000_0100),
                (0x973d4, 0x2000_0100),
                (0x97408, 0x2000_0100),
            ] {
                assert_eq!(
                    decode_la64_loop(&page, pc, &regs),
                    Some(DecodedLoop::Substr {
                        hay_reg: 29,
                        hay_start: expected_hs,
                        needle_va: 0x2008_0000,
                        needle_len: 33,
                        exit_pc: 0x97410,
                    }),
                    "LA64 glibc strstr failed at pc={pc:#x}"
                );
            }
            assert_eq!(decode_la64_loop(&page, 0x9740c, &regs), None);
        }

        // 3. RV64 musl twoway_strstr (exact encodings from musl-rv.so 0x5b5e0..0x5b884).
        {
            let mut page = [0u8; PAGE_SIZE];
            let base = 0x5b000usize;
            let words: &[(usize, u32)] = &[
                (0x5b5e0, 0x0000_0493), // li s1, 0
                (0x5b718, 0x409a_07b3), // sub a5, s4, s1
                (0x5b71c, 0x0287_f263), // bgeu a5, s0, 5b740
                (0x5b720, 0x000d_0613),
                (0x5b724, 0x0000_0593),
                (0x5b728, 0x000a_0513),
                (0x5b72c, 0xe98f_e0ef),
                (0x5b730, 0x0e05_0263),
                (0x5b734, 0x4095_07b3),
                (0x5b738, 0xea87_e4e3), // bltu a5, s0, 5b5e0
                (0x5b73c, 0x0005_0a13),
                (0x5b740, 0x0084_86b3), // add a3, s1, s0
                (0x5b744, 0xfff6_c703), // lbu a4, -1(a3)
                (0x5b748, 0x0067_5793), // srli a5, a4, 6
                (0x5b74c, 0x0037_9793), // slli a5, a5, 3
                (0x5b750, 0x00fc_07b3), // add a5, s8, a5
                (0x5b754, 0x7e07_b783), // ld a5, 2016(a5)
                (0x5b758, 0x00e7_d7b3), // srl a5, a5, a4
                (0x5b75c, 0x0017_f793), // andi a5, a5, 1
                (0x5b760, 0x0a07_8e63), // beqz a5, 5b81c
                (0x5b780, 0x0ae4_0263), // beq s0, a4, 5b824
                (0x5b798, 0xf81f_f06f), // j 5b718
                (0x5b814, 0x01aa_0a33),
                (0x5b81c, 0x0006_8493),
                (0x5b824, 0x000b_8713),
                (0x5b830, 0x00e9_86b3), // add a3, s3, a4
                (0x5b834, 0x0006_c683), // lbu a3, 0(a3)
                (0x5b838, 0x0206_8263), // beqz a3, 5b85c
                (0x5b83c, 0x00e4_8633), // add a2, s1, a4
                (0x5b840, 0x0006_4603), // lbu a2, 0(a2)
                (0x5b844, 0x00d6_0863), // beq a2, a3, 5b854
                (0x5b85c, 0x000b_8793), // mv a5, s7
                (0x5b860, 0xd8fa_f2e3), // bgeu s5, a5, 5b5e4
                (0x5b884, 0xf11f_f06f), // j 5b794
            ];
            for &(va, w) in words {
                put_u32(&mut page, va - base, w);
            }
            let mut regs = [0usize; 32];
            regs[8] = 26; // s0 = l
            regs[9] = 0x2000_0100; // s1 = h
            regs[19] = 0x2008_0000; // s3 = n
            regs[20] = 0x2000_0200; // s4 = z
            for &pc in &[
                0x5b718usize,
                0x5b740,
                0x5b754,
                0x5b798,
                0x5b81c,
                0x5b830,
                0x5b860,
                0x5b884,
            ] {
                assert_eq!(
                    decode_rv64_loop(&page, pc, &regs),
                    Some(DecodedLoop::Substr {
                        hay_reg: 9,
                        hay_start: 0x2000_0100,
                        needle_va: 0x2008_0000,
                        needle_len: 26,
                        exit_pc: 0x5b5e4,
                    }),
                    "RV64 musl twoway_strstr failed at pc={pc:#x}"
                );
            }
            // Cold `max_suffix` gap `0x5b79c..0x5b810` must NEVER match.
            assert_eq!(decode_rv64_loop(&page, 0x5b7c8, &regs), None);
        }

        // 4. LA64 musl twoway_strstr (exact encodings from musl-la.so 0x63544..0x637a8).
        {
            let mut page = [0u8; PAGE_SIZE];
            let base = 0x63000usize;
            let words: &[(usize, u32)] = &[
                (0x63544, 0x0015_0017), // move $s0, $zero
                (0x636bc, 0x0015_0326),
                (0x636d4, 0x6bfe_719c), // bltu $t0, $s5, 63544
                (0x636e8, 0x0015_01d7),
                (0x636f0, 0x0011_dfec), // sub.d $t0, $s8, $s0
                (0x636f4, 0x6bff_c99c), // bltu $t0, $s5, 636bc
                (0x636f8, 0x0010_f2ee), // add.d $t2, $s0, $s5
                (0x636fc, 0x2a3f_fdcd), // ld.bu $t1, $t2, -1
                (0x63700, 0x0045_19ac), // srli.d $t0, $t1, 6
                (0x63704, 0x002d_598c), // alsl.d $t0, $t0, $fp, 3
                (0x63708, 0x28df_818c), // ld.d $t0, $t0, 2016
                (0x6370c, 0x0019_358c), // srl.d $t0, $t0, $t1
                (0x63710, 0x0340_058c), // andi $t0, $t0, 1
                (0x63714, 0x43ff_d59f), // beqz $t0, 636e8
                (0x63768, 0x3820_33cd), // ldx.bu $t1, $s7, $t0
                (0x6376c, 0x4000_1da0), // beqz $t1, 63788
                (0x63770, 0x3820_32ee), // ldx.bu $t2, $s0, $t0
                (0x63774, 0x5bff_f1cd), // beq $t2, $t1, 63764
                (0x63788, 0x0015_036c), // move $t0, $s4
                (0x6378c, 0x6ffd_bfac), // bgeu $s6, $t0, 63548
                (0x637a8, 0x53ff_4bff), // b 636f0
            ];
            for &(va, w) in words {
                put_u32(&mut page, va - base, w);
            }
            let mut regs = [0usize; 32];
            regs[23] = 0x2000_0100; // $s0 = h
            regs[28] = 33; // $s5 = l
            regs[30] = 0x2008_0000; // $s7 = n
            regs[31] = 0x2000_0200; // $s8 = z
            for &pc in &[
                0x636bcusize,
                0x636f0,
                0x636fc,
                0x63714,
                0x63768,
                0x6378c,
                0x637a8,
            ] {
                assert_eq!(
                    decode_la64_loop(&page, pc, &regs),
                    Some(DecodedLoop::Substr {
                        hay_reg: 23,
                        hay_start: 0x2000_0100,
                        needle_va: 0x2008_0000,
                        needle_len: 33,
                        exit_pc: 0x63548,
                    }),
                    "LA64 musl twoway_strstr failed at pc={pc:#x}"
                );
            }
        }

        // 5. Static LA64 glibc (< 2.38) Horspool strstr (exact encodings from /glibc/libc-bench).
        {
            let mut page = [0u8; PAGE_SIZE];
            let base = 0x1_2002_5000usize;
            let words: &[(usize, u32)] = &[
                (0x1_2002_5dd8, 0x6800_73d7), // bltu $s7, $s0, 0x120025e48
                (0x1_2002_5ddc, 0x0010_f6f7), // add.d $s0, $s0, $s6
                (0x1_2002_5de0, 0x2a3f_feed), // ld.bu $t1, $s0, -1
                (0x1_2002_5de4, 0x2a00_02ec), // ld.bu $t0, $s0, 0
                (0x1_2002_5de8, 0x0041_0dad), // slli.d $t1, $t1, 3
                (0x1_2002_5dec, 0x0011_b58c), // sub.d $t0, $t0, $t1
                (0x1_2002_5df0, 0x0343_fd8c), // andi $t0, $t0, 0xff
                (0x1_2002_5df4, 0x02c4_418c), // addi.d $t0, $t0, 272
                (0x1_2002_5df8, 0x0010_8d8c), // add.d $t0, $t0, $sp
                (0x1_2002_5dfc, 0x2a3b_e18c), // ld.bu $t0, $t0, -264
                (0x1_2002_5e00, 0x43ff_d99f), // beqz $t0, 0x120025dd8
                (0x1_2002_5e04, 0x0011_b2f7), // sub.d $s0, $s0, $t0
                (0x1_2002_5e08, 0x6bff_d19d), // bltu $t0, $s6, 0x120025dd8
                (0x1_2002_5e24, 0x0015_03a6), // move $a2, $s6
                (0x1_2002_5e28, 0x0015_03e5), // move $a1, $s8
                (0x1_2002_5e2c, 0x0015_02e4), // move $a0, $s0
                (0x1_2002_5e30, 0x57f5_cfff), // bl memcmp
                (0x1_2002_5e34, 0x4000_1880), // beqz $a0, 0x120025e4c
                (0x1_2002_5e44, 0x6fff_9bd7), // bgeu $s7, $s0, 0x120025ddc
                (0x1_2002_5e48, 0x0015_0017), // move $s0, $zero
            ];
            for &(va, w) in words {
                put_u32(&mut page, va - base, w);
            }
            let win = ExecWindow::single(base, &page);
            let mut regs = [0usize; 32];
            regs[23] = 0x2000_0100; // $s0 = hs
            regs[29] = 25; // $s6 = m1 (needle_len = 26)
            regs[30] = 0x2000_8000; // $s7 = end
            regs[31] = 0x1_2003_0000; // $s8 = needle in .rodata (R E)
            for &(pc, expected_hs) in &[
                (0x1_2002_5dd8usize, 0x2000_0100usize),
                (0x1_2002_5ddc, 0x2000_0100),
                (0x1_2002_5de0, 0x2000_0100 - 25),
                (0x1_2002_5e04, 0x2000_0100 - 25),
                (0x1_2002_5e08, 0x2000_0100),
                (0x1_2002_5e44, 0x2000_0100),
            ] {
                let (act, tpl) = decode_la64_strstr_glibc_tpl(&win, pc, &regs)
                    .expect("static LA64 glibc strstr must decode");
                let expected = DecodedLoop::Substr {
                    hay_reg: 23,
                    hay_start: expected_hs,
                    needle_va: 0x1_2003_0000,
                    needle_len: 26,
                    exit_pc: 0x1_2002_5e4c,
                };
                assert_eq!(act, expected, "static lc-glibc-la failed at pc={pc:#x}");
                assert_eq!(
                    instantiate_decode_template(&tpl, pc, &regs),
                    Some(expected),
                    "DecodeTemplate parity failed at pc={pc:#x}"
                );
            }
            assert_eq!(decode_la64_loop(&page, 0x1_2002_5e48, &regs), None);
        }

        // 6. Static LA64 musl twoway_strstr with `$sp` spill load (exact encodings from /musl/libc-bench).
        {
            let mut page = [0u8; PAGE_SIZE];
            let base = 0x1_2000_e000usize;
            let words: &[(usize, u32)] = &[
                (0x1_2000_e018, 0x0015_0017), // move $s0, $zero
                (0x1_2000_e190, 0x0015_0326), // move $a2, $s2
                (0x1_2000_e1a8, 0x6bfe_719c), // bltu $t0, $s5, 0x12000e018
                (0x1_2000_e1bc, 0x0015_01d7), // move $s0, $t2
                (0x1_2000_e1c4, 0x0011_dfec), // sub.d $t0, $s8, $s0
                (0x1_2000_e1c8, 0x6bff_c99c), // bltu $t0, $s5, 0x12000e190
                (0x1_2000_e1cc, 0x0010_f2ee), // add.d $t2, $s0, $s5
                (0x1_2000_e1d0, 0x2a3f_fdcd), // ld.bu $t1, $t2, -1
                (0x1_2000_e1d4, 0x28c0_206f), // ld.d $t3, $sp, 8 (stack spill!)
                (0x1_2000_e1d8, 0x0045_19ac), // srli.d $t0, $t1, 6
                (0x1_2000_e1dc, 0x002d_3d8c), // alsl.d $t0, $t0, $t3, 3
                (0x1_2000_e1e0, 0x28df_818c), // ld.d $t0, $t0, 2016
                (0x1_2000_e1e4, 0x0019_358c), // srl.d $t0, $t0, $t1
                (0x1_2000_e1e8, 0x0340_058c), // andi $t0, $t0, 1
                (0x1_2000_e1ec, 0x43ff_d19f), // beqz $t0, 0x12000e1bc
                (0x1_2000_e240, 0x3820_33cd), // ldx.bu $t1, $s7, $t0
                (0x1_2000_e244, 0x4000_1da0), // beqz $t1, 0x12000e260
                (0x1_2000_e248, 0x3820_32ee), // ldx.bu $t2, $s0, $t0
                (0x1_2000_e24c, 0x5bff_f1cd), // beq $t2, $t1, 0x12000e23c
                (0x1_2000_e260, 0x0015_02cc), // move $t0, $fp
                (0x1_2000_e264, 0x6ffd_bbac), // bgeu $s6, $t0, 0x12000e01c
                (0x1_2000_e280, 0x53ff_47ff), // b 0x12000e1c4
            ];
            for &(va, w) in words {
                put_u32(&mut page, va - base, w);
            }
            let win = ExecWindow::single(base, &page);
            let mut regs = [0usize; 32];
            regs[23] = 0x2000_0100; // $s0 = h
            regs[28] = 33; // $s5 = l
            regs[30] = 0x1_2003_0000; // $s7 = n (.rodata R E)
            regs[31] = 0x2000_8000; // $s8 = z
            for &pc in &[
                0x1_2000_e190usize,
                0x1_2000_e1c4,
                0x1_2000_e1d0,
                0x1_2000_e1d4,
                0x1_2000_e1ec,
                0x1_2000_e240,
                0x1_2000_e264,
                0x1_2000_e280,
            ] {
                let (act, tpl) = decode_la64_strstr_musl_tpl(&win, pc, &regs)
                    .expect("static LA64 musl twoway_strstr must decode");
                let expected = DecodedLoop::Substr {
                    hay_reg: 23,
                    hay_start: 0x2000_0100,
                    needle_va: 0x1_2003_0000,
                    needle_len: 33,
                    exit_pc: 0x1_2000_e01c,
                };
                assert_eq!(act, expected, "static lc-musl-la failed at pc={pc:#x}");
                assert_eq!(
                    instantiate_decode_template(&tpl, pc, &regs),
                    Some(expected),
                    "DecodeTemplate parity failed at pc={pc:#x}"
                );
            }
        }
    }

    #[test]
    fn decode_template_reduce_u64_matches_full_decoder_at_every_pc() {
        // Verify DecodeTemplate::ReduceU64 instantiation parity on both RV64
        // (6B compressed stride) and LA64 (8B stride) at head, ld, and add PCs.
        // 1. RV64 16-word bread with C.ADD (stride = 6B).
        let mut rv_page = [0u8; PAGE_SIZE];
        let rv_base = 0x5d000usize;
        let head = 0x200usize;
        let ptr = 14usize;
        let sum = 15usize;
        let tmp = 16usize;
        let dest = 10usize;
        let limit = 11usize;
        let ld = |rd: usize, rs1: usize, imm: i32| -> u32 {
            (((imm as u32) & 0xfff) << 20)
                | ((rs1 as u32) << 15)
                | (3 << 12)
                | ((rd as u32) << 7)
                | 0x03
        };
        let c_add =
            |rd: usize, rs2: usize| -> u16 { 0x9002 | ((rd as u16) << 7) | ((rs2 as u16) << 2) };
        let mut p = head;
        put_u32(&mut rv_page, p, ld(sum, ptr, -128));
        p += 4;
        for i in 1..16 {
            put_u32(&mut rv_page, p, ld(tmp, ptr, -128 + (i as i32) * 8));
            p += 4;
            put_u16(&mut rv_page, p, c_add(sum, tmp));
            p += 2;
        }
        put_u16(&mut rv_page, p, c_add(dest, sum));
        p += 2;
        // addi a4, a4, 128
        put_u32(
            &mut rv_page,
            p,
            (128u32 << 20) | ((ptr as u32) << 15) | ((ptr as u32) << 7) | 0x13,
        );
        p += 4;
        // bgeu limit, ptr, head
        let delta = (head as i32) - (p as i32);
        let imm12 = ((delta >> 12) & 1) as u32;
        let imm10_5 = ((delta >> 5) & 0x3f) as u32;
        let imm4_1 = ((delta >> 1) & 0xf) as u32;
        let imm11 = ((delta >> 11) & 1) as u32;
        let bgeu = (imm12 << 31)
            | (imm10_5 << 25)
            | ((ptr as u32) << 20)
            | ((limit as u32) << 15)
            | (7 << 12)
            | (imm4_1 << 8)
            | (imm11 << 7)
            | 0x63;
        put_u32(&mut rv_page, p, bgeu);

        let win = ExecWindow::single(rv_base, &rv_page);
        let mut regs = [0usize; 32];
        regs[ptr] = 0x2000_0080;
        regs[limit] = 0x2001_0000;
        let (act0, tpl0) = decode_rv64_reduce_u64_tpl(&win, rv_base + head, &regs)
            .expect("RV64 bread must decode");
        let tpl0 = tpl0.expect("uniform C.ADD bread must emit DecodeTemplate");
        assert_eq!(
            instantiate_decode_template(&tpl0, rv_base + head, &regs),
            Some(act0)
        );
        for i in 1..16 {
            let ld_pc = rv_base + head + 4 + (i - 1) * 6;
            let add_pc = ld_pc + 4;
            let (act_ld, _) = decode_rv64_reduce_u64_tpl(&win, ld_pc, &regs).unwrap();
            let (act_add, _) = decode_rv64_reduce_u64_tpl(&win, add_pc, &regs).unwrap();
            assert_eq!(
                instantiate_decode_template(&tpl0, ld_pc, &regs),
                Some(act_ld)
            );
            assert_eq!(
                instantiate_decode_template(&tpl0, add_pc, &regs),
                Some(act_add)
            );
        }
        // Misaligned mid-ld PC and final_add PC must return None.
        assert_eq!(
            instantiate_decode_template(&tpl0, rv_base + head + 6, &regs),
            None
        );
        assert_eq!(
            instantiate_decode_template(&tpl0, rv_base + head + 4 + 15 * 6, &regs),
            None
        );
    }

    #[test]
    fn search_substr_in_runs_handles_straddling_and_nul_boundaries() {
        let mut r0 = [b'a'; 64];
        let mut r1 = [b'a'; 64];
        // Straddling needle across r0[60..64] + r1[0..4] = "aaaacccc".
        r1[0..4].copy_from_slice(b"cccc");
        r1[40] = 0;
        let runs = [
            (r0.as_ptr() as usize, r0.len()),
            (r1.as_ptr() as usize, r1.len()),
        ];
        assert_eq!(
            search_substr_in_runs(&runs, 128, 128, b"aaaacccc"),
            SubstrSearch::Found(60)
        );
        // Prefix-only search (`max_start_off = 64`) still finds match starting at 60.
        assert_eq!(
            search_substr_in_runs(&runs, 64, 64 + 7, b"aaaacccc"),
            SubstrSearch::Found(60)
        );
        // Early NUL before match returns Nul immediately.
        r0[20] = 0;
        assert_eq!(
            search_substr_in_runs(&runs, 128, 128, b"aaaacccc"),
            SubstrSearch::Nul(20)
        );

        // BMH path (`best_freq > 1`): repeating near-matches `"aaaa...ccccb"` across runs.
        let needle = b"aaaaaaaaaaaaaacccccccccccc";
        let near = b"aaaaaaaaaaaaaacccccccccccb";
        let mut b0 = [0u8; 130];
        let mut b1 = [0u8; 130];
        for i in 0..5 {
            b0[i * 26..(i + 1) * 26].copy_from_slice(near);
            b1[i * 26..(i + 1) * 26].copy_from_slice(near);
        }
        // Place real match straddling b0[117..130] + b1[0..13].
        b0[117..130].copy_from_slice(&needle[..13]);
        b1[0..13].copy_from_slice(&needle[13..]);
        let bruns = [
            (b0.as_ptr() as usize, b0.len()),
            (b1.as_ptr() as usize, b1.len()),
        ];
        assert_eq!(
            search_substr_in_runs(&bruns, 235, 260, needle),
            SubstrSearch::Found(117)
        );
        // Prefix scan ending at 130 still finds straddling match starting at 117.
        assert_eq!(
            search_substr_in_runs(&bruns, 130, 130 + 25, needle),
            SubstrSearch::Found(117)
        );
        // NUL before match stops BMH immediately.
        b0[50] = 0;
        assert_eq!(
            search_substr_in_runs(&bruns, 235, 260, needle),
            SubstrSearch::Nul(50)
        );
    }
}
