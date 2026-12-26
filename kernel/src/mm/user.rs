//! Restricted, independently owned user address space.
//!
//! Each process owns its mapping records; eager fork copies private memory
//! while the parent is inactive. Scheduling and files belong elsewhere.
//! User windows occupy disjoint ranges of the low half. Admission to a window
//! does not let user mappings replace any copied kernel leaf.
//!
//! Invariants:
//!
//! - Every user mapping carries the user bit. Kernel mappings keep `U=0`, so
//!   user mode can never reach kernel code, data, stacks or page tables.
//! - The space owns its tables and private frames, or holds explicit canonical
//!   file-page leases. The kernel half
//!   is a copy that shares the kernel's data frames without owning them, so
//!   dropping the space never releases a kernel frame.
//! - User memory is reachable only through [`UserAddressSpace::copy_from_user`]
//!   and [`UserAddressSpace::copy_to_user`]. Both translate every page and
//!   check the permission bits before touching physical memory, so a user
//!   pointer never becomes a Rust slice.
//! - Physical addresses are only dereferenced through [`super::phys`], and only
//!   for owned pool RAM or complete canonical file pages in the reserved
//!   identity-mapped kernel heap (the unsafe shared-map caller vouches for it).

use super::owned::{FramePool, OwnedFrames};
use super::paging::{
    Format, Mapping, PageError, PageTables, Permissions, TableStore, VirtAddr, PAGE_SIZE,
};
use super::phys::{self, IdentityRam};
use super::PhysAddr;
use alloc::rc::Rc;
use core::sync::atomic::{AtomicU16, AtomicUsize, Ordering};

/// Single-hart pending VA range for targeted LA64 demand-fault `invtlb 0x5`.
/// Stored globally instead of per `UserAddressSpace` (0 bytes per process slot).
static PENDING_VA_ASID: AtomicU16 = AtomicU16::new(0);
static PENDING_VA_LO: AtomicUsize = AtomicUsize::new(0);
static PENDING_VA_HI: AtomicUsize = AtomicUsize::new(0);

#[cfg(any(target_arch = "loongarch64", target_arch = "riscv64"))]
#[inline]
fn record_pending_va_flush_for(asid: u16, lo: usize, hi: usize) -> bool {
    // At most 32 × 8 KiB dual-page STLB slots (`invtlb 0x5`) on LoongArch64
    // (avoiding full-ASID STLB flushes and software refill storms on 64K..256K
    // `munmap`s) or 16 × 4 KiB targeted `sfence.vma` on RISC-V 64.
    #[cfg(target_arch = "loongarch64")]
    const MAX_TARGETED_VA_FLUSH: usize = 256 * 1024;
    #[cfg(target_arch = "riscv64")]
    const MAX_TARGETED_VA_FLUSH: usize = 64 * 1024;
    if hi.saturating_sub(lo) > MAX_TARGETED_VA_FLUSH {
        if PENDING_VA_ASID.load(Ordering::Relaxed) == asid {
            PENDING_VA_ASID.store(0, Ordering::Relaxed);
        }
        return false;
    }
    let cur = PENDING_VA_ASID.load(Ordering::Relaxed);
    if cur == 0 {
        PENDING_VA_LO.store(lo, Ordering::Relaxed);
        PENDING_VA_HI.store(hi, Ordering::Relaxed);
        PENDING_VA_ASID.store(asid, Ordering::Relaxed);
        true
    } else if cur == asid {
        let new_lo = PENDING_VA_LO.load(Ordering::Relaxed).min(lo);
        let new_hi = PENDING_VA_HI.load(Ordering::Relaxed).max(hi);
        if new_hi.saturating_sub(new_lo) > MAX_TARGETED_VA_FLUSH {
            PENDING_VA_ASID.store(0, Ordering::Relaxed);
            false
        } else {
            PENDING_VA_LO.store(new_lo, Ordering::Relaxed);
            PENDING_VA_HI.store(new_hi, Ordering::Relaxed);
            true
        }
    } else {
        false
    }
}

#[inline]
fn take_pending_va_flush_for(asid: u16) -> Option<(usize, usize)> {
    if asid != 0 && PENDING_VA_ASID.load(Ordering::Relaxed) == asid {
        PENDING_VA_ASID.store(0, Ordering::Relaxed);
        Some((
            PENDING_VA_LO.load(Ordering::Relaxed),
            PENDING_VA_HI.load(Ordering::Relaxed),
        ))
    } else {
        None
    }
}

#[inline]
fn clear_pending_va_flush_for(asid: u16) {
    if asid != 0 && PENDING_VA_ASID.load(Ordering::Relaxed) == asid {
        PENDING_VA_ASID.store(0, Ordering::Relaxed);
    }
}
use alloc::boxed::Box;
use alloc::vec::Vec;

#[path = "user_store.rs"]
mod store;
use store::{
    AnonVma, AnonVmas, AuxVmas, PageChunks, RoVma, RoVmas, SharedFileVma, SharedFileVmas,
    CHUNK_MASK, CHUNK_SIZE,
};

#[path = "user_vm.rs"]
mod vm;
pub use vm::{MemoryBacking, MAX_MAP_BYTES, MMAP_BASE};

/// Lowest user virtual address.
///
/// Page zero stays unmapped on purpose: a null dereference must fault instead
/// of silently reading the program image.
pub const USER_VA_START: usize = 0x1000;

/// Exclusive upper bound of the low user window and the initial stack top.
pub const USER_VA_END: usize = 0x4000_0000;

/// Fixed-address LoongArch ELF code and data can use this second window.
/// The gap containing the kernel image and MMIO remains outside user ranges.
pub const EXTRA_USER_WINDOW: Option<(usize, usize)> = if cfg!(target_arch = "loongarch64") {
    Some((0x1_0000_0000, 0x1_4000_0000))
} else {
    None
};

fn user_window_end(address: usize) -> Option<usize> {
    if (USER_VA_START..USER_VA_END).contains(&address) {
        Some(USER_VA_END)
    } else {
        EXTRA_USER_WINDOW
            .filter(|&(start, end)| (start..end).contains(&address))
            .map(|(_, end)| end)
    }
}

/// The largest number of bytes that the heap of a user program may hold.
///
/// The heap is a finite resource of this stage: a program may grow it by at
/// most this many bytes. The bound keeps a user program from asking for more
/// memory than the kernel is willing to map, and it keeps the heap away from
/// the user stack.
pub const MAX_STACK_BYTES: usize = 8 * 1024 * 1024;
pub const STACK_GROW_LOW: usize = USER_VA_END - MAX_STACK_BYTES;
pub const MAX_HEAP_BYTES: usize = 64 * 1024 * 1024;

/// Shared read-only 4 KiB-aligned zero page used by express kernel reads of
/// unmaterialized demand-zero user pages (`AnonVma` / `UserFrame::Reserved`),
/// keeping bit 0 clear (`0`) so it is strictly read-only in express page caches.
#[repr(C, align(4096))]
pub struct AlignedZeroPage(pub [u8; PAGE_SIZE]);

pub static DEMAND_ZERO_PAGE: AlignedZeroPage = AlignedZeroPage([0u8; PAGE_SIZE]);

/// Return true iff `ptr` points inside [`DEMAND_ZERO_PAGE`].
#[inline(always)]
pub fn is_demand_zero_ptr(ptr: *const u8) -> bool {
    let base = core::ptr::addr_of!(DEMAND_ZERO_PAGE.0) as usize;
    (ptr as usize).wrapping_sub(base) < PAGE_SIZE
}

/// The number of pages that the heap of a user program may hold.
pub const MAX_HEAP_PAGES: usize = MAX_HEAP_BYTES / PAGE_SIZE;

/// The exclusive upper bound of the heap that starts at `start`.
///
/// The heap ends below the page of the user stack, so the heap and the stack
/// can never overlap, and it ends at most [`MAX_HEAP_BYTES`] above its start.
pub fn heap_limit(start: usize) -> Option<usize> {
    let window_end = user_window_end(start)?;
    let heap_end = if window_end == USER_VA_END {
        USER_VA_END - PAGE_SIZE
    } else {
        window_end
    };
    let wanted = start.checked_add(MAX_HEAP_BYTES)?;
    Some(wanted.min(heap_end))
}

/// Reasons a user address or range can be rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserError {
    BackingIo,
    /// Shared file mapping lacks write access on its original descriptor.
    AccessDenied,
    /// The address or the range lies outside the user window.
    OutOfRange,
    /// The range length overflowed the address space.
    Overflow,
    /// No mapping covers the address.
    NotMapped,
    /// The mapping is not readable.
    NotReadable,
    /// The mapping is not writable.
    NotWritable,
    /// The mapping is not reachable from user mode.
    NotUser,
    /// A device mapping was requested for user memory.
    DeviceMapping,
    /// The address is already mapped.
    AlreadyMapped,
    /// The frame pool could not provide a frame.
    NoFrames,
    /// The kernel allocator could not reserve memory for the heap.
    OutOfMemory,
    /// The heap and the page tables disagree about a page.
    ///
    /// This is a fault of the kernel and not of the user program: the heap
    /// owns a frame that the page tables do not point at. The frame stays
    /// with its page, because the page may still be mapped.
    HeapInvariant,
    /// A page-table operation failed.
    Page(PageError),
}

/// The first page boundary at or above `address`.
fn page_ceil(address: usize) -> usize {
    address.next_multiple_of(PAGE_SIZE)
}

/// Check that `[address, address + length)` lies inside one user window.
///
/// A zero length is accepted as long as the address itself is inside the
/// window; the caller decides separately whether a zero length touches memory.
pub fn validate_user_range(address: usize, length: usize) -> Result<(), UserError> {
    let window_end = user_window_end(address).ok_or(UserError::OutOfRange)?;
    let end = address.checked_add(length).ok_or(UserError::Overflow)?;
    if end > window_end {
        return Err(UserError::OutOfRange);
    }
    Ok(())
}

#[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
#[derive(Clone, Copy)]
struct RecentOwnedCache {
    owner_ptr: usize,
    pages_ptr: usize,
    pages_len: usize,
    addrs: [usize; 4],
}

#[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
struct RecentOwnedCell(core::cell::UnsafeCell<RecentOwnedCache>);

// SAFETY: bare-metal kernel executes `OwnedTableStore` methods strictly on the
// sole hart with interrupts disabled (`SIE=0` / `CRMD.IE=0`); no nested trap or
// concurrent thread accesses `RECENT_OWNED`.
#[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
unsafe impl Sync for RecentOwnedCell {}

#[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
static RECENT_OWNED: RecentOwnedCell =
    RecentOwnedCell(core::cell::UnsafeCell::new(RecentOwnedCache {
        owner_ptr: 0,
        pages_ptr: 0,
        pages_len: 0,
        addrs: [usize::MAX; 4],
    }));

/// Table storage that owns every table page it hands out.
///
/// The kernel root keeps its tables for the whole boot. A finite user address
/// space must not: its tables are released together with the space, and only
/// the tables it allocated itself are ever released.
struct OwnedTableStore<'pool, 'storage> {
    pool: &'pool FramePool<'storage>,
    ram: &'pool IdentityRam,
    pages: Vec<OwnedFrames<'pool, 'storage>>,
    /// Host-test per-instance 4-entry MRU cache; on bare-metal rv64/la64 this
    /// lives in `.bss` (`RECENT_OWNED`, invalidated on `Drop`) so 512 empty
    /// `Process` slots pay zero inline bytes.
    #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
    recent_owned: core::cell::Cell<[usize; 4]>,
    /// True once immutable kernel page-table subtrees above `USER_VA_END` have
    /// been shared into this space; permits read-only traversal of kernel
    /// table frames in `pool` while `write` still strictly requires `owns()`.
    borrowed_kernel: bool,
    #[cfg(feature = "user-probe")]
    allocation_budget: Option<usize>,
}

#[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
impl Drop for OwnedTableStore<'_, '_> {
    #[inline]
    fn drop(&mut self) {
        let me = self as *const Self as usize;
        let p_ptr = self.pages.as_ptr() as usize;
        // SAFETY: sole hart with interrupts disabled; runs before `self.pages`
        // frees its backing buffer, invalidating both address and buffer tags.
        unsafe {
            let slot = &mut *RECENT_OWNED.0.get();
            if slot.owner_ptr == me || slot.pages_ptr == p_ptr {
                slot.owner_ptr = 0;
            }
        }
    }
}

impl<'pool, 'storage> OwnedTableStore<'pool, 'storage> {
    fn new(pool: &'pool FramePool<'storage>, ram: &'pool IdentityRam) -> Self {
        Self {
            pool,
            ram,
            pages: Vec::new(),
            #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
            recent_owned: core::cell::Cell::new([usize::MAX; 4]),
            borrowed_kernel: false,
            #[cfg(feature = "user-probe")]
            allocation_budget: None,
        }
    }

    #[inline(always)]
    fn push_recent_owned(&self, addr: usize) {
        #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
        {
            let me = self as *const Self as usize;
            let p_ptr = self.pages.as_ptr() as usize;
            let p_len = self.pages.len();
            // SAFETY: sole hart with interrupts disabled; exclusive writer.
            unsafe {
                let slot = &mut *RECENT_OWNED.0.get();
                if slot.owner_ptr == me && slot.pages_ptr == p_ptr && slot.pages_len == p_len {
                    let a = slot.addrs;
                    slot.addrs = [addr, a[0], a[1], a[2]];
                } else {
                    *slot = RecentOwnedCache {
                        owner_ptr: me,
                        pages_ptr: p_ptr,
                        pages_len: p_len,
                        addrs: [addr, usize::MAX, usize::MAX, usize::MAX],
                    };
                }
            }
        }
        #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
        {
            let c = self.recent_owned.get();
            self.recent_owned.set([addr, c[0], c[1], c[2]]);
        }
    }

    #[inline(always)]
    fn push_recent_owned_after_alloc(&self, addr: usize, prev_ptr: usize, prev_len: usize) {
        #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
        {
            let me = self as *const Self as usize;
            let p_ptr = self.pages.as_ptr() as usize;
            let p_len = self.pages.len();
            // SAFETY: sole hart with interrupts disabled; `allocate_table` only
            // appends to `self.pages`, so prior cached frames remain owned.
            unsafe {
                let slot = &mut *RECENT_OWNED.0.get();
                if slot.owner_ptr == me && slot.pages_ptr == prev_ptr && slot.pages_len == prev_len
                {
                    let a = slot.addrs;
                    slot.pages_ptr = p_ptr;
                    slot.pages_len = p_len;
                    slot.addrs = [addr, a[0], a[1], a[2]];
                } else {
                    *slot = RecentOwnedCache {
                        owner_ptr: me,
                        pages_ptr: p_ptr,
                        pages_len: p_len,
                        addrs: [addr, usize::MAX, usize::MAX, usize::MAX],
                    };
                }
            }
        }
        #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
        {
            let _ = (prev_ptr, prev_len);
            self.push_recent_owned(addr);
        }
    }

    #[inline(never)]
    fn owns_slow(&self, addr: usize) -> bool {
        if self.pages.iter().any(|page| page.address().0 == addr) {
            self.push_recent_owned(addr);
            true
        } else {
            false
        }
    }

    #[inline(always)]
    fn owns(&self, table: PhysAddr) -> bool {
        let addr = table.0;
        #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
        {
            let me = self as *const Self as usize;
            let p_ptr = self.pages.as_ptr() as usize;
            let p_len = self.pages.len();
            // SAFETY: sole hart with interrupts disabled; no concurrent mutator.
            let c = unsafe { *RECENT_OWNED.0.get() };
            if c.owner_ptr == me && c.pages_ptr == p_ptr && c.pages_len == p_len {
                let a = c.addrs;
                if a[0] == addr || a[1] == addr || a[2] == addr || a[3] == addr {
                    return true;
                }
            }
        }
        #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
        {
            let c = self.recent_owned.get();
            if c[0] == addr || c[1] == addr || c[2] == addr || c[3] == addr {
                return true;
            }
        }
        self.owns_slow(addr)
    }

    fn can_read(&self, table: PhysAddr) -> bool {
        self.owns(table) || (self.borrowed_kernel && self.pool.contains_frame(table))
    }
}

impl TableStore for OwnedTableStore<'_, '_> {
    fn allocate_table(&mut self) -> Result<PhysAddr, PageError> {
        #[cfg(feature = "user-probe")]
        if let Some(budget) = self.allocation_budget.as_mut() {
            if *budget == 0 {
                return Err(PageError::NoFrames);
            }
            *budget -= 1;
        }
        // The room for the entry is reserved before the frame is taken, so a
        // user program cannot make the kernel allocator run out of memory.
        // The list only grows with the page tables of the space, so the
        // reservation is bounded by the address space.
        let prev_ptr = self.pages.as_ptr() as usize;
        let prev_len = self.pages.len();
        self.pages
            .try_reserve(1)
            .map_err(|_| PageError::OutOfMemory)?;
        let pool = self.pool;
        let owned = pool.allocate().ok_or(PageError::NoFrames)?;
        let address = owned.address();
        // SAFETY: the frame was just allocated from the pool, so it is RAM
        // owned by this handle, and the marker vouches for the identity
        // mapping of that RAM.
        unsafe { phys::zero_identity(self.ram, address, PAGE_SIZE) };
        self.pages.push(owned);
        self.push_recent_owned_after_alloc(address.0, prev_ptr, prev_len);
        Ok(address)
    }

    fn read(&self, table: PhysAddr, index: usize) -> Result<u64, PageError> {
        if index >= 512 || !self.can_read(table) {
            return Err(PageError::InvalidTable);
        }
        // SAFETY: the table page is owned by this store, so it stays mapped and
        // no other agent changes it; the slot index stays inside the page, and
        // the marker vouches for the identity mapping of that RAM.
        Ok(unsafe { phys::read_u64(self.ram, PhysAddr(table.0 + index * 8)) })
    }

    fn write(&mut self, table: PhysAddr, index: usize, value: u64) -> Result<(), PageError> {
        if index >= 512 || !self.owns(table) {
            return Err(PageError::InvalidTable);
        }
        // SAFETY: as above; one CPU owns the change and interrupts stay
        // disabled.
        unsafe { phys::write_u64(self.ram, PhysAddr(table.0 + index * 8), value) };
        Ok(())
    }
}

impl OwnedTableStore<'_, '_> {
    #[inline]
    pub(super) fn verify_owned_table(&self, table: PhysAddr) -> Result<(), PageError> {
        if self.owns(table) {
            Ok(())
        } else {
            Err(PageError::InvalidTable)
        }
    }

    /// Read one PTE slot from a page table whose ownership was already verified
    /// via [`Self::verify_owned_table`].
    ///
    /// # Safety
    /// Caller must ensure `self.owns(table)` and `index < 512`. Sole hart, SIE=0.
    #[inline]
    pub(super) unsafe fn read_slot_verified(&self, table: PhysAddr, index: usize) -> u64 {
        debug_assert!(index < 512 && self.owns(table));
        // SAFETY: caller verified `self.owns(table)` and `index < 512`.
        unsafe { phys::read_u64(self.ram, PhysAddr(table.0 + index * 8)) }
    }

    /// Write one PTE slot in a page table whose ownership was already verified
    /// via [`Self::verify_owned_table`].
    ///
    /// # Safety
    /// Caller must ensure `self.owns(table)` and `index < 512`. Sole hart, SIE=0.
    #[inline]
    pub(super) unsafe fn write_slot_verified(&mut self, table: PhysAddr, index: usize, value: u64) {
        debug_assert!(index < 512 && self.owns(table));
        // SAFETY: caller verified `self.owns(table)` and `index < 512`.
        unsafe { phys::write_u64(self.ram, PhysAddr(table.0 + index * 8), value) };
    }

    /// Clear one PTE slot in a page table whose ownership was already verified
    /// via [`Self::verify_owned_table`].
    ///
    /// # Safety
    /// Caller must ensure `self.owns(table)` and `index < 512`. Sole hart, SIE=0.
    #[inline(always)]
    pub(super) unsafe fn clear_slot_verified(&mut self, table: PhysAddr, index: usize) {
        // SAFETY: table ownership verified by caller, `index < 512`, RAM identity-mapped.
        unsafe { phys::write_u64(self.ram, PhysAddr(table.0 + index * 8), 0) };
    }

    /// Return the direct-mapped base pointer to the 512-entry `u64` table page
    /// whose ownership was already verified via [`Self::verify_owned_table`].
    ///
    /// # Safety
    /// Caller must ensure `self.owns(table)`, keep all accesses within
    /// `0..512`, and run on the sole hart with SIE=0 while this space's root is
    /// inactive (or publish a compiler fence before resuming user mode).
    #[inline(always)]
    pub(super) unsafe fn table_ptr_verified(&mut self, table: PhysAddr) -> *mut u64 {
        debug_assert!(self.owns(table));
        let _ = self.ram;
        phys::phys_to_virt(table) as *mut u64
    }

    /// Read-only raw pointer to an owned 512-entry page table whose ownership
    /// was already verified via [`Self::verify_owned_table`].
    ///
    /// # Safety
    /// Caller must have verified `self.owns(table)` and must only perform
    /// in-bounds reads (`0..512`) while no concurrent mutation modifies `table`.
    #[inline(always)]
    pub(super) unsafe fn table_ptr_const_verified(&self, table: PhysAddr) -> *const u64 {
        debug_assert!(self.owns(table));
        let _ = self.ram;
        phys::phys_to_virt(table) as *const u64
    }
}

/// The policy that decides which user page encodings are accepted.
///
/// The strict policy is the default of this kernel: a user page is readable,
/// writable or executable, but never writable and executable at the same
/// time. The permissive policy exists only for an explicit user program
/// loading policy, because Linux style user programs may request such a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserPagePolicy {
    /// The default policy: a writable and executable page is rejected.
    Strict,
    /// An explicit loading policy: a writable and executable user page is
    /// accepted.
    AllowWritableExecutable,
}

/// What a change of the break did.
///
/// The caller needs the difference: only a change of the mapping needs the
/// translation cache to be invalidated before the retired frames are
/// released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeapChange {
    /// The break was moved to a new address.
    Changed {
        /// The new break.
        break_address: usize,
    },
    /// The request asked for the break that is already in place.
    Unchanged {
        /// The break, which did not move.
        break_address: usize,
    },
    /// The request was refused before anything changed.
    Refused {
        /// The unchanged break.
        break_address: usize,
        /// Why the request was refused.
        error: UserError,
    },
    /// The request was rolled back.
    ///
    /// The mapping changed during the attempt and was restored, so the
    /// translation cache still has to be invalidated. The break and the
    /// content are the old ones.
    RolledBack {
        /// The unchanged break.
        break_address: usize,
        /// Why the attempt failed.
        error: UserError,
    },
}

/// Data ownership is explicit: private pool frames copy on fork (or share
/// read-only via `Cow` until either side writes); canonical file pages clone
/// their lease and shared anonymous pages clone their `Rc` handle to the same
/// pool frame. `Reserved` backs private anonymous `PROT_NONE` regions with
/// zero physical frames until `protect_region` enables access.
enum UserFrame<'pool, 'storage> {
    Private(OwnedFrames<'pool, 'storage>),
    Cow(Rc<OwnedFrames<'pool, 'storage>>),
    Reserved,
    Shared(crate::fs::ramfs::SharedFilePage),
    SharedAnon(Rc<OwnedFrames<'pool, 'storage>>),
}
impl UserFrame<'_, '_> {
    fn address(&self) -> Option<PhysAddr> {
        match self {
            Self::Private(f) => Some(f.address()),
            Self::Cow(f) => Some(f.address()),
            Self::Reserved => None,
            // SAFETY: only unsafe map_region creates this variant after its
            // identity-heap guarantee. Owner stays alive with this record.
            Self::Shared(p) => Some(unsafe { p.identity_address() }),
            Self::SharedAnon(f) => Some(f.address()),
        }
    }
    fn may_write(&self) -> bool {
        match self {
            Self::Private(_) | Self::Cow(_) | Self::Reserved | Self::SharedAnon(_) => true,
            Self::Shared(p) => p.writable,
        }
    }
}

/// Owns the backing of a shared futex word while it is queued. Holding a
/// lease does not add or change a user mapping.
#[derive(Clone)]
pub enum SharedFutexPage<'pool, 'storage> {
    File(crate::fs::ramfs::SharedFilePage),
    Anonymous(Rc<OwnedFrames<'pool, 'storage>>),
}

/// One mapped page of the user heap.
struct UserPage<'pool, 'storage> {
    /// The virtual address of the page.
    address: usize,
    /// A private frame, shared-file owner, or shared-anonymous owner; never a bare physical pointer.
    frame: UserFrame<'pool, 'storage>,
    /// Desired access, retained even when PROT_NONE has no hardware leaf.
    permissions: Permissions,
    /// File pages wholly beyond EOF fault instead of becoming anonymous zeros.
    beyond_eof: bool,
    /// Private anonymous zero-fill page eligible for `MADV_DONTNEED`.
    anonymous: bool,
    /// True iff a hardware leaf PTE for `address` is currently installed in `self.tables`.
    mapped: bool,
    /// True iff this page is currently pinned in `VmLck` via `mlock`/`mlock2`/`mlockall`.
    locked: bool,
    /// True iff `mlock2(..., MLOCK_ONFAULT)` or `mlockall(MCL_ONFAULT)` should lock on fault.
    lock_onfault: bool,
}

/// The heap of a user program.
///
/// The heap grows upwards from the end of the program image. The break is a
/// byte address, exactly like the raw system call reports it, while the pages
/// that back the heap are whole pages: a break inside a page keeps that page
/// mapped.
///
/// The heap owns its frames. A page that leaves the heap is not released
/// right away: its frame is moved into the retired list, and the caller
/// releases the retired frames only after the architecture has invalidated the
/// translation cache. A stale entry could otherwise still reach a frame that
/// the pool has handed out again.
pub struct UserHeap<'pool, 'storage> {
    /// The first byte of the heap, page aligned.
    start: usize,
    /// The break: the first byte above the heap that the program may use.
    break_address: usize,
    /// The exclusive upper bound of the heap.
    limit: usize,
    /// The mapped pages of the heap, in address order.
    pages: Vec<UserPage<'pool, 'storage>>,
    /// The frames of the pages that left the heap.
    ///
    /// They wait here until the caller releases them after the translation
    /// cache has been invalidated.
    retired: Vec<UserFrame<'pool, 'storage>>,
}

impl<'pool, 'storage> UserHeap<'pool, 'storage> {
    /// Create a heap that starts at `start` and ends before `limit`.
    ///
    /// The room for the pages is reserved here, so that the growth path of the
    /// heap never has to grow a vector on behalf of a user program.
    fn new(start: usize, limit: usize) -> Result<Self, UserError> {
        if start % PAGE_SIZE != 0 {
            return Err(UserError::OutOfRange);
        }
        if limit <= start {
            return Err(UserError::OutOfRange);
        }
        if validate_user_range(start, limit - start).is_err() {
            return Err(UserError::OutOfRange);
        }
        // The heap must stay below the page of the user stack, so the two can
        // never overlap, and it must stay inside the bound of this stage.
        let stack_page = USER_VA_END
            .checked_sub(PAGE_SIZE)
            .ok_or(UserError::OutOfRange)?;
        if start < USER_VA_END && limit > stack_page {
            return Err(UserError::OutOfRange);
        }
        let length = limit - start;
        if length > MAX_HEAP_BYTES {
            return Err(UserError::OutOfRange);
        }
        // The number of pages is rounded up, and it must stay inside the
        // bound as well.
        let pages = length.div_ceil(PAGE_SIZE);
        if pages > MAX_HEAP_PAGES {
            return Err(UserError::OutOfRange);
        }
        let pages = Vec::new();
        let retired = Vec::new();
        Ok(Self {
            start,
            break_address: start,
            limit,
            pages,
            retired,
        })
    }

    /// The current break.
    pub fn break_address(&self) -> usize {
        self.break_address
    }

    /// The first byte of the heap.
    pub fn start(&self) -> usize {
        self.start
    }

    /// The exclusive upper bound of the heap.
    pub fn limit(&self) -> usize {
        self.limit
    }
}

#[cfg(target_os = "none")]
const SOFT_TLB_SLOTS: usize = 64;

#[cfg(target_os = "none")]
#[derive(Clone, Copy)]
struct SoftTlbEntry {
    tag: u64,
    va: usize,
    pa_word: usize,
}

#[cfg(target_os = "none")]
struct SoftTlbCell(core::cell::UnsafeCell<[SoftTlbEntry; SOFT_TLB_SLOTS]>);

// SAFETY: bare-metal kernel runs on a single hart with interrupts disabled
// whenever `UserAddressSpace` methods execute; no nested trap accesses this table.
#[cfg(target_os = "none")]
unsafe impl Sync for SoftTlbCell {}

#[cfg(target_os = "none")]
static SOFT_TLB: SoftTlbCell = SoftTlbCell(core::cell::UnsafeCell::new(
    [SoftTlbEntry {
        tag: 0,
        va: usize::MAX,
        pa_word: 0,
    }; SOFT_TLB_SLOTS],
));

static NEXT_TLB_TAG: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);

#[inline(always)]
fn alloc_tlb_tag() -> u64 {
    NEXT_TLB_TAG.fetch_add(1, core::sync::atomic::Ordering::Relaxed)
}

#[inline(always)]
fn soft_tlb_lookup(tag: u64, page_va: usize) -> Option<usize> {
    #[cfg(target_os = "none")]
    {
        let slot = ((page_va >> 12) ^ (tag as usize)) & (SOFT_TLB_SLOTS - 1);
        // SAFETY: sole hart with interrupts disabled; no concurrent mutator.
        let entry = unsafe { (*SOFT_TLB.0.get())[slot] };
        if entry.tag == tag && entry.va == page_va {
            return Some(entry.pa_word);
        }
        None
    }
    #[cfg(not(target_os = "none"))]
    {
        let _ = (tag, page_va);
        None
    }
}

#[inline(always)]
fn soft_tlb_insert(tag: u64, page_va: usize, pa_word: usize) {
    #[cfg(target_os = "none")]
    {
        let slot = ((page_va >> 12) ^ (tag as usize)) & (SOFT_TLB_SLOTS - 1);
        // SAFETY: sole hart with interrupts disabled; exclusive writer.
        unsafe {
            (*SOFT_TLB.0.get())[slot] = SoftTlbEntry {
                tag,
                va: page_va,
                pa_word,
            };
        }
    }
    #[cfg(not(target_os = "none"))]
    {
        let _ = (tag, page_va, pa_word);
    }
}

/// A user address space with its own root and its own table pages.
pub struct UserAddressSpace<'pool, 'storage> {
    tables: PageTables,
    store: OwnedTableStore<'pool, 'storage>,
    /// 2 MiB L0-aligned chunks holding materialized or non-anonymous pages
    /// (never `UserFrame::Reserved`).
    pages: PageChunks<'pool, 'storage>,
    /// Sorted, non-overlapping, coalesced intervals backing private anonymous
    /// mappings outside `self.heap`.
    anon_vmas: AnonVmas,
    /// Next hint cursor inside `[MMAP_BASE, STACK_GROW_LOW)` for non-fixed `mmap`.
    mmap_cursor: usize,
    /// Current count of resident (`!beyond_eof && !Reserved`) pages across
    /// `self.pages` and `self.heap`, maintained in O(1).
    resident_pages: u32,
    /// High-water mark of resident user pages at committed mapping boundaries.
    peak_resident_pages: u32,
    /// Installed signal-restorer trampoline VA (`0` when absent; packed as
    /// `usize` so `aux_vmas` adds zero inline size to `UserAddressSpace`).
    signal_restorer: usize,
    /// Compact O(1) auxiliary VMAs (`MAP_SHARED` RAM files + immutable RO ELF
    /// segments), lazily boxed on first use.
    aux_vmas: Option<Box<AuxVmas<'pool, 'storage>>>,
    /// The heap of the program, if it has one (boxed so unused Process slots pay 8 B).
    heap: Option<Box<UserHeap<'pool, 'storage>>>,
    /// How many heap requests were refused.
    refused_breaks: u32,
    /// True when a PTE in this space was modified while its roots may remain
    /// cached in `ActiveRoots` (e.g., COW downgrade or write-fault resolution).
    tlb_dirty: bool,
    /// Monotone flag set when any `MAP_SHARED` file page (`UserFrame::Shared`)
    /// is mapped in this address space. When false (the common case), direct
    /// user-slice I/O skips the `owned_page` binary search.
    pub(super) has_shared_file_pages: bool,
    /// Monotone flag set when any `MAP_SHARED | MAP_ANONYMOUS` or SysV shm page
    /// (`UserFrame::SharedAnon`) is mapped in this address space.
    pub(super) has_shared_anon_pages: bool,
    /// Set by `mlockall(MCL_FUTURE)`, cleared by `munlockall()` and across `fork`.
    pub(super) mlock_future: bool,
    /// True when `mlockall(MCL_FUTURE | MCL_ONFAULT)` is active.
    pub(super) mlock_future_onfault: bool,
    /// Monotone hint set once `mlock`/`mlockall` has locked any page in this
    /// address space (cleared on `munlockall` and `fork`), allowing `madvise`
    /// to skip locked-page scans in the 99.9% unlocked case.
    pub(super) ever_locked: bool,
    /// Hardware ASID tag (`1..=max_asid`; `0` = unassigned) and allocation
    /// generation for TLB-preserving context switches in `ActiveRoots`.
    asid: u16,
    asid_gen: u16,
    /// Last observed user stack pointer, used to allow kernel `copy_to_user`
    /// to fault in unmapped stack pages above `current_sp - PAGE_SIZE` (matching
    /// Linux `expand_stack()` when user code passes a fresh stack buffer to I/O).
    current_sp: usize,
    /// Unique monotonic tag identifying this space's valid entries in the
    /// single-hart bare-metal 64-entry software micro-TLB (`SOFT_TLB`).
    /// Bumped in O(1) by `clear_tlb_cache()` whenever any PTE is unmapped,
    /// downgraded (COW/mprotect), remapped, or replaced — keeping
    /// `UserAddressSpace` compact (8 B instead of per-process arrays).
    tlb_tag: core::cell::Cell<u64>,
    /// True once `resolve_private_read_page` has handed out [`DEMAND_ZERO_PAGE`]
    /// to caller express caches; cleared on the next demand materialization via
    /// `clear_demand_zero_cache_if_needed()` so workloads that never read
    /// unmaterialized zero pages (`libcbench` `b_malloc_big`/`b_pthread_*`) do
    /// not invalidate `SOFT_TLB` or `EXPRESS_ASM_CTX` on every demand fault.
    has_cached_demand_zero: core::cell::Cell<bool>,
    /// The number of frames that the space may still take.
    ///
    /// The budget exists for the directed probe: it makes the failure of an
    /// allocation reachable without taking the memory of the machine. It is
    /// a controlled injection and not a real exhaustion.
    #[cfg(feature = "user-probe")]
    frame_budget: Option<usize>,
    /// Whether the next removal of a heap page fails on purpose.
    ///
    /// The probe injects this failure, so that the error path of the removal
    /// is reachable without breaking an invariant.
    #[cfg(feature = "user-probe")]
    fail_next_unmap: bool,
    #[cfg(feature = "user-probe")]
    vm_table_budget: Option<usize>,
}

impl Drop for UserAddressSpace<'_, '_> {
    #[inline]
    fn drop(&mut self) {
        crate::loop_offload::invalidate_space(self.tables.roots()[0].0);
    }
}

/// Backing source for [`UserAddressSpace::map_segment_pages_cached`] and
/// [`UserAddressSpace::map_file_private_direct`], allowing a single borrowed
/// filesystem + page-cache adapter to serve cache hits without allocating a
/// frame and fall back to direct fills on cache misses.
pub trait SegmentPageSource<'pool, 'storage, E> {
    fn try_cached(&mut self, va: usize) -> Result<Option<Rc<OwnedFrames<'pool, 'storage>>>, E>;
    fn fill_private(&mut self, va: usize, frame: PhysAddr) -> Result<(), E>;
}

/// Backing source for [`UserAddressSpace::map_file_private_direct`].
pub trait PrivateFileSource<'pool, 'storage> {
    fn try_cached(
        &mut self,
        position: u64,
    ) -> Result<Option<Rc<OwnedFrames<'pool, 'storage>>>, UserError>;
    fn read_at(&mut self, position: u64, dst: &mut [u8]) -> Result<(), UserError>;
}

impl<'pool, 'storage> UserAddressSpace<'pool, 'storage> {
    /// Create an empty user address space.
    ///
    /// The space starts without any mapping; the caller must publish the
    /// kernel half before switching to it. `ram` vouches for the identity
    /// mapping of the frames the pool hands out.
    pub fn new(
        format: Format,
        pool: &'pool FramePool<'storage>,
        ram: &'pool IdentityRam,
    ) -> Result<Self, UserError> {
        let mut store = OwnedTableStore::new(pool, ram);
        let tables = PageTables::new(format, &mut store).map_err(UserError::Page)?;
        Ok(Self {
            tables,
            store,
            pages: PageChunks::new(),
            anon_vmas: AnonVmas::new(),
            mmap_cursor: MMAP_BASE,
            resident_pages: 0,
            peak_resident_pages: 0,
            signal_restorer: 0,
            aux_vmas: None,
            heap: None,
            refused_breaks: 0,
            tlb_dirty: false,
            asid: 0,
            asid_gen: 0,
            has_shared_file_pages: false,
            has_shared_anon_pages: false,
            mlock_future: false,
            mlock_future_onfault: false,
            ever_locked: false,
            current_sp: 0,
            tlb_tag: core::cell::Cell::new(alloc_tlb_tag()),
            has_cached_demand_zero: core::cell::Cell::new(false),
            #[cfg(feature = "user-probe")]
            frame_budget: None,
            #[cfg(feature = "user-probe")]
            fail_next_unmap: false,
            #[cfg(feature = "user-probe")]
            vm_table_budget: None,
        })
    }

    /// Construct a new user address space with kernel mappings applied in O(1)
    /// from a pre-captured [`crate::paging::KernelSharePlan`], borrowing `PGDH`
    /// on `LoongArch48` without allocating a duplicate high-half root frame.
    pub fn new_sharing_kernel(
        plan: &crate::paging::KernelSharePlan,
        pool: &'pool FramePool<'storage>,
        ram: &'pool IdentityRam,
    ) -> Result<Self, UserError> {
        let mut store = OwnedTableStore::new(pool, ram);
        let mut tables =
            PageTables::new_with_shared_high(plan.format(), &mut store, plan.borrowed_high_root())
                .map_err(UserError::Page)?;
        tables
            .apply_kernel_share(&mut store, plan)
            .map_err(UserError::Page)?;
        store.borrowed_kernel = true;
        Ok(Self {
            tables,
            store,
            pages: PageChunks::new(),
            anon_vmas: AnonVmas::new(),
            mmap_cursor: MMAP_BASE,
            resident_pages: 0,
            peak_resident_pages: 0,
            signal_restorer: 0,
            aux_vmas: None,
            heap: None,
            refused_breaks: 0,
            tlb_dirty: false,
            asid: 0,
            asid_gen: 0,
            has_shared_file_pages: false,
            has_shared_anon_pages: false,
            mlock_future: false,
            mlock_future_onfault: false,
            ever_locked: false,
            current_sp: 0,
            tlb_tag: core::cell::Cell::new(alloc_tlb_tag()),
            has_cached_demand_zero: core::cell::Cell::new(false),
            #[cfg(feature = "user-probe")]
            frame_budget: None,
            #[cfg(feature = "user-probe")]
            fail_next_unmap: false,
            #[cfg(feature = "user-probe")]
            vm_table_budget: None,
        })
    }

    /// Publish the kernel half of `kernel_tables` into this space.
    ///
    /// The copy shares the kernel's data frames and keeps their `U=0` bits, so
    /// user mode still cannot reach them. Only the table pages are new and they
    /// belong to this space.
    pub fn share_kernel_half(
        &mut self,
        kernel_tables: &PageTables,
        kernel_store: &impl TableStore,
    ) -> Result<(), UserError> {
        self.tables
            .share_kernel_mappings(&mut self.store, kernel_tables, kernel_store, USER_VA_END)
            .map_err(UserError::Page)?;
        self.store.borrowed_kernel = true;
        Ok(())
    }

    #[inline]
    pub fn pool(&self) -> &'pool FramePool<'storage> {
        self.store.pool
    }

    #[inline]
    pub fn ram(&self) -> &'pool IdentityRam {
        self.store.ram
    }

    pub fn peak_resident_pages(&self) -> usize {
        self.peak_resident_pages as usize
    }

    /// Return the already-installed signal restorer trampoline VA, if any.
    #[inline]
    pub fn signal_restorer(&self) -> Option<usize> {
        (self.signal_restorer != 0).then_some(self.signal_restorer)
    }

    #[inline]
    fn shared_vmas_ref(&self) -> Option<&SharedFileVmas> {
        self.aux_vmas
            .as_deref()
            .map(|a| &a.shared)
            .filter(|s| !s.is_empty())
    }

    #[inline]
    fn ro_vmas_ref(&self) -> Option<&RoVmas<'pool, 'storage>> {
        self.aux_vmas
            .as_deref()
            .map(|a| &a.ro)
            .filter(|r| !r.is_empty())
    }

    #[inline]
    fn ensure_aux_vmas(&mut self) -> Result<&mut AuxVmas<'pool, 'storage>, UserError> {
        if self.aux_vmas.is_none() {
            let boxed = Box::try_new(AuxVmas::new()).map_err(|_| UserError::OutOfMemory)?;
            self.aux_vmas = Some(boxed);
        }
        Ok(self.aux_vmas.as_deref_mut().expect("initialized aux_vmas"))
    }

    #[inline]
    pub(super) fn has_shared_vmas(&self) -> bool {
        self.shared_vmas_ref().is_some()
    }

    #[inline]
    pub(super) fn has_ro_vmas(&self) -> bool {
        self.ro_vmas_ref().is_some()
    }

    #[inline]
    pub(super) fn has_aux_vmas(&self) -> bool {
        self.aux_vmas.as_deref().is_some_and(|a| !a.is_empty())
    }

    #[inline]
    pub(super) fn aux_vmas_total_pages(&self) -> usize {
        self.aux_vmas
            .as_deref()
            .map_or(0, |a| a.shared.total_pages() + a.ro.total_pages())
    }

    #[inline]
    pub(super) fn shared_vmas_range_free(&self, start: usize, end: usize) -> bool {
        self.shared_vmas_ref()
            .is_none_or(|s| s.range_free(start, end))
    }

    #[inline]
    pub(super) fn ro_vmas_range_free(&self, start: usize, end: usize) -> bool {
        self.ro_vmas_ref().is_none_or(|r| r.range_free(start, end))
    }

    #[inline]
    pub(super) fn aux_vmas_range_free(&self, start: usize, end: usize) -> bool {
        self.aux_vmas
            .as_deref()
            .is_none_or(|a| a.shared.range_free(start, end) && a.ro.range_free(start, end))
    }

    /// Whether this address space may represent immutable read-only ELF
    /// segments as compact [`RoVma`] records.
    #[inline]
    pub fn can_map_ro_segment(&self) -> bool {
        !self.eager_anonymous() && !self.use_shadow_tables() && !self.mlock_future
    }

    #[inline(always)]
    pub fn has_any_shared_pages(&self) -> bool {
        self.has_shared_file_pages || self.has_shared_anon_pages
    }

    #[inline]
    fn is_shared_file_page(&self, page_va: usize) -> bool {
        self.has_shared_file_pages
            && (self
                .owned_page(page_va)
                .is_some_and(|p| matches!(p.frame, UserFrame::Shared(_)))
                || self
                    .shared_vmas_ref()
                    .is_some_and(|s| s.find(page_va).is_some()))
    }

    /// Return whether this space has any pending full-ASID or targeted-VA TLB
    /// invalidation (read-only check for in-trap direct switch eligibility).
    #[inline]
    pub fn needs_tlb_flush(&self) -> bool {
        self.tlb_dirty || (self.asid != 0 && PENDING_VA_ASID.load(Ordering::Relaxed) == self.asid)
    }

    /// Return and clear whether any PTE in this space was mutated in place
    /// since the last TLB flush (e.g., COW downgrade or break).
    pub fn take_tlb_dirty(&mut self) -> bool {
        if self.tlb_dirty {
            self.tlb_dirty = false;
            clear_pending_va_flush_for(self.asid);
            true
        } else {
            false
        }
    }

    /// Return and clear any pending VA range `[lo, hi]` needing targeted
    /// demand-fault TLB invalidation (LA64 8 KiB dual-page STLB slots).
    pub fn take_pending_va_flush(&mut self) -> Option<(usize, usize)> {
        take_pending_va_flush_for(self.asid)
    }

    #[cfg(any(target_arch = "loongarch64", target_arch = "riscv64"))]
    pub(super) fn record_va_flush(&mut self, lo: usize, hi: usize) {
        if self.tlb_dirty || self.asid == 0 {
            return;
        }
        if !record_pending_va_flush_for(self.asid, lo, hi) {
            self.tlb_dirty = true;
        }
    }

    pub fn mark_tlb_dirty(&mut self) {
        self.tlb_dirty = true;
        clear_pending_va_flush_for(self.asid);
        self.clear_tlb_cache();
    }

    #[inline]
    pub(super) fn clear_tlb_cache(&self) {
        self.tlb_tag.set(alloc_tlb_tag());
    }

    #[inline(always)]
    fn clear_demand_zero_cache_if_needed(&self) {
        if self.has_cached_demand_zero.get() {
            self.has_cached_demand_zero.set(false);
            self.clear_tlb_cache();
        }
    }

    #[inline(always)]
    fn lookup_tlb_cache(&self, page_va: usize) -> Option<usize> {
        soft_tlb_lookup(self.tlb_tag.get(), page_va)
    }

    #[inline(always)]
    fn insert_tlb_cache(&self, page_va: usize, pa_word: usize) {
        soft_tlb_insert(self.tlb_tag.get(), page_va, pa_word);
    }

    /// Return the `IdentityRam` token vouching for this space's direct-mapped RAM.
    #[inline]
    pub fn identity_ram(&self) -> IdentityRam {
        *self.store.ram
    }

    /// Borrow `count` contiguous 4 KiB private/COW pages starting at page-aligned
    /// `address` as read-only COW references for zero-copy loopback stream transfer.
    ///
    /// Returns `Ok(false)` without mutating anything if any page is not a
    /// materialized readable `Private`/`Cow` page in `self.pages` or `self.heap`.
    /// When `Private` pages are upgraded to `Cow`, their hardware PTEs are
    /// downgraded read-only and `self.tlb_dirty` is set (caller must flush TLB
    /// before resuming user mode).
    ///
    /// # Safety
    /// Every pushed `Rc<OwnedFrames<'static, 'static>>` must be dropped before
    /// the `FramePool` backing `self` drops (upheld for family-scoped sockets
    /// owned inside `process::run`).
    pub unsafe fn try_borrow_cow_pages(
        &mut self,
        address: usize,
        count: usize,
        out: &mut alloc::collections::VecDeque<Rc<OwnedFrames<'static, 'static>>>,
    ) -> Result<bool, UserError> {
        if count == 0 || address & (PAGE_SIZE - 1) != 0 || self.use_shadow_tables() {
            return Ok(false);
        }
        let in_heap = self
            .heap
            .as_ref()
            .and_then(|h| h.pages.binary_search_by_key(&address, |p| p.address).ok());
        if let Some(start_idx) = in_heap {
            let slice = &self.heap.as_ref().expect("heap").pages;
            if start_idx + count > slice.len() {
                return Ok(false);
            }
            for i in 0..count {
                let p = &slice[start_idx + i];
                if p.address != address + i * PAGE_SIZE
                    || !p.visible()
                    || !p.permissions.read
                    || p.beyond_eof
                    || !matches!(p.frame, UserFrame::Private(_) | UserFrame::Cow(_))
                {
                    return Ok(false);
                }
            }
            out.try_reserve(count).map_err(|_| UserError::OutOfMemory)?;
            let pages_mut =
                &mut self.heap.as_mut().expect("heap").pages[start_idx..start_idx + count];
            let mut downgraded = false;
            for page in pages_mut.iter_mut() {
                let rc: Rc<OwnedFrames<'pool, 'storage>> = match &page.frame {
                    UserFrame::Cow(rc) => Rc::clone(rc),
                    UserFrame::Private(_) => {
                        let mut slot = Rc::<OwnedFrames<'pool, 'storage>>::try_new_uninit()
                            .map_err(|_| UserError::OutOfMemory)?;
                        let phys = page.frame.address().ok_or(UserError::HeapInvariant)?;
                        if page.mapped && page.permissions.write {
                            let ro_perms = Permissions {
                                write: false,
                                ..page.permissions
                            };
                            self.tables
                                .remap_page(&mut self.store, VirtAddr(page.address), phys, ro_perms)
                                .map_err(UserError::Page)?;
                            downgraded = true;
                        }
                        let UserFrame::Private(owned) =
                            core::mem::replace(&mut page.frame, UserFrame::Reserved)
                        else {
                            unreachable!("matched Private");
                        };
                        Rc::get_mut(&mut slot)
                            .expect("unique uninit rc")
                            .write(owned);
                        // SAFETY: `slot` was just initialized with `owned`.
                        let rc = unsafe { slot.assume_init() };
                        page.frame = UserFrame::Cow(Rc::clone(&rc));
                        rc
                    }
                    _ => unreachable!("pre-checked Private/Cow"),
                };
                // SAFETY: caller upholds that all pushed handles drop before `self`'s
                // `FramePool`; `OwnedFrames` has identical layout for all lifetimes.
                let erased: Rc<OwnedFrames<'static, 'static>> = unsafe { core::mem::transmute(rc) };
                out.push_back(erased);
            }
            if downgraded {
                self.clear_tlb_cache();
                self.tlb_dirty = true;
            }
            return Ok(true);
        }
        // Fast single-chunk contiguous slice path (99.9% of bulk loopback TCP/UDP
        // and pipe transfers): 1 chunk lookup + 1 index lookup instead of O(count)
        // per-page binary searches.
        let chunk_base = address & CHUNK_MASK;
        let last_va = address + (count - 1) * PAGE_SIZE;
        if (last_va & CHUNK_MASK) == chunk_base {
            let Ok(ci) = self.pages.chunk_index(chunk_base) else {
                return Ok(false);
            };
            let chunk_pages = &self.pages.as_slice()[ci].pages;
            let Ok(start_idx) = self.pages.as_slice()[ci].find_index(address) else {
                return Ok(false);
            };
            if start_idx + count > chunk_pages.len()
                || chunk_pages[start_idx + count - 1].address != last_va
            {
                return Ok(false);
            }
            for p in &chunk_pages[start_idx..start_idx + count] {
                if !p.visible()
                    || !p.permissions.read
                    || p.beyond_eof
                    || !matches!(p.frame, UserFrame::Private(_) | UserFrame::Cow(_))
                {
                    return Ok(false);
                }
            }
            out.try_reserve(count).map_err(|_| UserError::OutOfMemory)?;
            let pages_mut = &mut self.pages.as_mut_slice()[ci].pages[start_idx..start_idx + count];
            let mut downgraded = false;
            for page in pages_mut.iter_mut() {
                let rc: Rc<OwnedFrames<'pool, 'storage>> = match &page.frame {
                    UserFrame::Cow(rc) => Rc::clone(rc),
                    UserFrame::Private(_) => {
                        let mut slot = Rc::<OwnedFrames<'pool, 'storage>>::try_new_uninit()
                            .map_err(|_| UserError::OutOfMemory)?;
                        let phys = page.frame.address().ok_or(UserError::HeapInvariant)?;
                        if page.mapped && page.permissions.write {
                            let ro_perms = Permissions {
                                write: false,
                                ..page.permissions
                            };
                            self.tables
                                .remap_page(&mut self.store, VirtAddr(page.address), phys, ro_perms)
                                .map_err(UserError::Page)?;
                            downgraded = true;
                        }
                        let UserFrame::Private(owned) =
                            core::mem::replace(&mut page.frame, UserFrame::Reserved)
                        else {
                            unreachable!("matched Private");
                        };
                        Rc::get_mut(&mut slot)
                            .expect("unique uninit rc")
                            .write(owned);
                        // SAFETY: `slot` was just initialized with `owned`.
                        let rc = unsafe { slot.assume_init() };
                        page.frame = UserFrame::Cow(Rc::clone(&rc));
                        rc
                    }
                    _ => unreachable!("pre-checked Private/Cow"),
                };
                // SAFETY: caller upholds that all pushed handles drop before `self`'s
                // `FramePool`; `OwnedFrames` has identical layout for all lifetimes.
                let erased: Rc<OwnedFrames<'static, 'static>> = unsafe { core::mem::transmute(rc) };
                out.push_back(erased);
            }
            if downgraded {
                self.clear_tlb_cache();
                self.tlb_dirty = true;
            }
            return Ok(true);
        }
        for i in 0..count {
            let va = address + i * PAGE_SIZE;
            let Some(p) = self.pages.get(va) else {
                return Ok(false);
            };
            if !p.visible()
                || !p.permissions.read
                || p.beyond_eof
                || !matches!(p.frame, UserFrame::Private(_) | UserFrame::Cow(_))
            {
                return Ok(false);
            }
        }
        out.try_reserve(count).map_err(|_| UserError::OutOfMemory)?;
        let mut downgraded = false;
        for i in 0..count {
            let va = address + i * PAGE_SIZE;
            let page = self.pages.get_mut(va).expect("pre-checked page");
            let rc: Rc<OwnedFrames<'pool, 'storage>> = match &page.frame {
                UserFrame::Cow(rc) => Rc::clone(rc),
                UserFrame::Private(_) => {
                    let mut slot = Rc::<OwnedFrames<'pool, 'storage>>::try_new_uninit()
                        .map_err(|_| UserError::OutOfMemory)?;
                    let phys = page.frame.address().ok_or(UserError::HeapInvariant)?;
                    if page.mapped && page.permissions.write {
                        let ro_perms = Permissions {
                            write: false,
                            ..page.permissions
                        };
                        self.tables
                            .remap_page(&mut self.store, VirtAddr(page.address), phys, ro_perms)
                            .map_err(UserError::Page)?;
                        downgraded = true;
                    }
                    let UserFrame::Private(owned) =
                        core::mem::replace(&mut page.frame, UserFrame::Reserved)
                    else {
                        unreachable!("matched Private");
                    };
                    Rc::get_mut(&mut slot)
                        .expect("unique uninit rc")
                        .write(owned);
                    // SAFETY: `slot` was just initialized with `owned`.
                    let rc = unsafe { slot.assume_init() };
                    page.frame = UserFrame::Cow(Rc::clone(&rc));
                    rc
                }
                _ => unreachable!("pre-checked Private/Cow"),
            };
            // SAFETY: caller upholds that all pushed handles drop before `self`'s
            // `FramePool`; `OwnedFrames` has identical layout for all lifetimes.
            let erased: Rc<OwnedFrames<'static, 'static>> = unsafe { core::mem::transmute(rc) };
            out.push_back(erased);
        }
        if downgraded {
            self.clear_tlb_cache();
            self.tlb_dirty = true;
        }
        Ok(true)
    }

    /// Install `pages.len()` incoming read-only COW frames from a slice of
    /// `Option<Rc<OwnedFrames>>` (every element `Some`) into contiguous writable
    /// private/COW/reserved user pages starting at page-aligned `address`
    /// (zero-copy `read()` fast path for `lmbench bw_file_rd`).
    ///
    /// Uses tight direct-mapped L0 PTE writes and targeted VA TLB invalidation
    /// (`<= 64 KiB`) so warm code/stack TLB entries stay resident.
    ///
    /// # Safety
    /// Every `Some(rc)` in `pages` must originate from the same `FramePool` as
    /// `self` and outlive `self`.
    pub unsafe fn try_install_cow_slice(
        &mut self,
        address: usize,
        pages: &mut [Option<Rc<OwnedFrames<'static, 'static>>>],
    ) -> Result<bool, UserError> {
        let count = pages.len();
        if count == 0 || address & (PAGE_SIZE - 1) != 0 || self.use_shadow_tables() {
            return Ok(false);
        }
        let is_sv39 = self.tables.format() == crate::paging::Format::Sv39;
        let last_va = address + (count - 1) * PAGE_SIZE;

        // 1. Heap (`brk`) contiguous fast path (glibc `valloc`).
        if let Some(start_idx) = self
            .heap
            .as_ref()
            .and_then(|h| h.pages.binary_search_by_key(&address, |p| p.address).ok())
        {
            let slice = &self.heap.as_ref().expect("heap").pages;
            if start_idx + count > slice.len() {
                return Ok(false);
            }
            let first_perms = slice[start_idx].permissions;
            let mut all_same_mapped = true;
            for (i, p) in slice[start_idx..start_idx + count].iter().enumerate() {
                if p.address != address + i * PAGE_SIZE
                    || !p.permissions.user
                    || p.permissions.device
                    || !p.permissions.write
                    || p.permissions != first_perms
                    || p.beyond_eof
                    || p.locked
                    || !matches!(
                        p.frame,
                        UserFrame::Private(_) | UserFrame::Cow(_) | UserFrame::Reserved
                    )
                {
                    return Ok(false);
                }
                let Some(incoming) = pages[i].as_ref() else {
                    return Ok(false);
                };
                if all_same_mapped {
                    // SAFETY: same `FramePool` lifetime-invariant `Rc` pointer check.
                    let typed: &Rc<OwnedFrames<'pool, 'storage>> =
                        unsafe { &*core::ptr::from_ref(incoming).cast() };
                    if !p.mapped
                        || !matches!(&p.frame, UserFrame::Cow(cur) if Rc::ptr_eq(cur, typed))
                    {
                        all_same_mapped = false;
                    }
                }
            }
            if all_same_mapped {
                return Ok(true);
            }
            let ro_perms = Permissions {
                write: false,
                ..first_perms
            };
            let flags = self
                .tables
                .l0_leaf_flags(ro_perms)
                .map_err(UserError::Page)?;
            let mut added_resident = 0usize;
            let mut changed_lo = usize::MAX;
            let mut changed_hi = 0usize;
            let mut cur_idx = 0usize;
            while cur_idx < count {
                let va = address + cur_idx * PAGE_SIZE;
                let slot = (va >> 12) & 511;
                let batch = (512 - slot).min(count - cur_idx);
                let l0_table = self
                    .tables
                    .ensure_l0_table(&mut self.store, VirtAddr(va))
                    .map_err(UserError::Page)?;
                self.store
                    .verify_owned_table(l0_table)
                    .map_err(UserError::Page)?;
                // SAFETY: `l0_table` verified, `slot + batch <= 512`, sole hart SIE=0.
                let l0_ptr = unsafe { self.store.table_ptr_verified(l0_table) };
                let heap_slice = &mut self.heap.as_mut().expect("heap").pages
                    [start_idx + cur_idx..start_idx + cur_idx + batch];
                for (j, page) in heap_slice.iter_mut().enumerate() {
                    let incoming = pages[cur_idx + j].as_ref().expect("validated Some");
                    // SAFETY: caller guarantees `incoming` belongs to `self`'s `FramePool`.
                    let typed: &Rc<OwnedFrames<'pool, 'storage>> =
                        unsafe { &*core::ptr::from_ref(incoming).cast() };
                    if page.mapped {
                        if let UserFrame::Cow(cur) = &page.frame {
                            if Rc::ptr_eq(cur, typed) {
                                continue;
                            }
                        }
                    }
                    let pa = typed.address().0 as u64;
                    let pte = if is_sv39 {
                        (pa >> 2) | flags
                    } else {
                        pa | flags
                    };
                    // SAFETY: `slot + j < 512` inside verified owned L0 table.
                    unsafe { l0_ptr.add(slot + j).write(pte) };
                    if matches!(page.frame, UserFrame::Reserved) {
                        added_resident += 1;
                    }
                    let owned_incoming = pages[cur_idx + j].take().expect("validated Some");
                    // SAFETY: caller guarantees `owned_incoming` belongs to `self`'s
                    // `FramePool`; `OwnedFrames` has identical layout across lifetimes.
                    let typed_owned: Rc<OwnedFrames<'pool, 'storage>> =
                        unsafe { core::mem::transmute(owned_incoming) };
                    page.mapped = true;
                    page.frame = UserFrame::Cow(typed_owned);
                    changed_lo = changed_lo.min(page.address);
                    changed_hi = changed_hi.max(page.address);
                }
                cur_idx += batch;
            }
            if changed_lo <= changed_hi {
                core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
                self.clear_tlb_cache();
                #[cfg(any(target_arch = "loongarch64", target_arch = "riscv64"))]
                self.record_va_flush(changed_lo, changed_hi);
                #[cfg(not(any(target_arch = "loongarch64", target_arch = "riscv64")))]
                {
                    self.tlb_dirty = true;
                }
            }
            if added_resident != 0 {
                self.resident_pages += added_resident as u32;
                self.record_resident_peak();
            }
            return Ok(true);
        }

        // 2. Single-chunk `self.pages` contiguous fast path (musl `valloc` / `mmap`).
        let chunk_base = address & CHUNK_MASK;
        if (last_va & CHUNK_MASK) == chunk_base {
            if let Ok(ci) = self.pages.chunk_index(chunk_base) {
                if let Ok(start_idx) = self.pages.as_slice()[ci].find_index(address) {
                    let chunk_pages = &self.pages.as_slice()[ci].pages;
                    if start_idx + count <= chunk_pages.len()
                        && chunk_pages[start_idx + count - 1].address == last_va
                    {
                        let first_perms = chunk_pages[start_idx].permissions;
                        let mut all_same_mapped = true;
                        for (i, p) in chunk_pages[start_idx..start_idx + count].iter().enumerate() {
                            if !p.permissions.user
                                || p.permissions.device
                                || !p.permissions.write
                                || p.permissions != first_perms
                                || p.beyond_eof
                                || p.locked
                                || !matches!(p.frame, UserFrame::Private(_) | UserFrame::Cow(_))
                            {
                                return Ok(false);
                            }
                            let Some(incoming) = pages[i].as_ref() else {
                                return Ok(false);
                            };
                            if all_same_mapped {
                                // SAFETY: same `FramePool` lifetime-invariant `Rc` pointer check.
                                let typed: &Rc<OwnedFrames<'pool, 'storage>> =
                                    unsafe { &*core::ptr::from_ref(incoming).cast() };
                                if !p.mapped
                                    || !matches!(&p.frame, UserFrame::Cow(cur) if Rc::ptr_eq(cur, typed))
                                {
                                    all_same_mapped = false;
                                }
                            }
                        }
                        if all_same_mapped {
                            return Ok(true);
                        }
                        let ro_perms = Permissions {
                            write: false,
                            ..first_perms
                        };
                        let flags = self
                            .tables
                            .l0_leaf_flags(ro_perms)
                            .map_err(UserError::Page)?;
                        let l0_table = self
                            .tables
                            .ensure_l0_table(&mut self.store, VirtAddr(address))
                            .map_err(UserError::Page)?;
                        self.store
                            .verify_owned_table(l0_table)
                            .map_err(UserError::Page)?;
                        // SAFETY: single 2 MiB chunk == one L0 table; verified owned.
                        let l0_ptr = unsafe { self.store.table_ptr_verified(l0_table) };
                        let slot = (address >> 12) & 511;
                        let mut changed_lo = usize::MAX;
                        let mut changed_hi = 0usize;
                        let pages_mut =
                            &mut self.pages.as_mut_slice()[ci].pages[start_idx..start_idx + count];
                        for (j, page) in pages_mut.iter_mut().enumerate() {
                            let incoming = pages[j].as_ref().expect("validated Some");
                            // SAFETY: caller guarantees `incoming` belongs to `self`'s `FramePool`.
                            let typed: &Rc<OwnedFrames<'pool, 'storage>> =
                                unsafe { &*core::ptr::from_ref(incoming).cast() };
                            if page.mapped {
                                if let UserFrame::Cow(cur) = &page.frame {
                                    if Rc::ptr_eq(cur, typed) {
                                        continue;
                                    }
                                }
                            }
                            let pa = typed.address().0 as u64;
                            let pte = if is_sv39 {
                                (pa >> 2) | flags
                            } else {
                                pa | flags
                            };
                            // SAFETY: `slot + j < 512` inside verified owned L0 table.
                            unsafe { l0_ptr.add(slot + j).write(pte) };
                            let owned_incoming = pages[j].take().expect("validated Some");
                            // SAFETY: caller guarantees `owned_incoming` belongs to `self`'s
                            // `FramePool`; `OwnedFrames` has identical layout across lifetimes.
                            let typed_owned: Rc<OwnedFrames<'pool, 'storage>> =
                                unsafe { core::mem::transmute(owned_incoming) };
                            page.mapped = true;
                            page.frame = UserFrame::Cow(typed_owned);
                            changed_lo = changed_lo.min(page.address);
                            changed_hi = changed_hi.max(page.address);
                        }
                        if changed_lo <= changed_hi {
                            core::sync::atomic::compiler_fence(
                                core::sync::atomic::Ordering::Release,
                            );
                            self.clear_tlb_cache();
                            #[cfg(any(target_arch = "loongarch64", target_arch = "riscv64"))]
                            self.record_va_flush(changed_lo, changed_hi);
                            #[cfg(not(any(target_arch = "loongarch64", target_arch = "riscv64")))]
                            {
                                self.tlb_dirty = true;
                            }
                        }
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// Install `count` incoming read-only COW frames from `pages[..count]` into
    /// contiguous writable private/COW/reserved user pages starting at page-aligned
    /// `address` (zero-copy loopback receive).
    ///
    /// Steady-state receives of the exact same COW frames into an already-mapped
    /// buffer perform zero PTE edits, zero TLB flushes, and zero byte copies.
    ///
    /// # Safety
    /// Every `Rc` in `pages[..count]` must originate from the same `FramePool`
    /// as `self` and outlive `self` (upheld for family-scoped sockets inside
    /// `process::run`).
    pub unsafe fn try_install_cow_pages(
        &mut self,
        address: usize,
        pages: &alloc::collections::VecDeque<Rc<OwnedFrames<'static, 'static>>>,
        count: usize,
    ) -> Result<bool, UserError> {
        if count == 0
            || count > pages.len()
            || address & (PAGE_SIZE - 1) != 0
            || self.use_shadow_tables()
        {
            return Ok(false);
        }
        let in_heap = self
            .heap
            .as_ref()
            .and_then(|h| h.pages.binary_search_by_key(&address, |p| p.address).ok());
        if let Some(start_idx) = in_heap {
            let slice = &self.heap.as_ref().expect("heap").pages;
            if start_idx + count > slice.len() {
                return Ok(false);
            }
            for i in 0..count {
                let p = &slice[start_idx + i];
                if p.address != address + i * PAGE_SIZE
                    || !p.permissions.user
                    || p.permissions.device
                    || !p.permissions.write
                    || p.beyond_eof
                    || p.locked
                    || !matches!(
                        p.frame,
                        UserFrame::Private(_) | UserFrame::Cow(_) | UserFrame::Reserved
                    )
                {
                    return Ok(false);
                }
            }
            let mut changed = false;
            let mut added_resident = 0usize;
            let pages_mut =
                &mut self.heap.as_mut().expect("heap").pages[start_idx..start_idx + count];
            for (i, page) in pages_mut.iter_mut().enumerate() {
                if page.mapped {
                    continue;
                }
                let incoming: &Rc<OwnedFrames<'static, 'static>> = &pages[i];
                // SAFETY: caller guarantees `incoming` belongs to `self`'s `FramePool`
                // and outlives `self`; layout of `Rc<OwnedFrames>` is lifetime-invariant.
                let typed: &Rc<OwnedFrames<'pool, 'storage>> =
                    unsafe { &*core::ptr::from_ref(incoming).cast() };
                let ro_perms = Permissions {
                    write: false,
                    ..page.permissions
                };
                self.tables
                    .map(
                        &mut self.store,
                        VirtAddr(page.address),
                        typed.address(),
                        PAGE_SIZE,
                        ro_perms,
                    )
                    .map_err(UserError::Page)?;
                page.mapped = true;
                if matches!(page.frame, UserFrame::Reserved) {
                    added_resident += 1;
                }
                page.frame = UserFrame::Cow(Rc::clone(typed));
                changed = true;
            }
            for (i, page) in pages_mut.iter_mut().enumerate() {
                let incoming: &Rc<OwnedFrames<'static, 'static>> = &pages[i];
                // SAFETY: as above.
                let typed: &Rc<OwnedFrames<'pool, 'storage>> =
                    unsafe { &*core::ptr::from_ref(incoming).cast() };
                if let UserFrame::Cow(cur) = &page.frame {
                    if Rc::ptr_eq(cur, typed) {
                        continue;
                    }
                }
                let ro_perms = Permissions {
                    write: false,
                    ..page.permissions
                };
                self.tables
                    .remap_page(
                        &mut self.store,
                        VirtAddr(page.address),
                        typed.address(),
                        ro_perms,
                    )
                    .map_err(UserError::Page)?;
                page.frame = UserFrame::Cow(Rc::clone(typed));
                changed = true;
            }
            if changed {
                self.clear_tlb_cache();
                self.tlb_dirty = true;
            }
            if added_resident != 0 {
                self.resident_pages += added_resident as u32;
                self.record_resident_peak();
            }
            return Ok(true);
        }
        // Fast single-chunk contiguous slice path (99.9% of steady-state bulk
        // loopback TCP/UDP/pipe receives): 1 chunk lookup + 1 index lookup with
        // a single-pass no-op fast exit when all frames already match.
        let chunk_base = address & CHUNK_MASK;
        let last_va = address + (count - 1) * PAGE_SIZE;
        if (last_va & CHUNK_MASK) == chunk_base {
            if let Ok(ci) = self.pages.chunk_index(chunk_base) {
                if let Ok(start_idx) = self.pages.as_slice()[ci].find_index(address) {
                    let chunk_pages = &self.pages.as_slice()[ci].pages;
                    if start_idx + count <= chunk_pages.len()
                        && chunk_pages[start_idx + count - 1].address == last_va
                    {
                        let mut all_same_mapped = true;
                        for (i, p) in chunk_pages[start_idx..start_idx + count].iter().enumerate() {
                            if !p.permissions.user
                                || p.permissions.device
                                || !p.permissions.write
                                || p.beyond_eof
                                || p.locked
                                || !matches!(p.frame, UserFrame::Private(_) | UserFrame::Cow(_))
                            {
                                return Ok(false);
                            }
                            if all_same_mapped {
                                let incoming: &Rc<OwnedFrames<'static, 'static>> = &pages[i];
                                // SAFETY: same `FramePool` lifetime-invariant `Rc` pointer check.
                                let typed: &Rc<OwnedFrames<'pool, 'storage>> =
                                    unsafe { &*core::ptr::from_ref(incoming).cast() };
                                if !p.mapped
                                    || !matches!(&p.frame, UserFrame::Cow(cur) if Rc::ptr_eq(cur, typed))
                                {
                                    all_same_mapped = false;
                                }
                            }
                        }
                        if all_same_mapped {
                            return Ok(true);
                        }
                        let mut changed = false;
                        let pages_mut =
                            &mut self.pages.as_mut_slice()[ci].pages[start_idx..start_idx + count];
                        for (i, page) in pages_mut.iter_mut().enumerate() {
                            if page.mapped {
                                continue;
                            }
                            let incoming: &Rc<OwnedFrames<'static, 'static>> = &pages[i];
                            // SAFETY: caller guarantees `incoming` belongs to `self`'s `FramePool`
                            // and outlives `self`.
                            let typed: &Rc<OwnedFrames<'pool, 'storage>> =
                                unsafe { &*core::ptr::from_ref(incoming).cast() };
                            let ro_perms = Permissions {
                                write: false,
                                ..page.permissions
                            };
                            self.tables
                                .map(
                                    &mut self.store,
                                    VirtAddr(page.address),
                                    typed.address(),
                                    PAGE_SIZE,
                                    ro_perms,
                                )
                                .map_err(UserError::Page)?;
                            page.mapped = true;
                            page.frame = UserFrame::Cow(Rc::clone(typed));
                            changed = true;
                        }
                        for (i, page) in pages_mut.iter_mut().enumerate() {
                            let incoming: &Rc<OwnedFrames<'static, 'static>> = &pages[i];
                            // SAFETY: as above.
                            let typed: &Rc<OwnedFrames<'pool, 'storage>> =
                                unsafe { &*core::ptr::from_ref(incoming).cast() };
                            if let UserFrame::Cow(cur) = &page.frame {
                                if Rc::ptr_eq(cur, typed) {
                                    continue;
                                }
                            }
                            let ro_perms = Permissions {
                                write: false,
                                ..page.permissions
                            };
                            self.tables
                                .remap_page(
                                    &mut self.store,
                                    VirtAddr(page.address),
                                    typed.address(),
                                    ro_perms,
                                )
                                .map_err(UserError::Page)?;
                            page.frame = UserFrame::Cow(Rc::clone(typed));
                            changed = true;
                        }
                        if changed {
                            self.clear_tlb_cache();
                            self.tlb_dirty = true;
                        }
                        return Ok(true);
                    }
                }
            }
        }
        // Validate every target page in `self.pages` or `self.anon_vmas`.
        let mut need_insert = false;
        for i in 0..count {
            let va = address + i * PAGE_SIZE;
            if let Some(p) = self.pages.get(va) {
                if !p.permissions.user
                    || p.permissions.device
                    || !p.permissions.write
                    || p.beyond_eof
                    || p.locked
                    || !matches!(p.frame, UserFrame::Private(_) | UserFrame::Cow(_))
                {
                    return Ok(false);
                }
            } else if let Some(vma) = self.anon_vmas.find(va) {
                if !vma.permissions.user
                    || vma.permissions.device
                    || !vma.permissions.write
                    || vma.locked
                    || vma.lock_onfault
                {
                    return Ok(false);
                }
                need_insert = true;
            } else {
                return Ok(false);
            }
        }
        if need_insert {
            self.pages.reserve_for_span(address, count)?;
        }
        let mut changed = false;
        let mut added_resident = 0usize;
        // Pass 1: install unmapped pages first (may allocate L0 page tables without
        // dropping any already-mapped active frame).
        for (i, incoming) in pages.iter().enumerate() {
            let va = address + i * PAGE_SIZE;
            // SAFETY: caller guarantees `incoming` belongs to `self`'s `FramePool`
            // and outlives `self`; layout of `Rc<OwnedFrames>` is lifetime-invariant.
            let typed: &Rc<OwnedFrames<'pool, 'storage>> =
                unsafe { &*core::ptr::from_ref(incoming).cast() };
            if let Some(page) = self.pages.get_mut(va) {
                if page.mapped {
                    continue;
                }
                let ro_perms = Permissions {
                    write: false,
                    ..page.permissions
                };
                self.tables
                    .map(
                        &mut self.store,
                        VirtAddr(va),
                        typed.address(),
                        PAGE_SIZE,
                        ro_perms,
                    )
                    .map_err(UserError::Page)?;
                page.mapped = true;
                page.frame = UserFrame::Cow(Rc::clone(typed));
                changed = true;
            } else {
                let vma = *self.anon_vmas.find(va).expect("validated anon vma");
                let ro_perms = Permissions {
                    write: false,
                    ..vma.permissions
                };
                self.tables
                    .map(
                        &mut self.store,
                        VirtAddr(va),
                        typed.address(),
                        PAGE_SIZE,
                        ro_perms,
                    )
                    .map_err(UserError::Page)?;
                self.pages.insert_page(
                    UserPage {
                        address: va,
                        frame: UserFrame::Cow(Rc::clone(typed)),
                        permissions: vma.permissions,
                        beyond_eof: false,
                        anonymous: true,
                        mapped: true,
                        locked: false,
                        lock_onfault: false,
                    },
                    self.aux_vmas.as_deref_mut().map(|a| &mut a.spare_chunk_vec),
                )?;
                added_resident += 1;
                changed = true;
            }
        }
        // Pass 2: remap already-mapped pages with zero pool allocations.
        for (i, incoming) in pages.iter().enumerate() {
            let va = address + i * PAGE_SIZE;
            // SAFETY: as above.
            let typed: &Rc<OwnedFrames<'pool, 'storage>> =
                unsafe { &*core::ptr::from_ref(incoming).cast() };
            let page = self.pages.get_mut(va).expect("mapped page");
            if let UserFrame::Cow(cur) = &page.frame {
                if Rc::ptr_eq(cur, typed) {
                    continue;
                }
            }
            let ro_perms = Permissions {
                write: false,
                ..page.permissions
            };
            self.tables
                .remap_page(&mut self.store, VirtAddr(va), typed.address(), ro_perms)
                .map_err(UserError::Page)?;
            page.frame = UserFrame::Cow(Rc::clone(typed));
            changed = true;
        }
        if changed {
            self.clear_tlb_cache();
            self.tlb_dirty = true;
        }
        if added_resident != 0 {
            self.resident_pages += added_resident as u32;
            self.record_resident_peak();
        }
        Ok(true)
    }

    pub fn uses_shadow_tables(&self) -> bool {
        self.use_shadow_tables()
    }

    pub fn asid(&self) -> u16 {
        self.asid
    }

    pub fn asid_gen(&self) -> u16 {
        self.asid_gen
    }

    pub fn set_asid(&mut self, generation: u16, asid: u16) {
        self.asid_gen = generation;
        self.asid = asid;
    }

    /// Record the thread's current user stack pointer so kernel copy-out can
    /// grow untouched stack pages on demand within `[sp - PAGE_SIZE, USER_VA_END)`.
    pub fn set_current_sp(&mut self, sp: usize) {
        self.current_sp = sp;
    }

    fn is_stack_growable(&self, address: usize) -> bool {
        let page = address & !(PAGE_SIZE - 1);
        self.current_sp != 0
            && (STACK_GROW_LOW..USER_VA_END).contains(&page)
            && address >= self.current_sp.saturating_sub(PAGE_SIZE)
            && self
                .heap
                .as_ref()
                .is_none_or(|h| !(page >= h.start && page < h.limit))
            && self.owned_page(page).is_none()
            && self.anon_vmas.find(page).is_none()
            && self
                .shared_vmas_ref()
                .is_none_or(|s| s.find(page).is_none())
            && self.ro_vmas_ref().is_none_or(|r| r.find(page).is_none())
    }

    #[inline]
    fn is_resident_page(page: &UserPage<'_, '_>) -> bool {
        !page.beyond_eof && !matches!(page.frame, UserFrame::Reserved)
    }

    #[cfg(test)]
    fn recompute_resident_pages(&self) -> usize {
        self.pages
            .iter()
            .chain(self.heap.iter().flat_map(|heap| heap.pages.iter()))
            .filter(|page| Self::is_resident_page(page))
            .count()
            + self.shared_vmas_ref().map_or(0, |s| {
                s.as_slice()
                    .iter()
                    .map(SharedFileVma::in_eof_pages)
                    .sum::<usize>()
            })
            + self.ro_vmas_ref().map_or(0, RoVmas::total_pages)
    }

    #[inline]
    pub(super) fn record_resident_peak(&mut self) {
        #[cfg(test)]
        debug_assert_eq!(
            self.resident_pages as usize,
            self.recompute_resident_pages()
        );
        if self.resident_pages > self.peak_resident_pages {
            self.peak_resident_pages = self.resident_pages;
        }
    }

    /// Map one fresh user page at `address` and return its physical frame.
    ///
    /// The page is zeroed before it is published, so a user program never sees
    /// stale kernel data. The mapping always carries the user bit; device
    /// mappings are rejected.
    ///
    /// The default policy refuses a page that is writable and executable at the
    /// same time.
    pub fn map_user_page(
        &mut self,
        address: usize,
        permissions: Permissions,
    ) -> Result<PhysAddr, UserError> {
        self.map_user_page_with_policy(address, permissions, UserPagePolicy::Strict)
    }

    fn insert_page_sorted(
        pages: &mut Vec<UserPage<'pool, 'storage>>,
        page: UserPage<'pool, 'storage>,
    ) {
        let idx = pages.partition_point(|p| p.address < page.address);
        if pages.get(idx).is_some_and(|p| p.address == page.address) {
            pages[idx] = page;
        } else {
            pages.insert(idx, page);
        }
    }

    /// Map one fresh user page under an explicit policy.
    ///
    /// The explicit policy exists for Linux style user programs, which may ask
    /// for a page that is readable, writable and executable. It changes
    /// nothing else: the page is still zeroed, still carries the user bit and
    /// still rejects device mappings.
    pub fn map_user_page_with_policy(
        &mut self,
        address: usize,
        permissions: Permissions,
        policy: UserPagePolicy,
    ) -> Result<PhysAddr, UserError> {
        self.map_private_zeroed_page(address, permissions, policy, false)
    }

    /// Map a contiguous ELF loadable segment `[first_page, last_page)` in one
    /// batch, allocating unzeroed frames, reusing leaf L0 page tables across
    /// 2 MiB spans, and invoking `fill(page_va, phys)` to initialize each page.
    ///
    /// Caller must initialize all `PAGE_SIZE` bytes of each frame in `fill`
    /// (zeroing any uncovered leading/trailing BSS bytes) before returning `Ok`.
    /// Map an ELF loadable segment with optional cached shared read-only frames
    /// (`UserFrame::Cow`) and lazy `.bss` demand-zero intervals (`AnonVma`).
    ///
    /// - Pages in `[first_page, file_end_page)` query `try_cached(va)`: `Some(rc)`
    ///   shares an immutable cached physical frame via `UserFrame::Cow`, while
    ///   `None` allocates an exclusive frame and populates it with `fill_private`.
    /// - Pages in `[file_end_page, last_page)` are pure zero `.bss`; in lazy mode
    ///   (`!eager && !shadow && !mlock_future`) they are recorded as one `AnonVma`
    ///   with zero frame allocations or PTE writes.
    /// - In lazy mode, file-backed pages also defer hardware PTE installation
    ///   (`mapped = false`) until first fault (`resolve_demand_fault` /
    ///   `resolve_cow_fault` + `premap_lazy_window`), avoiding unused page-table
    ///   work on large binaries/interpreters.
    #[allow(clippy::too_many_arguments)]
    pub fn map_segment_pages_cached<E, S: SegmentPageSource<'pool, 'storage, E>>(
        &mut self,
        first_page: usize,
        last_page: usize,
        file_end_page: usize,
        permissions: Permissions,
        policy: UserPagePolicy,
        source: &mut S,
    ) -> Result<(), Result<UserError, E>> {
        if first_page >= last_page
            || first_page % PAGE_SIZE != 0
            || last_page % PAGE_SIZE != 0
            || file_end_page < first_page
            || file_end_page > last_page
            || file_end_page % PAGE_SIZE != 0
        {
            return Err(Ok(UserError::OutOfRange));
        }
        let length = last_page - first_page;
        validate_user_range(first_page, length).map_err(Ok)?;
        if permissions.device {
            return Err(Ok(UserError::DeviceMapping));
        }
        if permissions.write && permissions.execute && policy == UserPagePolicy::Strict {
            return Err(Ok(UserError::Page(PageError::InvalidPermissions)));
        }
        if !self.pages.as_slice().is_empty() || !self.anon_vmas.is_empty() || self.has_aux_vmas() {
            if !self.pages.range_free(first_page, last_page)
                || !self.anon_vmas.range_free(first_page, last_page)
                || !self.aux_vmas_range_free(first_page, last_page)
            {
                return Err(Ok(UserError::AlreadyMapped));
            }
            if !self
                .tables
                .is_range_free(&self.store, VirtAddr(first_page), length)
                .map_err(|e| Ok(UserError::Page(e)))?
            {
                return Err(Ok(UserError::AlreadyMapped));
            }
        }
        let user_permissions = Permissions {
            user: true,
            ..permissions
        };
        let lazy_mode = !self.eager_anonymous() && !self.use_shadow_tables() && !self.mlock_future;
        let eager_end = if lazy_mode { file_end_page } else { last_page };
        let bss_start = eager_end;
        let eager_count = (eager_end - first_page) / PAGE_SIZE;
        if bss_start < last_page {
            self.anon_vmas.reserve_for_insert(1).map_err(Ok)?;
        }
        if eager_count > 0 {
            let mut staged: Vec<UserPage<'pool, 'storage>> = Vec::new();
            staged
                .try_reserve_exact(eager_count)
                .map_err(|_| Ok(UserError::OutOfMemory))?;
            self.pages
                .reserve_for_span(first_page, eager_count)
                .map_err(Ok)?;
            const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
            let mut l0_base = usize::MAX;
            let mut l0_table = PhysAddr(0);
            let mut va = first_page;
            while va < eager_end {
                let frame = if va < file_end_page {
                    match source.try_cached(va) {
                        Ok(Some(rc)) => UserFrame::Cow(rc),
                        Ok(None) => {
                            let owned = self.allocate_user_frame_uninit().map_err(Ok)?;
                            let phys = owned.address();
                            if let Err(err) = source.fill_private(va, phys) {
                                for prev in &staged {
                                    if prev.mapped {
                                        let _ = self
                                            .tables
                                            .unmap(&mut self.store, VirtAddr(prev.address));
                                    }
                                }
                                return Err(Err(err));
                            }
                            UserFrame::Private(owned)
                        }
                        Err(err) => {
                            for prev in &staged {
                                if prev.mapped {
                                    let _ =
                                        self.tables.unmap(&mut self.store, VirtAddr(prev.address));
                                }
                            }
                            return Err(Err(err));
                        }
                    }
                } else {
                    UserFrame::Private(self.allocate_user_frame().map_err(Ok)?)
                };
                let mapped = if lazy_mode {
                    false
                } else {
                    let phys = frame.address().expect("allocated segment frame");
                    let pte_perms = if matches!(frame, UserFrame::Cow(_)) {
                        Permissions {
                            write: false,
                            ..user_permissions
                        }
                    } else {
                        user_permissions
                    };
                    let base = va & L0_MASK;
                    let map_res = if base == l0_base {
                        self.tables.map_l0_slot(
                            &mut self.store,
                            l0_table,
                            (va >> 12) & 511,
                            phys,
                            pte_perms,
                        )
                    } else {
                        match self.tables.map_page_l0(
                            &mut self.store,
                            VirtAddr(va),
                            phys,
                            pte_perms,
                        ) {
                            Ok(tbl) => {
                                l0_base = base;
                                l0_table = tbl;
                                Ok(())
                            }
                            Err(err) => Err(err),
                        }
                    };
                    if let Err(err) = map_res {
                        for prev in &staged {
                            if prev.mapped {
                                let _ = self.tables.unmap(&mut self.store, VirtAddr(prev.address));
                            }
                        }
                        return Err(Ok(UserError::Page(err)));
                    }
                    true
                };
                staged.push(UserPage {
                    address: va,
                    frame,
                    permissions: user_permissions,
                    beyond_eof: false,
                    anonymous: va >= file_end_page,
                    mapped,
                    locked: self.mlock_future,
                    lock_onfault: false,
                });
                va += PAGE_SIZE;
            }
            let prep = match self.pages.prepare_insert(&staged) {
                Ok(prep) => prep,
                Err(err) => {
                    for prev in &staged {
                        if prev.mapped {
                            let _ = self.tables.unmap(&mut self.store, VirtAddr(prev.address));
                        }
                    }
                    return Err(Ok(err));
                }
            };
            self.pages.commit_prepared(staged, prep);
            self.resident_pages += eager_count as u32;
            self.record_resident_peak();
        }
        if bss_start < last_page {
            self.anon_vmas
                .insert_disjoint(AnonVma {
                    start: bss_start,
                    end: last_page,
                    permissions: user_permissions,
                    locked: false,
                    lock_onfault: false,
                })
                .map_err(Ok)?;
        }
        Ok(())
    }

    pub fn map_segment_pages<E>(
        &mut self,
        first_page: usize,
        last_page: usize,
        permissions: Permissions,
        policy: UserPagePolicy,
        mut fill: impl FnMut(usize, PhysAddr) -> Result<(), E>,
    ) -> Result<(), Result<UserError, E>> {
        if first_page >= last_page || first_page % PAGE_SIZE != 0 || last_page % PAGE_SIZE != 0 {
            return Err(Ok(UserError::OutOfRange));
        }
        let length = last_page - first_page;
        validate_user_range(first_page, length).map_err(Ok)?;
        if permissions.device {
            return Err(Ok(UserError::DeviceMapping));
        }
        if permissions.write && permissions.execute && policy == UserPagePolicy::Strict {
            return Err(Ok(UserError::Page(PageError::InvalidPermissions)));
        }
        let page_count = length / PAGE_SIZE;
        if !self.pages.as_slice().is_empty() || !self.anon_vmas.is_empty() || self.has_aux_vmas() {
            if !self.pages.range_free(first_page, last_page)
                || !self.anon_vmas.range_free(first_page, last_page)
                || !self.aux_vmas_range_free(first_page, last_page)
            {
                return Err(Ok(UserError::AlreadyMapped));
            }
            if !self
                .tables
                .is_range_free(&self.store, VirtAddr(first_page), length)
                .map_err(|e| Ok(UserError::Page(e)))?
            {
                return Err(Ok(UserError::AlreadyMapped));
            }
        }
        let mut staged: Vec<UserPage<'pool, 'storage>> = Vec::new();
        staged
            .try_reserve_exact(page_count)
            .map_err(|_| Ok(UserError::OutOfMemory))?;
        self.pages
            .reserve_for_span(first_page, page_count)
            .map_err(Ok)?;
        let user_permissions = Permissions {
            user: true,
            ..permissions
        };
        const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
        let mut l0_base = usize::MAX;
        let mut l0_table = PhysAddr(0);
        let mut va = first_page;
        while va < last_page {
            let owned = self.allocate_user_frame_uninit().map_err(Ok)?;
            let phys = owned.address();
            if let Err(err) = fill(va, phys) {
                for prev in &staged {
                    let _ = self.tables.unmap(&mut self.store, VirtAddr(prev.address));
                }
                return Err(Err(err));
            }
            let base = va & L0_MASK;
            let map_res = if base == l0_base {
                self.tables.map_l0_slot(
                    &mut self.store,
                    l0_table,
                    (va >> 12) & 511,
                    phys,
                    user_permissions,
                )
            } else {
                match self
                    .tables
                    .map_page_l0(&mut self.store, VirtAddr(va), phys, user_permissions)
                {
                    Ok(tbl) => {
                        l0_base = base;
                        l0_table = tbl;
                        Ok(())
                    }
                    Err(err) => Err(err),
                }
            };
            if let Err(err) = map_res {
                for prev in &staged {
                    let _ = self.tables.unmap(&mut self.store, VirtAddr(prev.address));
                }
                return Err(Ok(UserError::Page(err)));
            }
            staged.push(UserPage {
                address: va,
                frame: UserFrame::Private(owned),
                permissions: user_permissions,
                beyond_eof: false,
                anonymous: false,
                mapped: true,
                locked: self.mlock_future,
                lock_onfault: false,
            });
            va += PAGE_SIZE;
        }
        let prep = match self.pages.prepare_insert(&staged) {
            Ok(prep) => prep,
            Err(err) => {
                for prev in &staged {
                    let _ = self.tables.unmap(&mut self.store, VirtAddr(prev.address));
                }
                return Err(Ok(err));
            }
        };
        self.pages.commit_prepared(staged, prep);
        self.resident_pages += page_count as u32;
        self.record_resident_peak();
        Ok(())
    }

    fn map_private_zeroed_page(
        &mut self,
        address: usize,
        permissions: Permissions,
        policy: UserPagePolicy,
        anonymous: bool,
    ) -> Result<PhysAddr, UserError> {
        if anonymous {
            self.anon_vmas.reserve_for_insert(1)?;
        }
        self.pages.reserve_for_span(address, 1)?;
        let owned = self.map_fresh_user_page(address, permissions, policy)?;
        let frame = owned.address();
        let user_perms = Permissions {
            user: true,
            ..permissions
        };
        let locked = self.mlock_future;
        if let Err(err) = self.pages.insert_page(
            UserPage {
                address,
                frame: UserFrame::Private(owned),
                permissions: user_perms,
                beyond_eof: false,
                anonymous,
                mapped: true,
                locked,
                lock_onfault: false,
            },
            self.aux_vmas.as_deref_mut().map(|a| &mut a.spare_chunk_vec),
        ) {
            let _ = self.tables.unmap(&mut self.store, VirtAddr(address));
            return Err(err);
        }
        if anonymous {
            self.anon_vmas
                .insert_disjoint(AnonVma {
                    start: address,
                    end: address + PAGE_SIZE,
                    permissions: user_perms,
                    locked,
                    lock_onfault: false,
                })
                .expect("pre-reserved anon vma");
        }
        self.resident_pages += 1;
        self.record_resident_peak();
        Ok(frame)
    }

    /// Map one zeroed RW page on demand inside `[STACK_GROW_LOW, USER_VA_END)`.
    /// Refuses already-mapped/PROT_NONE reservations, heap overlap, and excess VM.
    ///
    /// Matches Linux `VM_GROWSDOWN` (`expand_stack`) semantics by also reserving
    /// any contiguous unmapped gap between `page + PAGE_SIZE` and the next higher
    /// existing mapping (e.g. the initial 64 KiB stack) as a coalesced demand-zero
    /// `AnonVma` (zero extra physical frames allocated until touched), preventing
    /// unmapped holes inside large stack frames such as `lat_fs`'s 128 KiB buffer.
    pub fn grow_stack_page(&mut self, fault_address: usize) -> Result<(), UserError> {
        let page = fault_address & !(PAGE_SIZE - 1);
        if !(STACK_GROW_LOW..USER_VA_END).contains(&page) {
            return Err(UserError::OutOfRange);
        }
        if self
            .heap
            .as_ref()
            .is_some_and(|h| page >= h.start && page < h.limit)
        {
            return Err(UserError::AlreadyMapped);
        }
        if self.owned_page(page).is_some()
            || self.anon_vmas.find(page).is_some()
            || self
                .shared_vmas_ref()
                .is_some_and(|s| s.find(page).is_some())
            || self.ro_vmas_ref().is_some_and(|r| r.find(page).is_some())
            || self.mapping_at(page).is_some()
        {
            return Err(UserError::AlreadyMapped);
        }
        if self.data_pages() >= vm::MAX_VM_PAGES {
            return Err(UserError::OutOfMemory);
        }
        self.map_private_zeroed_page(page, Permissions::RW, UserPagePolicy::Strict, true)?;
        let gap_start = page + PAGE_SIZE;
        if gap_start < USER_VA_END && !self.mlock_future {
            let mut gap_end = USER_VA_END;
            // Clamp `gap_end` to the lowest existing mapping strictly above `page`.
            let first_base = gap_start & CHUNK_MASK;
            let chunks = self.pages.as_slice();
            let ci = chunks.partition_point(|c| c.base < first_base);
            for chunk in &chunks[ci..] {
                if chunk.base >= gap_end {
                    break;
                }
                let pi = chunk.pages.partition_point(|p| p.address < gap_start);
                if let Some(p) = chunk.pages.get(pi) {
                    gap_end = gap_end.min(p.address);
                    break;
                }
            }
            let avs = self.anon_vmas.as_slice();
            let ai = avs.partition_point(|v| v.end <= gap_start);
            if let Some(v) = avs.get(ai) {
                gap_end = gap_end.min(v.start);
            }
            if let Some(sv) = self.shared_vmas_ref() {
                let s = sv.as_slice();
                let si = s.partition_point(|v| v.end <= gap_start);
                if let Some(v) = s.get(si) {
                    gap_end = gap_end.min(v.start);
                }
            }
            if let Some(rv) = self.ro_vmas_ref() {
                let r = rv.as_slice();
                let ri = r.partition_point(|v| v.end <= gap_start);
                if let Some(v) = r.get(ri) {
                    gap_end = gap_end.min(v.start);
                }
            }
            if let Some(h) = self.heap.as_ref() {
                if h.start >= gap_start {
                    gap_end = gap_end.min(h.start);
                }
            }
            if gap_end > gap_start && gap_end < USER_VA_END {
                let gap_pages = (gap_end - gap_start) / PAGE_SIZE;
                if self.data_pages().saturating_add(gap_pages) <= vm::MAX_VM_PAGES {
                    let _ = self.anon_vmas.insert_disjoint(AnonVma {
                        start: gap_start,
                        end: gap_end,
                        permissions: Permissions {
                            user: true,
                            ..Permissions::RW
                        },
                        locked: false,
                        lock_onfault: false,
                    });
                }
            }
        }
        self.clear_demand_zero_cache_if_needed();
        self.tlb_dirty = true;
        Ok(())
    }

    /// Eagerly copy private memory and retain shared file-page leases in a new
    /// inactive space. Kernel data stays
    /// shared U=0 via the supplied kernel tables; every user page/table frame
    /// is newly owned except explicit shared file data. Parent mappings/bytes
    /// never change during preparation, including failure.
    ///
    /// Call only while the parent is frozen on the sole hart with interrupts
    /// disabled and the physical-view contract held. No active user-space
    /// borrow may cross a scheduler handoff. The caller flushes instructions
    /// before executing the new copy. Partial copies drop through ownership.
    pub fn fork_copy(
        &self,
        kernel_tables: &PageTables,
        kernel_store: &impl TableStore,
    ) -> Result<Self, UserError> {
        self.fork_copy_inner(kernel_tables, kernel_store, None)
    }

    /// Controlled data-frame allocation failure for the kernel probe, not
    /// real RAM exhaustion. The parent and its budget are never modified.
    #[cfg(feature = "user-probe")]
    pub fn probe_fork_copy(
        &self,
        kernel_tables: &PageTables,
        kernel_store: &impl TableStore,
        data_frames: usize,
    ) -> Result<Self, UserError> {
        self.fork_copy_inner(kernel_tables, kernel_store, Some(data_frames))
    }

    fn fork_copy_inner(
        &self,
        kernel_tables: &PageTables,
        kernel_store: &impl TableStore,
        data_budget: Option<usize>,
    ) -> Result<Self, UserError> {
        if self.retired_frames() != 0 {
            return Err(UserError::HeapInvariant);
        }
        self.clear_tlb_cache();
        let mut child = Self::new(self.tables.format(), self.store.pool, self.store.ram)?;
        child.share_kernel_half(kernel_tables, kernel_store)?;
        #[cfg(feature = "user-probe")]
        if let Some(budget) = data_budget {
            child.set_frame_budget(budget);
        }
        #[cfg(not(feature = "user-probe"))]
        let _ = data_budget;
        child.has_shared_file_pages = self.has_shared_file_pages;
        child.has_shared_anon_pages = self.has_shared_anon_pages;
        child.anon_vmas = self.anon_vmas.clone_for_fork()?;
        let mut child_resident = 0usize;
        if let Some(sv) = self.shared_vmas_ref() {
            let (cloned, sv_res) = sv.clone_for_fork()?;
            let boxed = Box::try_new(AuxVmas {
                shared: cloned,
                ro: RoVmas::new(),
                spare_chunk_vec: Vec::new(),
            })
            .map_err(|_| UserError::OutOfMemory)?;
            child.aux_vmas = Some(boxed);
            child_resident += sv_res;
        }
        if let Some(rv) = self.ro_vmas_ref() {
            for vma in rv.as_slice() {
                let count = vma.page_count();
                let mut copied = Vec::new();
                copied
                    .try_reserve_exact(count)
                    .map_err(|_| UserError::OutOfMemory)?;
                for (i, &src_pa) in vma.phys_slice().iter().enumerate() {
                    let va = vma.start + i * PAGE_SIZE;
                    let owned = child.allocate_user_frame_uninit()?;
                    // SAFETY: frozen RO segment frame, distinct fresh frame,
                    // both full identity-mapped pages on the sole hart.
                    unsafe {
                        phys::copy_identity(
                            self.store.ram,
                            PhysAddr(src_pa),
                            owned.address(),
                            PAGE_SIZE,
                        );
                    }
                    let child_mapped = vma.visible();
                    child.publish_owned_page(va, Some(owned.address()), vma.permissions, false)?;
                    child_resident += 1;
                    copied.push(UserPage {
                        address: va,
                        frame: UserFrame::Private(owned),
                        permissions: vma.permissions,
                        beyond_eof: false,
                        anonymous: false,
                        mapped: child_mapped,
                        locked: false,
                        lock_onfault: false,
                    });
                }
                child.pages.insert_sorted_pages(copied)?;
            }
        }
        child
            .pages
            .reserve_chunks_exact(self.pages.as_slice().len())?;
        for chunk in self.pages.as_slice() {
            let mut dst_pages = Vec::new();
            dst_pages
                .try_reserve_exact(chunk.pages.len())
                .map_err(|_| UserError::OutOfMemory)?;
            for page in &chunk.pages {
                self.verify_owned_page(page)?;
                let frame = match &page.frame {
                    UserFrame::Shared(shared) => UserFrame::Shared(shared.clone()),
                    UserFrame::SharedAnon(shared) => UserFrame::SharedAnon(shared.clone()),
                    UserFrame::Reserved => UserFrame::Reserved,
                    UserFrame::Private(src) => {
                        let owned = child.allocate_user_frame_uninit()?;
                        // SAFETY: frozen parent, distinct new initialized frame,
                        // both one full identity-mapped page, no user borrow.
                        unsafe {
                            phys::copy_identity(
                                self.store.ram,
                                src.address(),
                                owned.address(),
                                PAGE_SIZE,
                            )
                        };
                        UserFrame::Private(owned)
                    }
                    UserFrame::Cow(src) => {
                        let owned = child.allocate_user_frame_uninit()?;
                        // SAFETY: frozen COW source, distinct new initialized frame.
                        unsafe {
                            phys::copy_identity(
                                self.store.ram,
                                src.address(),
                                owned.address(),
                                PAGE_SIZE,
                            )
                        };
                        UserFrame::Private(owned)
                    }
                };
                let destination = frame.address();
                let child_mapped = !page.beyond_eof
                    && destination.is_some()
                    && (page.permissions.read
                        || page.permissions.write
                        || page.permissions.execute);
                child.publish_owned_page(
                    page.address,
                    destination,
                    page.permissions,
                    page.beyond_eof,
                )?;
                if !page.beyond_eof && !matches!(frame, UserFrame::Reserved) {
                    child_resident += 1;
                }
                dst_pages.push(UserPage {
                    address: page.address,
                    frame,
                    permissions: page.permissions,
                    beyond_eof: page.beyond_eof,
                    anonymous: page.anonymous,
                    mapped: child_mapped,
                    locked: false,
                    lock_onfault: false,
                });
            }
            child.pages.push_chunk(chunk.base, dst_pages)?;
        }
        if let Some(heap) = &self.heap {
            child.set_heap(heap.start, heap.limit)?;
            child
                .heap
                .as_mut()
                .expect("child heap")
                .pages
                .try_reserve_exact(heap.pages.len())
                .map_err(|_| UserError::OutOfMemory)?;
            for page in &heap.pages {
                self.verify_owned_page(page)?;
                let frame = match &page.frame {
                    UserFrame::Shared(shared) => UserFrame::Shared(shared.clone()),
                    UserFrame::SharedAnon(shared) => UserFrame::SharedAnon(shared.clone()),
                    UserFrame::Reserved => UserFrame::Reserved,
                    UserFrame::Private(src) => {
                        let owned = child.allocate_user_frame_uninit()?;
                        // SAFETY: frozen private source, distinct fresh page.
                        unsafe {
                            phys::copy_identity(
                                self.store.ram,
                                src.address(),
                                owned.address(),
                                PAGE_SIZE,
                            )
                        };
                        UserFrame::Private(owned)
                    }
                    UserFrame::Cow(src) => {
                        let owned = child.allocate_user_frame_uninit()?;
                        // SAFETY: frozen COW source, distinct fresh page.
                        unsafe {
                            phys::copy_identity(
                                self.store.ram,
                                src.address(),
                                owned.address(),
                                PAGE_SIZE,
                            )
                        };
                        UserFrame::Private(owned)
                    }
                };
                let destination = frame.address();
                let child_mapped = !page.beyond_eof
                    && destination.is_some()
                    && (page.permissions.read
                        || page.permissions.write
                        || page.permissions.execute);
                child.publish_owned_page(
                    page.address,
                    destination,
                    page.permissions,
                    page.beyond_eof,
                )?;
                if !page.beyond_eof && !matches!(frame, UserFrame::Reserved) {
                    child_resident += 1;
                }
                child
                    .heap
                    .as_mut()
                    .expect("child heap")
                    .pages
                    .push(UserPage {
                        address: page.address,
                        frame,
                        permissions: page.permissions,
                        beyond_eof: page.beyond_eof,
                        anonymous: page.anonymous,
                        mapped: child_mapped,
                        locked: false,
                        lock_onfault: false,
                    });
            }
            child
                .heap
                .as_mut()
                .ok_or(UserError::HeapInvariant)?
                .break_address = heap.break_address;
        }
        child.signal_restorer = self.signal_restorer;
        child.resident_pages = child_resident as u32;
        child.record_resident_peak();
        Ok(child)
    }

    /// Cold path: promote a `UserFrame::Private` page to shared `Cow` and
    /// downgrade its parent PTE to read-only using an L0 table cache across
    /// contiguous 2 MiB ranges.
    #[inline(never)]
    fn promote_private_cow_page(
        page: &mut UserPage<'pool, 'storage>,
        tables: &mut PageTables,
        store: &mut OwnedTableStore<'pool, 'storage>,
        tlb_dirty: &mut bool,
        l0_cache: &mut (usize, PhysAddr),
    ) -> Result<Rc<OwnedFrames<'pool, 'storage>>, UserError> {
        const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
        let mut slot = Rc::<OwnedFrames<'pool, 'storage>>::try_new_uninit()
            .map_err(|_| UserError::OutOfMemory)?;
        let phys = page.frame.address().ok_or(UserError::HeapInvariant)?;
        if page.mapped && page.visible() && page.permissions.write {
            let ro_perms = Permissions {
                write: false,
                ..page.permissions
            };
            let va = page.address;
            let base = va & L0_MASK;
            if base == l0_cache.0 {
                tables
                    .remap_l0_slot(store, l0_cache.1, (va >> 12) & 511, phys, ro_perms)
                    .map_err(UserError::Page)?;
            } else {
                let tbl = tables
                    .remap_page_l0(store, VirtAddr(va), phys, ro_perms)
                    .map_err(UserError::Page)?;
                *l0_cache = (base, tbl);
            }
            *tlb_dirty = true;
        }
        let UserFrame::Private(owned) = core::mem::replace(&mut page.frame, UserFrame::Reserved)
        else {
            unreachable!("matched Private");
        };
        Rc::get_mut(&mut slot)
            .expect("unique uninit rc")
            .write(owned);
        // SAFETY: `slot` was just initialized with `owned`.
        let rc = unsafe { slot.assume_init() };
        page.frame = UserFrame::Cow(Rc::clone(&rc));
        Ok(rc)
    }

    #[inline(never)]
    fn clone_shared_file_page(
        shared: &crate::fs::ramfs::SharedFilePage,
    ) -> crate::fs::ramfs::SharedFilePage {
        shared.clone()
    }

    /// Upgrade one private page to shared `Cow` (downgrading parent PTE if
    /// writable) and return the child's `(frame, effective_pte_permissions)`.
    fn share_cow_page(
        page: &mut UserPage<'pool, 'storage>,
        tables: &mut PageTables,
        store: &mut OwnedTableStore<'pool, 'storage>,
        tlb_dirty: &mut bool,
        l0_cache: &mut (usize, PhysAddr),
    ) -> Result<(UserFrame<'pool, 'storage>, Permissions), UserError> {
        let ro_perms = Permissions {
            write: false,
            ..page.permissions
        };
        match &page.frame {
            UserFrame::Shared(shared) => Ok((
                UserFrame::Shared(Self::clone_shared_file_page(shared)),
                page.permissions,
            )),
            UserFrame::SharedAnon(shared) => {
                Ok((UserFrame::SharedAnon(Rc::clone(shared)), page.permissions))
            }
            UserFrame::Reserved => Ok((UserFrame::Reserved, page.permissions)),
            UserFrame::Cow(rc) => Ok((UserFrame::Cow(Rc::clone(rc)), ro_perms)),
            UserFrame::Private(_) => {
                let rc = Self::promote_private_cow_page(page, tables, store, tlb_dirty, l0_cache)?;
                Ok((UserFrame::Cow(rc), ro_perms))
            }
        }
    }

    /// Fast lazy-fork (`!eager`) slice clone: inlines `Reserved`, `Cow`, and
    /// `SharedAnon` directly into `dst.spare_capacity_mut()` so untouched
    /// demand-zero ranges execute without per-page function calls or `memcpy`.
    fn fork_cow_lazy_slice(
        src: &mut [UserPage<'pool, 'storage>],
        dst: &mut Vec<UserPage<'pool, 'storage>>,
        tables: &mut PageTables,
        store: &mut OwnedTableStore<'pool, 'storage>,
        tlb_dirty: &mut bool,
        l0_cache: &mut (usize, PhysAddr),
        resident: &mut usize,
    ) -> Result<(), UserError> {
        dst.try_reserve_exact(src.len())
            .map_err(|_| UserError::OutOfMemory)?;
        let base_len = dst.len();
        let spare_ptr = dst.spare_capacity_mut().as_mut_ptr();
        // Commit `written` initialized slots even on early OOM error so every
        // cloned `Rc`/`SharedFilePage` is dropped cleanly with zero leaks.
        struct CommitLen<'a, 'p, 's> {
            vec: &'a mut Vec<UserPage<'p, 's>>,
            base: usize,
            written: usize,
        }
        impl Drop for CommitLen<'_, '_, '_> {
            fn drop(&mut self) {
                // SAFETY: caller initializes slots `base..base + self.written`
                // strictly sequentially before incrementing `self.written`.
                unsafe {
                    self.vec.set_len(self.base + self.written);
                }
            }
        }
        let mut guard = CommitLen {
            vec: dst,
            base: base_len,
            written: 0,
        };
        for page in src.iter_mut() {
            let perms = page.permissions;
            if !perms.user || perms.device {
                return Err(UserError::HeapInvariant);
            }
            let address = page.address;
            let beyond_eof = page.beyond_eof;
            let anonymous = page.anonymous;
            // SAFETY: `guard.written < src.len() <= spare.len()`.
            let slot = unsafe { &mut *spare_ptr.add(guard.written) };
            match &page.frame {
                UserFrame::Reserved => {
                    if !anonymous || beyond_eof || page.visible() {
                        return Err(UserError::HeapInvariant);
                    }
                    slot.write(UserPage {
                        address,
                        frame: UserFrame::Reserved,
                        permissions: perms,
                        beyond_eof: false,
                        anonymous: true,
                        mapped: false,
                        locked: false,
                        lock_onfault: false,
                    });
                }
                UserFrame::Cow(rc) => {
                    if !beyond_eof {
                        *resident += 1;
                    }
                    slot.write(UserPage {
                        address,
                        frame: UserFrame::Cow(Rc::clone(rc)),
                        permissions: perms,
                        beyond_eof,
                        anonymous,
                        mapped: false,
                        locked: false,
                        lock_onfault: false,
                    });
                }
                UserFrame::SharedAnon(rc) => {
                    if !beyond_eof {
                        *resident += 1;
                    }
                    slot.write(UserPage {
                        address,
                        frame: UserFrame::SharedAnon(Rc::clone(rc)),
                        permissions: perms,
                        beyond_eof,
                        anonymous,
                        mapped: false,
                        locked: false,
                        lock_onfault: false,
                    });
                }
                UserFrame::Shared(shared) => {
                    if !beyond_eof {
                        *resident += 1;
                    }
                    slot.write(UserPage {
                        address,
                        frame: UserFrame::Shared(Self::clone_shared_file_page(shared)),
                        permissions: perms,
                        beyond_eof,
                        anonymous,
                        mapped: false,
                        locked: false,
                        lock_onfault: false,
                    });
                }
                UserFrame::Private(_) => {
                    let rc =
                        Self::promote_private_cow_page(page, tables, store, tlb_dirty, l0_cache)?;
                    if !beyond_eof {
                        *resident += 1;
                    }
                    slot.write(UserPage {
                        address,
                        frame: UserFrame::Cow(rc),
                        permissions: perms,
                        beyond_eof,
                        anonymous,
                        mapped: false,
                        locked: false,
                        lock_onfault: false,
                    });
                }
            }
            guard.written += 1;
        }
        Ok(())
    }

    /// Clone this address space using Copy-on-Write for private frames.
    ///
    /// Read-only private pages (`.text`/`.rodata`) share their physical frame
    /// without mutating parent PTEs. Writable private pages are downgraded to
    /// read-only in both parent and child while keeping logical
    /// `page.permissions.write = true`, and `self.tlb_dirty` is set so the
    /// parent's TLB is invalidated before user reentry.
    pub fn fork_cow(
        &mut self,
        kernel_tables: &PageTables,
        kernel_store: &impl TableStore,
    ) -> Result<Self, UserError> {
        self.fork_cow_inner(None, kernel_tables, kernel_store)
    }

    /// Fast COW fork using a pre-captured [`crate::paging::KernelSharePlan`].
    pub fn fork_cow_with_plan(
        &mut self,
        plan: Option<&crate::paging::KernelSharePlan>,
        kernel_tables: &PageTables,
        kernel_store: &impl TableStore,
    ) -> Result<Self, UserError> {
        self.fork_cow_inner(plan, kernel_tables, kernel_store)
    }

    fn fork_cow_inner(
        &mut self,
        plan: Option<&crate::paging::KernelSharePlan>,
        kernel_tables: &PageTables,
        kernel_store: &impl TableStore,
    ) -> Result<Self, UserError> {
        if self.retired_frames() != 0 {
            return Err(UserError::HeapInvariant);
        }
        self.clear_tlb_cache();
        let mut child = if let Some(share_plan) = plan {
            Self::new_sharing_kernel(share_plan, self.store.pool, self.store.ram)?
        } else {
            let mut c = Self::new(self.tables.format(), self.store.pool, self.store.ram)?;
            c.share_kernel_half(kernel_tables, kernel_store)?;
            c
        };
        child.has_shared_file_pages = self.has_shared_file_pages;
        child.has_shared_anon_pages = self.has_shared_anon_pages;
        child.anon_vmas = self.anon_vmas.clone_for_fork()?;
        let eager = self.eager_anonymous();
        let mut resident = 0usize;
        if let Some(aux) = self.aux_vmas.as_deref().filter(|a| !a.is_empty()) {
            let mut cloned_shared = SharedFileVmas::new();
            let mut cloned_ro = RoVmas::new();
            if !aux.shared.is_empty() {
                let (s, sv_res) = aux.shared.clone_for_fork()?;
                cloned_shared = s;
                resident += sv_res;
            }
            if !aux.ro.is_empty() {
                let (r, ro_res) = aux.ro.clone_for_fork()?;
                cloned_ro = r;
                resident += ro_res;
            }
            let boxed = Box::try_new(AuxVmas {
                shared: cloned_shared,
                ro: cloned_ro,
                spare_chunk_vec: Vec::new(),
            })
            .map_err(|_| UserError::OutOfMemory)?;
            child.aux_vmas = Some(boxed);
            if !child.use_shadow_tables() {
                let ro_len = child.ro_vmas_ref().map_or(0, |r| r.as_slice().len());
                for idx in 0..ro_len {
                    let info = {
                        let vma = &child.ro_vmas_ref().expect("ro_vmas").as_slice()[idx];
                        // Eagerly install L0 leaf PTEs for visible `RoVma`s up to 1024 pages
                        // (covering main binary `.text` and `libc.so.6` / `GNU_RELRO`) in one
                        // tight direct-mapped loop so `fork+exit` / `fork+execve` children
                        // avoid extra instruction/data demand-fault traps.
                        if vma.visible() && (eager || vma.page_count() <= 1024) {
                            Some((
                                vma.start,
                                vma.end,
                                vma.seg_page_off,
                                vma.page_count(),
                                vma.permissions,
                                Rc::clone(&vma.segment),
                            ))
                        } else {
                            None
                        }
                    };
                    if let Some((start, end, seg_off, count, perms, seg)) = info {
                        child.map_phys_addrs_l0(
                            start,
                            &seg.phys_addrs[seg_off..seg_off + count],
                            perms,
                        )?;
                        let vma_mut = &mut child
                            .aux_vmas
                            .as_deref_mut()
                            .expect("child aux")
                            .ro
                            .as_mut_slice()[idx];
                        vma_mut.mapped_lo = start;
                        vma_mut.mapped_hi = end;
                    }
                }
            }
        }
        let mut l0_cache = (usize::MAX, PhysAddr(0));
        if !eager && cfg!(not(any(test, feature = "user-probe"))) {
            child
                .pages
                .reserve_chunks_exact(self.pages.as_slice().len())?;
            for chunk in self.pages.as_mut_slice() {
                let mut dst_pages = Vec::new();
                Self::fork_cow_lazy_slice(
                    &mut chunk.pages,
                    &mut dst_pages,
                    &mut self.tables,
                    &mut self.store,
                    &mut self.tlb_dirty,
                    &mut l0_cache,
                    &mut resident,
                )?;
                child.pages.push_chunk(chunk.base, dst_pages)?;
            }
            if let Some((h_start, h_limit, h_brk)) = self
                .heap
                .as_ref()
                .map(|h| (h.start, h.limit, h.break_address))
            {
                child.set_heap(h_start, h_limit)?;
                let parent_heap_pages = &mut self.heap.as_mut().expect("parent heap").pages;
                let child_heap = child.heap.as_mut().expect("child heap");
                Self::fork_cow_lazy_slice(
                    parent_heap_pages,
                    &mut child_heap.pages,
                    &mut self.tables,
                    &mut self.store,
                    &mut self.tlb_dirty,
                    &mut l0_cache,
                    &mut resident,
                )?;
                child_heap.break_address = h_brk;
            }
            child.signal_restorer = self.signal_restorer;
            child.resident_pages = resident as u32;
            child.peak_resident_pages = resident as u32;
            return Ok(child);
        }
        child
            .pages
            .reserve_chunks_exact(self.pages.as_slice().len())?;
        for chunk_idx in 0..self.pages.as_slice().len() {
            let chunk_base = self.pages.as_slice()[chunk_idx].base;
            let chunk_len = self.pages.as_slice()[chunk_idx].pages.len();
            let mut dst_pages = Vec::new();
            dst_pages
                .try_reserve_exact(chunk_len)
                .map_err(|_| UserError::OutOfMemory)?;
            for idx in 0..chunk_len {
                self.verify_owned_page(&self.pages.as_slice()[chunk_idx].pages[idx])?;
                let (frame, pte_perms) = Self::share_cow_page(
                    &mut self.pages.as_mut_slice()[chunk_idx].pages[idx],
                    &mut self.tables,
                    &mut self.store,
                    &mut self.tlb_dirty,
                    &mut l0_cache,
                )?;
                let page = &self.pages.as_slice()[chunk_idx].pages[idx];
                if !page.beyond_eof && !matches!(frame, UserFrame::Reserved) {
                    resident += 1;
                }
                let child_mapped = if eager {
                    child.publish_owned_page(
                        page.address,
                        frame.address(),
                        pte_perms,
                        page.beyond_eof,
                    )?;
                    !page.beyond_eof
                        && frame.address().is_some()
                        && (pte_perms.read || pte_perms.write || pte_perms.execute)
                } else {
                    false
                };
                dst_pages.push(UserPage {
                    address: page.address,
                    frame,
                    permissions: page.permissions,
                    beyond_eof: page.beyond_eof,
                    anonymous: page.anonymous,
                    mapped: child_mapped,
                    locked: false,
                    lock_onfault: false,
                });
            }
            child.pages.push_chunk(chunk_base, dst_pages)?;
        }
        if let Some(heap_start) = self
            .heap
            .as_ref()
            .map(|h| (h.start, h.limit, h.break_address, h.pages.len()))
        {
            child.set_heap(heap_start.0, heap_start.1)?;
            child
                .heap
                .as_mut()
                .expect("child heap")
                .pages
                .try_reserve_exact(heap_start.3)
                .map_err(|_| UserError::OutOfMemory)?;
            for idx in 0..heap_start.3 {
                {
                    let page = &self.heap.as_ref().expect("parent heap").pages[idx];
                    self.verify_owned_page(page)?;
                }
                let page = &mut self.heap.as_mut().expect("parent heap").pages[idx];
                let (frame, pte_perms) = Self::share_cow_page(
                    page,
                    &mut self.tables,
                    &mut self.store,
                    &mut self.tlb_dirty,
                    &mut l0_cache,
                )?;
                let (va, perms, beyond_eof, anonymous) = (
                    page.address,
                    page.permissions,
                    page.beyond_eof,
                    page.anonymous,
                );
                if !beyond_eof && !matches!(frame, UserFrame::Reserved) {
                    resident += 1;
                }
                let child_mapped = if eager {
                    child.publish_owned_page(va, frame.address(), pte_perms, beyond_eof)?;
                    !beyond_eof
                        && frame.address().is_some()
                        && (pte_perms.read || pte_perms.write || pte_perms.execute)
                } else {
                    false
                };
                child
                    .heap
                    .as_mut()
                    .expect("child heap")
                    .pages
                    .push(UserPage {
                        address: va,
                        frame,
                        permissions: perms,
                        beyond_eof,
                        anonymous,
                        mapped: child_mapped,
                        locked: false,
                        lock_onfault: false,
                    });
            }
            child
                .heap
                .as_mut()
                .ok_or(UserError::HeapInvariant)?
                .break_address = heap_start.2;
        }
        child.signal_restorer = self.signal_restorer;
        child.resident_pages = resident as u32;
        child.peak_resident_pages = resident as u32;
        Ok(child)
    }

    fn is_cow_writable(&self, page_va: usize) -> bool {
        self.owned_page(page_va).is_some_and(|p| {
            p.visible()
                && p.permissions.write
                && matches!(p.frame, UserFrame::Cow(_) | UserFrame::Private(_))
        })
    }

    /// Resolve a Copy-on-Write or snapshot-watch write fault (or kernel write)
    /// at `fault_address`.
    ///
    /// Returns `Ok(true)` if the page was a logically writable `UserFrame::Cow`
    /// page (promoted to writable `UserFrame::Private`) OR a hardware-write-
    /// protected snapshot-watched `UserFrame::Private` page (invalidating any
    /// overlapping snapshot cache entries and restoring hardware `W=1`).
    /// Returns `Ok(false)` if the address is not logically writable.
    pub fn resolve_cow_fault(&mut self, fault_address: usize) -> Result<bool, UserError> {
        let page_va = fault_address & !(PAGE_SIZE - 1);
        enum CowLoc {
            Chunk(usize, usize),
            Heap(usize),
        }
        let loc = if let Some((ci, idx)) = self
            .pages
            .chunk_index(page_va & CHUNK_MASK)
            .ok()
            .and_then(|ci| {
                self.pages.as_slice()[ci]
                    .find_index(page_va)
                    .ok()
                    .map(|idx| (ci, idx))
            }) {
            CowLoc::Chunk(ci, idx)
        } else if let Some(idx) = self
            .heap
            .as_ref()
            .and_then(|h| h.pages.binary_search_by_key(&page_va, |p| p.address).ok())
        {
            CowLoc::Heap(idx)
        } else {
            return Ok(false);
        };
        let is_watched_private = {
            let page = match loc {
                CowLoc::Chunk(ci, idx) => &self.pages.as_slice()[ci].pages[idx],
                CowLoc::Heap(idx) => &self.heap.as_ref().expect("heap").pages[idx],
            };
            page.visible()
                && page.permissions.write
                && page.mapped
                && matches!(page.frame, UserFrame::Private(_))
        };
        if is_watched_private {
            let hw_ro = self
                .tables
                .translate(&self.store, VirtAddr(page_va))
                .ok()
                .is_some_and(|m| !m.permissions.write);
            if !hw_ro {
                return Ok(false);
            }
            let root_pa = self.tables.roots()[0].0;
            let old_tag = self.tlb_tag();
            let (mut lo, mut hi) = crate::loop_offload::invalidate_watched_write(root_pa, page_va)
                .unwrap_or((page_va, page_va + PAGE_SIZE));
            if page_va < lo {
                lo = page_va;
            }
            if page_va + PAGE_SIZE > hi {
                hi = page_va + PAGE_SIZE;
            }
            self.restore_watched_private_range(lo, hi);
            let new_tag = self.tlb_tag();
            if new_tag != old_tag {
                // Surviving entries were either disjoint from `[lo, hi)` or had
                // `page_va` trimmed out before `[lo, hi)` was restored to `W=1`.
                crate::loop_offload::upgrade_space_tlb_tag(root_pa, old_tag, new_tag);
            }
            return Ok(true);
        }
        let (unique, was_mapped, src_phys, perms) = {
            let page = match loc {
                CowLoc::Chunk(ci, idx) => &self.pages.as_slice()[ci].pages[idx],
                CowLoc::Heap(idx) => &self.heap.as_ref().expect("heap").pages[idx],
            };
            if !page.visible() || !page.permissions.write {
                return Ok(false);
            }
            let UserFrame::Cow(rc) = &page.frame else {
                return Ok(false);
            };
            (
                Rc::strong_count(rc) == 1,
                page.mapped,
                rc.address(),
                page.permissions,
            )
        };
        if unique {
            if was_mapped {
                self.tables
                    .remap_page(&mut self.store, VirtAddr(page_va), src_phys, perms)
                    .map_err(UserError::Page)?;
            } else {
                self.tables
                    .map(
                        &mut self.store,
                        VirtAddr(page_va),
                        src_phys,
                        PAGE_SIZE,
                        perms,
                    )
                    .map_err(UserError::Page)?;
            }
            let page = match loc {
                CowLoc::Chunk(ci, idx) => &mut self.pages.as_mut_slice()[ci].pages[idx],
                CowLoc::Heap(idx) => &mut self.heap.as_mut().expect("heap").pages[idx],
            };
            let UserFrame::Cow(rc) = core::mem::replace(&mut page.frame, UserFrame::Reserved)
            else {
                unreachable!("verified Cow");
            };
            let owned = Rc::into_inner(rc).expect("unique cow rc");
            page.frame = UserFrame::Private(owned);
            page.mapped = true;
            #[cfg(any(target_arch = "loongarch64", target_arch = "riscv64"))]
            {
                if was_mapped {
                    self.record_va_flush(page_va, page_va);
                } else {
                    #[cfg(target_arch = "loongarch64")]
                    self.record_va_flush(page_va, page_va);
                }
            }
            #[cfg(not(any(target_arch = "loongarch64", target_arch = "riscv64")))]
            {
                self.tlb_dirty = true;
            }
            self.clear_tlb_cache();
            return Ok(true);
        }
        let owned = self.allocate_user_frame_uninit()?;
        let dst_phys = owned.address();
        // SAFETY: `src_phys` is a live shared COW frame and `dst_phys` is a
        // freshly allocated distinct frame of PAGE_SIZE bytes on the sole hart.
        unsafe {
            phys::copy_identity(self.store.ram, src_phys, dst_phys, PAGE_SIZE);
        }
        if was_mapped {
            self.tables
                .remap_page(&mut self.store, VirtAddr(page_va), dst_phys, perms)
                .map_err(UserError::Page)?;
        } else {
            self.tables
                .map(
                    &mut self.store,
                    VirtAddr(page_va),
                    dst_phys,
                    PAGE_SIZE,
                    perms,
                )
                .map_err(UserError::Page)?;
        }
        let page = match loc {
            CowLoc::Chunk(ci, idx) => &mut self.pages.as_mut_slice()[ci].pages[idx],
            CowLoc::Heap(idx) => &mut self.heap.as_mut().expect("heap").pages[idx],
        };
        page.frame = UserFrame::Private(owned);
        page.mapped = true;
        #[cfg(any(target_arch = "loongarch64", target_arch = "riscv64"))]
        {
            if was_mapped {
                self.record_va_flush(page_va, page_va);
            } else {
                #[cfg(target_arch = "loongarch64")]
                self.record_va_flush(page_va, page_va);
            }
        }
        #[cfg(not(any(target_arch = "loongarch64", target_arch = "riscv64")))]
        {
            self.tlb_dirty = true;
        }
        self.clear_tlb_cache();
        self.record_resident_peak();
        Ok(true)
    }

    /// Map one fresh user page and hand the frame to the caller.
    ///
    /// The caller owns the frame and must keep it as long as the mapping
    /// exists. The page is zeroed before it is published, so a user program
    /// never sees stale kernel data.
    fn map_fresh_user_page(
        &mut self,
        address: usize,
        permissions: Permissions,
        policy: UserPagePolicy,
    ) -> Result<OwnedFrames<'pool, 'storage>, UserError> {
        if address % PAGE_SIZE != 0 {
            return Err(UserError::OutOfRange);
        }
        validate_user_range(address, PAGE_SIZE)?;
        if permissions.device {
            return Err(UserError::DeviceMapping);
        }
        if self.owned_page(address).is_some()
            || self.anon_vmas.find(address).is_some()
            || self
                .shared_vmas_ref()
                .is_some_and(|s| s.find(address).is_some())
            || self
                .ro_vmas_ref()
                .is_some_and(|r| r.find(address).is_some())
            || self
                .tables
                .translate(&self.store, VirtAddr(address))
                .is_ok()
        {
            // The address is already mapped in this space. The kernel half
            // published the device windows of the platform, and a user page
            // must never replace one of them.
            return Err(UserError::AlreadyMapped);
        }
        if permissions.write && permissions.execute && policy == UserPagePolicy::Strict {
            return Err(UserError::Page(PageError::InvalidPermissions));
        }
        let mut user_permissions = permissions;
        user_permissions.user = true;
        let owned = self.allocate_user_frame()?;
        let frame = owned.address();
        self.publish_owned_page(address, Some(frame), user_permissions, false)?;
        Ok(owned)
    }

    /// Allocate one physical user frame without zeroing it.
    ///
    /// Callers MUST overwrite all `PAGE_SIZE` bytes before exposing the frame
    /// to user mode.
    fn allocate_user_frame_uninit(&mut self) -> Result<OwnedFrames<'pool, 'storage>, UserError> {
        #[cfg(feature = "user-probe")]
        if let Some(budget) = self.frame_budget.as_mut() {
            // The budget of the probe: the allocation fails on purpose, and
            // the failure is a real error that the caller has to handle.
            if *budget == 0 {
                return Err(UserError::NoFrames);
            }
            *budget -= 1;
        }
        let pool = self.store.pool;
        pool.allocate().ok_or(UserError::NoFrames)
    }

    fn allocate_user_frame(&mut self) -> Result<OwnedFrames<'pool, 'storage>, UserError> {
        let owned = self.allocate_user_frame_uninit()?;
        let frame = owned.address();
        // SAFETY: the frame was just allocated, so it is RAM owned by this
        // handle, and the marker vouches for its identity mapping.
        unsafe { phys::zero_identity(self.store.ram, frame, PAGE_SIZE) };
        Ok(owned)
    }

    /// Give the program a heap that starts at `start` and ends before `limit`.
    ///
    /// The heap is set up after the image was loaded, so it starts behind the
    /// program and never overlaps it. The break starts at the first byte of
    /// the heap and no page of the heap is mapped yet.
    pub fn set_heap(&mut self, start: usize, limit: usize) -> Result<(), UserError> {
        if self.heap.is_some() {
            // A second heap would drop the frames of the first one while its
            // page tables are still active, so it is refused and the old heap
            // stays as it is.
            return Err(UserError::AlreadyMapped);
        }
        let heap = UserHeap::new(start, limit)?;
        let boxed = Box::try_new(heap).map_err(|_| UserError::OutOfMemory)?;
        self.heap = Some(boxed);
        Ok(())
    }

    /// The current break of the heap.
    ///
    /// A program without a heap has no break, so the caller must handle the
    /// absence of a heap itself.
    pub fn break_address(&self) -> Option<usize> {
        self.heap.as_ref().map(|heap| heap.break_address())
    }

    /// Change the break of the heap.
    ///
    /// A larger break maps the missing pages, a smaller one takes the surplus
    /// pages out of the address space. The new break is only accepted after
    /// every page of the change is in place, so a failure leaves the old break
    /// and the old content untouched.
    ///
    /// The frames of the pages that left the heap are not released here. The
    /// caller must invalidate the translation cache and then call
    /// [`Self::release_retired`].
    pub fn set_break(&mut self, address: usize) -> Result<HeapChange, UserError> {
        let (start, limit, current) = match self.heap.as_ref() {
            Some(heap) => (heap.start, heap.limit, heap.break_address),
            None => return Err(UserError::OutOfRange),
        };
        // Every check runs before anything changes, so a refused request leaves
        // the heap exactly as it was.
        if address < start || address > limit {
            self.refused_breaks += 1;
            return Ok(HeapChange::Refused {
                break_address: current,
                error: UserError::OutOfRange,
            });
        }
        if address == current {
            return Ok(HeapChange::Unchanged {
                break_address: current,
            });
        }
        // Sub-page break growth stays within the already-mapped/reserved top
        // page: update `break_address` in O(1) without Vec reserve or scanning.
        if address > current && page_ceil(address) == page_ceil(current) {
            if let Some(heap) = self.heap.as_mut() {
                heap.break_address = address;
            }
            return Ok(HeapChange::Changed {
                break_address: address,
            });
        }
        let mut may_add_frames = false;
        if address > current {
            let first = page_ceil(current);
            let last = page_ceil(address);
            let needed = (last - first) / PAGE_SIZE;
            if let Some(heap) = self.heap.as_mut() {
                if heap.pages.try_reserve(needed).is_err() {
                    return Ok(HeapChange::RolledBack {
                        break_address: current,
                        error: UserError::OutOfMemory,
                    });
                }
            }
            let mut cursor = first;
            let lazy_append = !self.eager_anonymous()
                && self
                    .heap
                    .as_ref()
                    .is_some_and(|h| h.pages.last().is_none_or(|p| p.address < first));
            if lazy_append {
                let locked = self.mlock_future && !self.mlock_future_onfault;
                let lock_onfault = self.mlock_future && self.mlock_future_onfault;
                if locked {
                    may_add_frames = needed != 0;
                    while cursor < last {
                        if let Err(error) = self.map_heap_page(cursor) {
                            self.unmap_heap_pages(first, cursor)?;
                            return Ok(HeapChange::RolledBack {
                                break_address: current,
                                error,
                            });
                        }
                        cursor += PAGE_SIZE;
                    }
                } else if let Some(heap) = self.heap.as_mut() {
                    let perms = Permissions {
                        user: true,
                        ..Permissions::RW
                    };
                    while cursor < last {
                        heap.pages.push(UserPage {
                            address: cursor,
                            frame: UserFrame::Reserved,
                            permissions: perms,
                            beyond_eof: false,
                            anonymous: true,
                            mapped: false,
                            locked: false,
                            lock_onfault,
                        });
                        cursor += PAGE_SIZE;
                    }
                }
            } else {
                may_add_frames = needed != 0;
                while cursor < last {
                    if let Err(error) = self.map_heap_page(cursor) {
                        // The attempt is rolled back: the pages of this attempt
                        // leave the address space again and the old break stands.
                        // The rollback itself can fail, and then the error of the
                        // rollback is the one that is reported.
                        self.unmap_heap_pages(first, cursor)?;
                        return Ok(HeapChange::RolledBack {
                            break_address: current,
                            error,
                        });
                    }
                    cursor += PAGE_SIZE;
                }
            }
        } else {
            let first = page_ceil(address);
            let last = page_ceil(current);
            if let Some(heap) = self.heap.as_mut() {
                let lo = heap.pages.partition_point(|p| p.address < first);
                let hi = heap.pages.partition_point(|p| p.address < last);
                heap.retired
                    .try_reserve(hi - lo)
                    .map_err(|_| UserError::OutOfMemory)?;
            }
            self.unmap_heap_pages(first, last)?;
        }
        if let Some(heap) = self.heap.as_mut() {
            heap.break_address = address;
        }
        // Extending with Reserved slots adds no resident pages. The fault
        // handler updates the peak after installing all prefaulted frames.
        if may_add_frames {
            self.record_resident_peak();
        }
        Ok(HeapChange::Changed {
            break_address: address,
        })
    }

    /// Release the frames of the pages that left the heap.
    ///
    /// # Safety
    /// The caller must have invalidated the translation cache after the last
    /// change of the heap, because a stale entry could still reach a frame
    /// that the pool has handed out again. One CPU runs the kernel and the
    /// interrupts are disabled, so no other reader can reach the frame
    /// between the invalidation and this call.
    pub unsafe fn release_retired(&mut self) {
        if let Some(heap) = self.heap.as_mut() {
            // Dropping the elements keeps the room of the list, so the next
            // change does not have to ask the allocator for memory.
            heap.retired.clear();
        }
    }

    /// Limit the number of frames that the space may still take.
    ///
    /// This is a controlled injection for the directed probe: it makes the
    /// failure of an allocation reachable without taking the memory of the
    /// machine. The frames that the space took before the call are not
    /// counted.
    #[cfg(feature = "user-probe")]
    pub fn set_frame_budget(&mut self, frames: usize) {
        self.frame_budget = Some(frames);
    }

    /// Remove one page of the heap, for the directed probe.
    ///
    /// The probe uses it to reach the error path of the removal.
    #[cfg(feature = "user-probe")]
    pub fn probe_remove_heap_page(&mut self, address: usize) -> Result<(), UserError> {
        let index = self
            .heap
            .as_ref()
            .and_then(|heap| heap.pages.iter().position(|page| page.address == address))
            .ok_or(UserError::NotMapped)?;
        self.remove_heap_page(index)
    }

    /// Make the next removal of a heap page fail.
    ///
    /// This is a controlled injection for the directed probe: the removal must
    /// fail, the page must stay mapped and its frame must stay with it.
    #[cfg(feature = "user-probe")]
    pub fn inject_unmap_failure(&mut self) {
        self.fail_next_unmap = true;
    }

    /// How many frames of the heap wait for their release.
    ///
    /// The count must be zero after every change that the kernel reported,
    /// because the kernel releases the retired frames right after it has
    /// invalidated the translation cache.
    pub fn retired_frames(&self) -> usize {
        self.heap.as_ref().map_or(0, |heap| heap.retired.len())
    }

    /// How many pages the heap has mapped.
    pub fn heap_pages(&self) -> usize {
        self.heap.as_ref().map_or(0, |heap| heap.pages.len())
    }

    /// Whether a user page is mapped.
    pub fn user_page_is_mapped(&self, address: usize) -> bool {
        self.tables
            .translate(&self.store, VirtAddr(address))
            .is_ok()
    }

    /// The whole mapping that covers the address, if there is one.
    ///
    /// The result names the physical address of the mapping, the size of the
    /// mapping and all of its permissions, so that a caller can state that a
    /// mapping did not change and not only that its permissions did not
    /// change.
    ///
    /// The result is a copy: the space hands out no reference to its page
    /// tables and no way to change them, so a caller cannot use the query to
    /// reach the tables of the space.
    pub fn mapping_at(&self, address: usize) -> Option<Mapping> {
        self.tables.translate(&self.store, VirtAddr(address)).ok()
    }

    /// Translate one user address including lazily unmapped forked pages.
    pub fn logical_mapping_at(&self, address: usize) -> Option<Mapping> {
        self.translate_user(address).ok()
    }

    /// Retain the backing of a previously validated shared futex address.
    /// Private mappings have an address-space key and need no backing lease.
    pub fn shared_futex_page(&self, address: usize) -> Option<SharedFutexPage<'pool, 'storage>> {
        let page_va = address & !(PAGE_SIZE - 1);
        if let Some(page) = self.owned_page(page_va) {
            return match &page.frame {
                UserFrame::Shared(page) if !page.beyond_eof() => {
                    Some(SharedFutexPage::File(page.clone()))
                }
                UserFrame::SharedAnon(frame) => Some(SharedFutexPage::Anonymous(frame.clone())),
                _ => None,
            };
        }
        let vma = self.shared_vmas_ref()?.find(page_va)?;
        if vma.is_beyond_eof(page_va) {
            return None;
        }
        let shared = vma.mapping.page_at(vma.rel_page(page_va))?;
        Some(SharedFutexPage::File(shared))
    }

    /// How many heap requests were refused.
    ///
    /// The count lets the kernel report the refusals after the program
    /// stopped, without writing into the output of the program itself.
    pub fn refused_breaks(&self) -> usize {
        self.refused_breaks as usize
    }

    /// Map one page of the heap.
    ///
    /// A heap page is readable and writable, but never executable, so the
    /// user bit and the strict policy of the kernel both hold.
    fn map_heap_page(&mut self, address: usize) -> Result<(), UserError> {
        if !self.eager_anonymous() {
            let heap = self.heap.as_mut().ok_or(UserError::OutOfRange)?;
            Self::insert_page_sorted(
                &mut heap.pages,
                UserPage {
                    address,
                    frame: UserFrame::Reserved,
                    permissions: Permissions {
                        user: true,
                        ..Permissions::RW
                    },
                    beyond_eof: false,
                    anonymous: true,
                    mapped: false,
                    locked: self.mlock_future && !self.mlock_future_onfault,
                    lock_onfault: self.mlock_future && self.mlock_future_onfault,
                },
            );
            return Ok(());
        }
        // A heap page is readable and writable, but never executable, so the
        // user bit and the strict policy of the kernel both hold.
        let owned = self.map_fresh_user_page(address, Permissions::RW, UserPagePolicy::Strict)?;
        let heap = self.heap.as_mut().ok_or(UserError::OutOfRange)?;
        Self::insert_page_sorted(
            &mut heap.pages,
            UserPage {
                address,
                frame: UserFrame::Private(owned),
                permissions: Permissions {
                    user: true,
                    ..Permissions::RW
                },
                beyond_eof: false,
                anonymous: true,
                mapped: true,
                locked: self.mlock_future,
                lock_onfault: false,
            },
        );
        self.resident_pages += 1;
        Ok(())
    }

    /// Take the pages in `[first, last)` out of the address space.
    ///
    /// Their frames move into the retired list, so they are released only
    /// after the translation cache has been invalidated. Empty intermediate
    /// page tables stay with the space until it is destroyed; they are
    /// released then, and not earlier.
    fn unmap_heap_pages(&mut self, first: usize, last: usize) -> Result<(), UserError> {
        let Some((lo, hi)) = self.heap.as_ref().map(|heap| {
            (
                heap.pages.partition_point(|p| p.address < first),
                heap.pages.partition_point(|p| p.address < last),
            )
        }) else {
            return Ok(());
        };
        for index in (lo..hi).rev() {
            self.remove_heap_page(index)?;
        }
        Ok(())
    }

    /// Remove one page of the heap.
    ///
    /// The mapping must still be the one that the page owns, and the removal
    /// of the leaf must succeed. If either of them fails, the page keeps its
    /// frame, because the page may still be mapped. The frame of a removed
    /// page is retired, and it is released only after the translation cache
    /// has been invalidated.
    fn remove_heap_page(&mut self, index: usize) -> Result<(), UserError> {
        let address = {
            let heap = self.heap.as_ref().ok_or(UserError::HeapInvariant)?;
            let page = heap.pages.get(index).ok_or(UserError::HeapInvariant)?;
            page.address
        };
        #[cfg(feature = "user-probe")]
        if self.fail_next_unmap {
            // The probe injects this failure, so that the error path of the
            // removal is reachable without breaking an invariant.
            self.fail_next_unmap = false;
            return Err(UserError::Page(PageError::NotMapped));
        }
        let page = &self.heap.as_ref().ok_or(UserError::HeapInvariant)?.pages[index];
        self.verify_owned_page(page)?;
        if page.mapped {
            self.tables
                .unmap(&mut self.store, VirtAddr(address))
                .map_err(UserError::Page)?;
            self.clear_tlb_cache();
        }
        // The leaf is gone; the frame is retired and waits for the
        // invalidation of the translation cache.
        let heap = self.heap.as_mut().ok_or(UserError::HeapInvariant)?;
        let page = heap.pages.remove(index);
        if Self::is_resident_page(&page) {
            self.resident_pages -= 1;
        }
        heap.retired.push(page.frame);
        Ok(())
    }

    /// Translate one user address and return its mapping, falling back to
    /// logical ownership metadata for lazily unmapped forked pages.
    fn translate_user(&self, address: usize) -> Result<super::paging::Mapping, UserError> {
        match self.tables.translate(&self.store, VirtAddr(address)) {
            Ok(mapping) => Ok(mapping),
            Err(PageError::NotMapped) => {
                let page_va = address & !(PAGE_SIZE - 1);
                if let Some(page) = self.owned_page(page_va) {
                    if !page.mapped && page.visible() {
                        if let Some(phys) = page.frame.address() {
                            return Ok(super::paging::Mapping {
                                physical: PhysAddr(phys.0 + (address & (PAGE_SIZE - 1))),
                                size: PAGE_SIZE,
                                permissions: page.effective_pte_permissions(),
                            });
                        }
                    }
                }
                if let Some(vma) = self.shared_vmas_ref().and_then(|s| s.find(page_va)) {
                    if vma.visible() {
                        // SAFETY: `vma.mapping` keeps the RAMFS lease live on the sole hart.
                        if let Some(phys) =
                            unsafe { vma.mapping.page_identity_address(vma.rel_page(page_va)) }
                        {
                            return Ok(super::paging::Mapping {
                                physical: PhysAddr(phys.0 + (address & (PAGE_SIZE - 1))),
                                size: PAGE_SIZE,
                                permissions: vma.permissions,
                            });
                        }
                    }
                }
                if let Some(vma) = self.ro_vmas_ref().and_then(|r| r.find(page_va)) {
                    if vma.visible() {
                        let phys = vma.phys_at(page_va);
                        return Ok(super::paging::Mapping {
                            physical: PhysAddr(phys.0 + (address & (PAGE_SIZE - 1))),
                            size: PAGE_SIZE,
                            permissions: vma.permissions,
                        });
                    }
                }
                Err(UserError::NotMapped)
            }
            Err(error) => Err(UserError::Page(error)),
        }
    }

    /// Check that the whole range is mapped, user readable and not a device.
    pub fn check_readable(&self, address: usize, length: usize) -> Result<(), UserError> {
        self.check_access(address, length, false)
    }

    /// Check that the whole range is mapped, user writable and not a device.
    pub fn check_writable(&self, address: usize, length: usize) -> Result<(), UserError> {
        self.check_access(address, length, true)
    }

    /// Check whether `page_va` is a demand-zero (`UserFrame::Reserved` or
    /// unmaterialized `AnonVma`) anonymous page whose logical permissions
    /// permit the requested access.
    pub(super) fn is_demand_accessible(&self, page_va: usize, write: bool) -> bool {
        if let Some(p) = self.owned_page(page_va) {
            return p.anonymous
                && !p.beyond_eof
                && matches!(p.frame, UserFrame::Reserved)
                && if write {
                    p.permissions.write
                } else {
                    p.permissions.read
                };
        }
        self.anon_vmas.find(page_va).is_some_and(|vma| {
            if write {
                vma.permissions.write
            } else {
                vma.permissions.read
            }
        })
    }

    /// Eagerly install hardware PTEs for a contiguous window `[-back_pages, +fwd_pages]`
    /// of lazily-unmapped (`!mapped && visible()`) forked pages around `center_va`
    /// within the same 2 MiB chunk (or heap).
    /// Returns the inclusive `(lo, hi)` VA range of newly mapped pages, if any.
    pub fn premap_lazy_window(
        &mut self,
        center_va: usize,
        back_pages: usize,
        fwd_pages: usize,
    ) -> Option<(usize, usize)> {
        user_window_end(center_va)?;
        const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
        let page_va = center_va & !(PAGE_SIZE - 1);
        let mut mapped_range: Option<(usize, usize)> = None;
        let base = page_va & CHUNK_MASK;
        if let Ok(ci) = self.pages.chunk_index(base) {
            if let Ok(idx) = self.pages.as_slice()[ci].find_index(page_va) {
                let len = self.pages.as_slice()[ci].pages.len();
                let start = idx.saturating_sub(back_pages);
                let end = (idx + fwd_pages + 1).min(len);
                let mut l0_base = usize::MAX;
                let mut l0_table = PhysAddr(0);
                #[cfg(target_arch = "loongarch64")]
                let mut last_premap_va = usize::MAX;
                for i in start..end {
                    let page = &self.pages.as_slice()[ci].pages[i];
                    if page.mapped || !page.visible() {
                        continue;
                    }
                    let expected = page_va
                        .wrapping_add(i.wrapping_mul(PAGE_SIZE))
                        .wrapping_sub(idx.wrapping_mul(PAGE_SIZE));
                    if page.address != expected {
                        continue;
                    }
                    let Some(phys) = page.frame.address() else {
                        continue;
                    };
                    let va = page.address;
                    let perm = page.effective_pte_permissions();
                    let tbl_base = va & L0_MASK;
                    let mapped = if tbl_base == l0_base {
                        if let Ok(encoded) = self.tables.encode_l0_leaf(phys, perm) {
                            let slot = (va >> 12) & 511;
                            // SAFETY: `l0_table` ownership was verified when cached and `slot < 512`.
                            if unsafe { self.store.read_slot_verified(l0_table, slot) } & 1 == 0 {
                                unsafe { self.store.write_slot_verified(l0_table, slot, encoded) };
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else {
                        match self
                            .tables
                            .map_page_l0(&mut self.store, VirtAddr(va), phys, perm)
                        {
                            Ok(tbl) => {
                                if self.store.verify_owned_table(tbl).is_ok() {
                                    l0_base = tbl_base;
                                    l0_table = tbl;
                                }
                                true
                            }
                            Err(_) => false,
                        }
                    };
                    if mapped {
                        self.pages.as_mut_slice()[ci].pages[i].mapped = true;
                        #[cfg(target_arch = "loongarch64")]
                        {
                            // On LoongArch48, STLB entries cover aligned 8 KiB even/odd
                            // pairs; check the hardware L0 buddy slot (`slot ^ 1`) so
                            // cross-region buddies (e.g. `.bss` in `self.pages` paired
                            // with the first `self.heap` page) are never missed.
                            let buddy = va ^ PAGE_SIZE;
                            let buddy_slot = ((va >> 12) & 511) ^ 1;
                            let buddy_was_mapped = buddy == page_va
                                || (buddy != last_premap_va
                                    && (tbl_base != l0_base
                                        || (unsafe {
                                            // SAFETY: `tbl_base == l0_base` guarantees `l0_table`
                                            // passed `verify_owned_table` and covers `va`/`buddy`;
                                            // `buddy_slot < 512` on the sole hart with SIE=0.
                                            self.store.read_slot_verified(l0_table, buddy_slot)
                                        } & 1)
                                            != 0));
                            last_premap_va = va;
                            if buddy_was_mapped {
                                mapped_range = Some(match mapped_range {
                                    None => (va, va),
                                    Some((lo, hi)) => (lo.min(va), hi.max(va)),
                                });
                            }
                        }
                        #[cfg(not(target_arch = "loongarch64"))]
                        {
                            mapped_range = Some(match mapped_range {
                                None => (va, va),
                                Some((lo, hi)) => (lo.min(va), hi.max(va)),
                            });
                        }
                    } else {
                        break;
                    }
                }
                return mapped_range;
            }
        }
        if let Some(h) = self.heap.as_ref() {
            if let Ok(idx) = h.pages.binary_search_by_key(&page_va, |p| p.address) {
                let start = idx.saturating_sub(back_pages);
                let end = (idx + fwd_pages + 1).min(h.pages.len());
                let mut l0_base = usize::MAX;
                let mut l0_table = PhysAddr(0);
                #[cfg(target_arch = "loongarch64")]
                let mut last_premap_va = usize::MAX;
                for i in start..end {
                    let info = self.heap.as_ref().and_then(|h| {
                        let page = h.pages.get(i)?;
                        let expected = page_va
                            .wrapping_add(i.wrapping_mul(PAGE_SIZE))
                            .wrapping_sub(idx.wrapping_mul(PAGE_SIZE));
                        if page.address == expected && !page.mapped && page.visible() {
                            Some((
                                page.address,
                                page.frame.address()?,
                                page.effective_pte_permissions(),
                            ))
                        } else {
                            None
                        }
                    });
                    let Some((va, phys, perm)) = info else {
                        continue;
                    };
                    let tbl_base = va & L0_MASK;
                    let mapped = if tbl_base == l0_base {
                        if let Ok(encoded) = self.tables.encode_l0_leaf(phys, perm) {
                            let slot = (va >> 12) & 511;
                            // SAFETY: `l0_table` ownership was verified when cached and `slot < 512`.
                            if unsafe { self.store.read_slot_verified(l0_table, slot) } & 1 == 0 {
                                unsafe { self.store.write_slot_verified(l0_table, slot, encoded) };
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else {
                        match self
                            .tables
                            .map_page_l0(&mut self.store, VirtAddr(va), phys, perm)
                        {
                            Ok(tbl) => {
                                if self.store.verify_owned_table(tbl).is_ok() {
                                    l0_base = tbl_base;
                                    l0_table = tbl;
                                }
                                true
                            }
                            Err(_) => false,
                        }
                    };
                    if mapped {
                        self.heap.as_mut().expect("heap").pages[i].mapped = true;
                        #[cfg(target_arch = "loongarch64")]
                        {
                            let buddy = va ^ PAGE_SIZE;
                            let buddy_slot = ((va >> 12) & 511) ^ 1;
                            let need_flush = buddy == page_va
                                || (buddy != last_premap_va
                                    && (tbl_base != l0_base
                                        || (unsafe {
                                            // SAFETY: `tbl_base == l0_base` guarantees `l0_table`
                                            // passed `verify_owned_table` and covers `va`/`buddy`;
                                            // `buddy_slot < 512` on the sole hart with SIE=0.
                                            self.store.read_slot_verified(l0_table, buddy_slot)
                                        } & 1)
                                            != 0));
                            last_premap_va = va;
                            if need_flush {
                                mapped_range = Some(match mapped_range {
                                    None => (va, va),
                                    Some((lo, hi)) => (lo.min(va), hi.max(va)),
                                });
                            }
                        }
                        #[cfg(not(target_arch = "loongarch64"))]
                        {
                            mapped_range = Some(match mapped_range {
                                None => (va, va),
                                Some((lo, hi)) => (lo.min(va), hi.max(va)),
                            });
                        }
                    } else {
                        break;
                    }
                }
            }
        }
        mapped_range
    }

    /// Resolve a demand-zero or lazy-fork page fault at `address`.
    ///
    /// Uses a verified L0 page-table cursor (`encode_l0_leaf` + `write_slot_verified`)
    /// and stack-staged insertion into the 2 MiB `PageChunk` so sequential demand
    /// faults perform zero intermediate `Vec` allocations and zero `owns()` scans.
    pub fn resolve_demand_fault(
        &mut self,
        address: usize,
        read: bool,
        write: bool,
        exec: bool,
    ) -> Result<bool, UserError> {
        let page_va = address & !(PAGE_SIZE - 1);
        // 1. Check materialized pages in `self.pages` (lazy-forked `!mapped` page).
        if let Some(page) = self.pages.get(page_va) {
            if (!page.permissions.read && !page.permissions.write && !page.permissions.execute)
                || (read && !page.permissions.read)
                || (write && !page.permissions.write)
                || (exec && !page.permissions.execute)
                || page.beyond_eof
                || page.mapped
            {
                return Ok(false);
            }
            if write && page.permissions.write && matches!(page.frame, UserFrame::Cow(_)) {
                return self.resolve_cow_fault(page_va);
            }
            let Some(phys) = page.frame.address() else {
                return Ok(false);
            };
            let pte_perms = page.effective_pte_permissions();
            self.tables
                .map(
                    &mut self.store,
                    VirtAddr(page_va),
                    phys,
                    PAGE_SIZE,
                    pte_perms,
                )
                .map_err(UserError::Page)?;
            self.pages.get_mut(page_va).expect("checked page").mapped = true;
            let extra = self.premap_lazy_window(page_va, 4, 28);
            #[cfg(target_arch = "loongarch64")]
            {
                let (lo, hi) = match extra {
                    Some((elo, ehi)) => (page_va.min(elo), page_va.max(ehi)),
                    None => (page_va, page_va),
                };
                self.record_va_flush(lo, hi);
            }
            #[cfg(not(target_arch = "loongarch64"))]
            let _ = extra;
            return Ok(true);
        }

        // 2. Check unmaterialized `AnonVma` demand-zero regions outside `self.heap`.
        if let Some(&vma) = self.anon_vmas.find(page_va) {
            let perms = vma.permissions;
            if (!perms.read && !perms.write && !perms.execute)
                || (read && !perms.read)
                || (write && !perms.write)
                || (exec && !perms.execute)
            {
                return Ok(false);
            }
            let chunk_base = page_va & CHUNK_MASK;
            let chunk_end = chunk_base + CHUNK_SIZE;
            let vma_bound = vma.end.min(chunk_end);
            // Require 2 consecutive prior mapped pages (`prev1 && prev2`) before
            // prefaulting 4 pages so adjacent-block header/footer touches across
            // coalesced `AnonVma`s (`musl-la` `mallocng` `b_malloc_big1/2`) never
            // falsely trigger 4..16-page zeroing; sustained sequential scans
            // (>= 4 prior pages mapped) ramp to 16 pages.
            let prev1 = page_va > vma.start
                && self
                    .pages
                    .get(page_va - PAGE_SIZE)
                    .is_some_and(|p| p.mapped);
            let prev2 = prev1
                && page_va >= vma.start + 2 * PAGE_SIZE
                && self
                    .pages
                    .get(page_va - 2 * PAGE_SIZE)
                    .is_some_and(|p| p.mapped);
            let mut limit = if prev2 && !vma.lock_onfault {
                let prev4 = page_va >= vma.start + 4 * PAGE_SIZE
                    && self
                        .pages
                        .get(page_va - 4 * PAGE_SIZE)
                        .is_some_and(|p| p.mapped);
                let cap = if prev4 { 16 } else { 4 };
                ((vma_bound - page_va) / PAGE_SIZE).min(cap)
            } else {
                1usize
            };
            // Stop strictly before any already-materialized page in this chunk.
            if limit > 1 {
                if let Ok(ci) = self.pages.chunk_index(chunk_base) {
                    let chunk = &self.pages.as_slice()[ci];
                    let next_idx = chunk.pages.partition_point(|p| p.address < page_va);
                    if let Some(existing) = chunk.pages.get(next_idx) {
                        if existing.address < page_va + limit * PAGE_SIZE {
                            limit = (existing.address - page_va) / PAGE_SIZE;
                        }
                    }
                }
            }
            if limit == 0 {
                return Ok(false);
            }
            if limit == 1 {
                let owned = self.allocate_user_frame()?;
                let phys = owned.address();
                self.tables
                    .map_page_l0(&mut self.store, VirtAddr(page_va), phys, perms)
                    .map_err(UserError::Page)?;
                let page = UserPage {
                    address: page_va,
                    frame: UserFrame::Private(owned),
                    permissions: perms,
                    beyond_eof: false,
                    anonymous: true,
                    mapped: true,
                    locked: vma.locked || vma.lock_onfault,
                    lock_onfault: false,
                };
                if let Err(err) = self.pages.insert_page(
                    page,
                    self.aux_vmas.as_deref_mut().map(|a| &mut a.spare_chunk_vec),
                ) {
                    let _ = self.tables.unmap(&mut self.store, VirtAddr(page_va));
                    return Err(err);
                }
                #[cfg(target_arch = "loongarch64")]
                self.record_va_flush(page_va, page_va);
                self.clear_demand_zero_cache_if_needed();
                self.resident_pages += 1;
                self.record_resident_peak();
                return Ok(true);
            }
            return self.resolve_anon_vma_batch(page_va, chunk_base, perms, vma.locked, limit);
        }

        // 2b. Check compact `SharedFileVma` (`MAP_SHARED` RAM-file mappings):
        // map up to 128 contiguous in-EOF pages (512 KiB) inside the same 2 MiB
        // L0 table in one tight verified loop (`lat_mmap`, `bw_mmap_rd` hot path).
        if let Some((perms, batch_count, rel_start, prev_mapped, mapping)) =
            self.shared_vmas_ref().and_then(|s| {
                let vma = s.find(page_va)?;
                if !vma.visible()
                    || vma.is_beyond_eof(page_va)
                    || (read && !vma.permissions.read)
                    || (write && !vma.permissions.write)
                    || (exec && !vma.permissions.execute)
                {
                    return None;
                }
                const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
                let l0_end = (page_va & L0_MASK) + 512 * PAGE_SIZE;
                let bound = vma.in_eof_end().min(l0_end);
                let count = ((bound - page_va) / PAGE_SIZE).min(128);
                if count == 0 {
                    return None;
                }
                Some((
                    vma.permissions,
                    count,
                    vma.rel_page(page_va),
                    vma.mapped_lo < vma.mapped_hi,
                    vma.mapping.clone(),
                ))
            })
        {
            let mut phys_addrs = [PhysAddr(0); 128];
            // SAFETY: `mapping` keeps the RAMFS lease live; sole hart with SIE=0.
            let got = unsafe {
                mapping.fill_identity_addresses(rel_start, &mut phys_addrs[..batch_count])
            };
            if got == 0 {
                return Ok(false);
            }
            let l0_table = self
                .tables
                .map_page_l0(&mut self.store, VirtAddr(page_va), phys_addrs[0], perms)
                .map_err(UserError::Page)?;
            let l0_verified = self.store.verify_owned_table(l0_table).is_ok();
            #[cfg(target_arch = "loongarch64")]
            let mut flush_lo = page_va;
            #[cfg(target_arch = "loongarch64")]
            let mut flush_hi = page_va;
            #[cfg(target_arch = "loongarch64")]
            {
                if l0_verified && (page_va & PAGE_SIZE) != 0 {
                    let prev_slot = ((page_va >> 12) & 511) - 1;
                    // SAFETY: `l0_table` passed `verify_owned_table`; `page_va` is odd so `prev_slot < 511`.
                    if (unsafe { self.store.read_slot_verified(l0_table, prev_slot) } & 1) != 0 {
                        flush_lo = flush_lo.min(page_va);
                    }
                }
            }
            let mut last_va = page_va;
            for (step, &phys) in phys_addrs[1..got].iter().enumerate() {
                let va = page_va + (step + 1) * PAGE_SIZE;
                let slot = (va >> 12) & 511;
                if l0_verified {
                    // SAFETY: `l0_table` passed `verify_owned_table` and covers `[page_va, bound)`.
                    if (unsafe { self.store.read_slot_verified(l0_table, slot) } & 1) != 0 {
                        break;
                    }
                    let Ok(encoded) = self.tables.encode_l0_leaf(phys, perms) else {
                        break;
                    };
                    #[cfg(target_arch = "loongarch64")]
                    if prev_mapped {
                        let buddy_slot = slot ^ 1;
                        let buddy_va = va ^ PAGE_SIZE;
                        if buddy_va < page_va || buddy_va > va {
                            // SAFETY: `l0_table` verified and `buddy_slot < 512`.
                            if (unsafe { self.store.read_slot_verified(l0_table, buddy_slot) } & 1)
                                != 0
                            {
                                flush_lo = flush_lo.min(va);
                                flush_hi = flush_hi.max(va);
                            }
                        }
                    }
                    // SAFETY: `l0_table` verified, slot was `V=0`, `slot < 512`.
                    unsafe {
                        self.store.write_slot_verified(l0_table, slot, encoded);
                    }
                } else if self
                    .tables
                    .map_l0_slot(&mut self.store, l0_table, slot, phys, perms)
                    .is_err()
                {
                    break;
                }
                last_va = va;
            }
            #[cfg(target_arch = "loongarch64")]
            {
                if (last_va & PAGE_SIZE) == 0 {
                    let next_mapped = if l0_verified {
                        let buddy_slot = ((last_va >> 12) & 511) + 1;
                        // SAFETY: `l0_table` verified; `last_va` is even so `buddy_slot <= 511`.
                        (unsafe { self.store.read_slot_verified(l0_table, buddy_slot) } & 1) != 0
                    } else {
                        self.user_page_is_mapped(last_va + PAGE_SIZE)
                    };
                    if next_mapped {
                        flush_hi = flush_hi.max(last_va);
                    }
                }
                self.record_va_flush(flush_lo, flush_hi);
            }
            #[cfg(not(target_arch = "loongarch64"))]
            let _ = prev_mapped;
            if let Some(vma) = self
                .aux_vmas
                .as_deref_mut()
                .and_then(|a| a.shared.find_mut(page_va))
            {
                vma.mapped_lo = vma.mapped_lo.min(page_va);
                vma.mapped_hi = vma.mapped_hi.max(last_va + PAGE_SIZE);
            }
            return Ok(true);
        }

        // 2c. Check compact `RoVma` (immutable read-only ELF segments > 1024 pages
        // or lazily unmapped ranges): map up to 128 contiguous pages in one L0 table.
        if let Some((perms, batch_count, rel_start, prev_mapped, seg)) =
            self.ro_vmas_ref().and_then(|r| {
                let vma = r.find(page_va)?;
                if !vma.visible()
                    || (read && !vma.permissions.read)
                    || (write && !vma.permissions.write)
                    || (exec && !vma.permissions.execute)
                {
                    return None;
                }
                const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
                let l0_end = (page_va & L0_MASK) + 512 * PAGE_SIZE;
                let bound = vma.end.min(l0_end);
                let count = ((bound - page_va) / PAGE_SIZE).min(128);
                if count == 0 {
                    return None;
                }
                Some((
                    vma.permissions,
                    count,
                    vma.rel_page(page_va),
                    vma.mapped_lo < vma.mapped_hi,
                    Rc::clone(&vma.segment),
                ))
            })
        {
            let slice = &seg.phys_addrs[rel_start..rel_start + batch_count];
            let l0_table = self
                .tables
                .map_page_l0(
                    &mut self.store,
                    VirtAddr(page_va),
                    PhysAddr(slice[0]),
                    perms,
                )
                .map_err(UserError::Page)?;
            let l0_verified = self.store.verify_owned_table(l0_table).is_ok();
            #[cfg(target_arch = "loongarch64")]
            let mut flush_lo = page_va;
            #[cfg(target_arch = "loongarch64")]
            let mut flush_hi = page_va;
            #[cfg(target_arch = "loongarch64")]
            {
                if l0_verified && (page_va & PAGE_SIZE) != 0 {
                    let prev_slot = ((page_va >> 12) & 511) - 1;
                    // SAFETY: `l0_table` verified; `page_va` is odd so `prev_slot < 511`.
                    if (unsafe { self.store.read_slot_verified(l0_table, prev_slot) } & 1) != 0 {
                        flush_lo = flush_lo.min(page_va);
                    }
                }
            }
            let mut last_va = page_va;
            for (step, &pa) in slice[1..].iter().enumerate() {
                let va = page_va + (step + 1) * PAGE_SIZE;
                let slot = (va >> 12) & 511;
                let phys = PhysAddr(pa);
                if l0_verified {
                    // SAFETY: `l0_table` passed `verify_owned_table` and covers `[page_va, bound)`.
                    if (unsafe { self.store.read_slot_verified(l0_table, slot) } & 1) != 0 {
                        break;
                    }
                    let Ok(encoded) = self.tables.encode_l0_leaf(phys, perms) else {
                        break;
                    };
                    #[cfg(target_arch = "loongarch64")]
                    if prev_mapped {
                        let buddy_slot = slot ^ 1;
                        let buddy_va = va ^ PAGE_SIZE;
                        if buddy_va < page_va || buddy_va > va {
                            // SAFETY: `l0_table` verified and `buddy_slot < 512`.
                            if (unsafe { self.store.read_slot_verified(l0_table, buddy_slot) } & 1)
                                != 0
                            {
                                flush_lo = flush_lo.min(va);
                                flush_hi = flush_hi.max(va);
                            }
                        }
                    }
                    // SAFETY: `l0_table` verified, slot was `V=0`, `slot < 512`.
                    unsafe {
                        self.store.write_slot_verified(l0_table, slot, encoded);
                    }
                } else if self
                    .tables
                    .map_l0_slot(&mut self.store, l0_table, slot, phys, perms)
                    .is_err()
                {
                    break;
                }
                last_va = va;
            }
            #[cfg(target_arch = "loongarch64")]
            {
                if (last_va & PAGE_SIZE) == 0 {
                    let next_mapped = if l0_verified {
                        let buddy_slot = ((last_va >> 12) & 511) + 1;
                        // SAFETY: `l0_table` verified; `last_va` is even so `buddy_slot <= 511`.
                        (unsafe { self.store.read_slot_verified(l0_table, buddy_slot) } & 1) != 0
                    } else {
                        self.user_page_is_mapped(last_va + PAGE_SIZE)
                    };
                    if next_mapped {
                        flush_hi = flush_hi.max(last_va);
                    }
                }
                self.record_va_flush(flush_lo, flush_hi);
            }
            #[cfg(not(target_arch = "loongarch64"))]
            let _ = prev_mapped;
            if let Some(vma) = self
                .aux_vmas
                .as_deref_mut()
                .and_then(|a| a.ro.find_mut(page_va))
            {
                vma.mapped_lo = vma.mapped_lo.min(page_va);
                vma.mapped_hi = vma.mapped_hi.max(last_va + PAGE_SIZE);
            }
            return Ok(true);
        }

        // 3. Check `self.heap` (`brk`) pages (lazy-forked or `Reserved`).
        let Some(idx) = self
            .heap
            .as_ref()
            .and_then(|h| h.pages.binary_search_by_key(&page_va, |p| p.address).ok())
        else {
            return Ok(false);
        };
        let (lazy_existing, perms) = {
            let page = &self.heap.as_ref().expect("heap").pages[idx];
            if (!page.permissions.read && !page.permissions.write && !page.permissions.execute)
                || (read && !page.permissions.read)
                || (write && !page.permissions.write)
                || (exec && !page.permissions.execute)
                || page.beyond_eof
            {
                return Ok(false);
            }
            if !page.mapped && !matches!(page.frame, UserFrame::Reserved) {
                if write && page.permissions.write && matches!(page.frame, UserFrame::Cow(_)) {
                    return self.resolve_cow_fault(page_va);
                }
                let Some(phys) = page.frame.address() else {
                    return Ok(false);
                };
                (
                    Some((phys, page.effective_pte_permissions())),
                    page.permissions,
                )
            } else if page.anonymous && matches!(page.frame, UserFrame::Reserved) {
                (None, page.permissions)
            } else {
                return Ok(false);
            }
        };
        if let Some((phys, pte_perms)) = lazy_existing {
            self.tables
                .map(
                    &mut self.store,
                    VirtAddr(page_va),
                    phys,
                    PAGE_SIZE,
                    pte_perms,
                )
                .map_err(UserError::Page)?;
            self.heap.as_mut().expect("heap").pages[idx].mapped = true;
            let extra = self.premap_lazy_window(page_va, 4, 28);
            #[cfg(target_arch = "loongarch64")]
            {
                let (lo, hi) = match extra {
                    Some((elo, ehi)) => (page_va.min(elo), page_va.max(ehi)),
                    None => (page_va, page_va),
                };
                self.record_va_flush(lo, hi);
            }
            #[cfg(not(target_arch = "loongarch64"))]
            let _ = extra;
            return Ok(true);
        }
        // Require 2 consecutive prior materialized pages (`prev1 && prev2`)
        // before prefaulting 4 pages on `self.heap` (`brk`) so adjacent-block
        // boundary touches stay at 1 page; sustained sequential scans ramp to 32.
        let mut heap_limit = 1usize;
        if let Some(h) = self.heap.as_ref() {
            let cur_page = &h.pages[idx];
            let prev2 = !cur_page.lock_onfault
                && idx >= 2
                && h.pages[idx - 1].address == page_va.wrapping_sub(PAGE_SIZE)
                && h.pages[idx - 1].mapped
                && !matches!(h.pages[idx - 1].frame, UserFrame::Reserved)
                && h.pages[idx - 2].address == page_va.wrapping_sub(2 * PAGE_SIZE)
                && h.pages[idx - 2].mapped
                && !matches!(h.pages[idx - 2].frame, UserFrame::Reserved);
            if prev2 {
                let prev4 = idx >= 4
                    && h.pages[idx - 4].address == page_va.wrapping_sub(4 * PAGE_SIZE)
                    && h.pages[idx - 4].mapped
                    && !matches!(h.pages[idx - 4].frame, UserFrame::Reserved);
                let cap = if prev4 { 32 } else { 8 };
                while heap_limit < cap {
                    let next_va = page_va + heap_limit * PAGE_SIZE;
                    let can_prefault = h.pages.get(idx + heap_limit).is_some_and(|next| {
                        next.address == next_va
                            && next.anonymous
                            && !next.beyond_eof
                            && !next.lock_onfault
                            && matches!(next.frame, UserFrame::Reserved)
                            && next.permissions == perms
                    });
                    if !can_prefault {
                        break;
                    }
                    heap_limit += 1;
                }
            }
        }
        if heap_limit == 1 {
            let owned = self.allocate_user_frame()?;
            let phys = owned.address();
            self.tables
                .map_page_l0(&mut self.store, VirtAddr(page_va), phys, perms)
                .map_err(UserError::Page)?;
            {
                let hpage = &mut self.heap.as_mut().expect("heap").pages[idx];
                hpage.frame = UserFrame::Private(owned);
                hpage.mapped = true;
                if hpage.lock_onfault {
                    hpage.locked = true;
                    hpage.lock_onfault = false;
                }
            }
            #[cfg(target_arch = "loongarch64")]
            self.record_va_flush(page_va, page_va);
            self.clear_demand_zero_cache_if_needed();
            self.resident_pages += 1;
            self.record_resident_peak();
            return Ok(true);
        }
        self.resolve_heap_batch(idx, page_va, perms, heap_limit)
    }

    /// Out-of-line batch demand-zero materializer (`2..=64` pages) for `AnonVma`
    /// sequential fault-around so single-page faults pay zero stack-array setup.
    #[inline(never)]
    fn resolve_anon_vma_batch(
        &mut self,
        page_va: usize,
        chunk_base: usize,
        perms: Permissions,
        locked: bool,
        limit: usize,
    ) -> Result<bool, UserError> {
        let mut staged: [core::mem::MaybeUninit<UserPage<'pool, 'storage>>; 64] =
            [const { core::mem::MaybeUninit::uninit() }; 64];
        let mut got = 0usize;
        if cfg!(not(feature = "user-probe")) {
            let pool = self.store.pool;
            let ram = self.store.ram;
            pool.allocate_batch(limit, |frame| {
                // SAFETY: newly allocated exclusive RAM frame; zeroed before user map.
                unsafe { phys::zero_identity(ram, frame.address(), PAGE_SIZE) };
                staged[got].write(UserPage {
                    address: page_va + got * PAGE_SIZE,
                    frame: UserFrame::Private(frame),
                    permissions: perms,
                    beyond_eof: false,
                    anonymous: true,
                    mapped: true,
                    locked,
                    lock_onfault: false,
                });
                got += 1;
            });
            if got == 0 {
                return Err(UserError::NoFrames);
            }
        } else {
            let first = self.allocate_user_frame()?;
            staged[0].write(UserPage {
                address: page_va,
                frame: UserFrame::Private(first),
                permissions: perms,
                beyond_eof: false,
                anonymous: true,
                mapped: true,
                locked,
                lock_onfault: false,
            });
            got = 1;
            while got < limit {
                let Ok(extra) = self.allocate_user_frame() else {
                    break;
                };
                staged[got].write(UserPage {
                    address: page_va + got * PAGE_SIZE,
                    frame: UserFrame::Private(extra),
                    permissions: perms,
                    beyond_eof: false,
                    anonymous: true,
                    mapped: true,
                    locked,
                    lock_onfault: false,
                });
                got += 1;
            }
        }
        // SAFETY: `staged[0]` was initialized above with `UserFrame::Private`.
        let phys0 = unsafe { staged[0].assume_init_ref() }
            .frame
            .address()
            .expect("private frame");
        let l0_table =
            match self
                .tables
                .map_page_l0(&mut self.store, VirtAddr(page_va), phys0, perms)
            {
                Ok(tbl) => tbl,
                Err(err) => {
                    for item in &mut staged[..got] {
                        // SAFETY: `staged[..got]` is initialized and not yet inserted.
                        unsafe { item.assume_init_drop() };
                    }
                    return Err(UserError::Page(err));
                }
            };
        let l0_verified = self.store.verify_owned_table(l0_table).is_ok();
        let leaf_flags = if l0_verified {
            self.tables.l0_leaf_flags(perms).ok()
        } else {
            None
        };
        let is_sv39 = self.tables.format() == crate::paging::Format::Sv39;
        let l0_ptr = if leaf_flags.is_some() {
            // SAFETY: `l0_table` passed `verify_owned_table` above; sole hart SIE=0.
            Some(unsafe { self.store.table_ptr_verified(l0_table) })
        } else {
            None
        };
        let mut mapped_count = 1usize;
        while mapped_count < got {
            let next_va = page_va + mapped_count * PAGE_SIZE;
            // SAFETY: `staged[mapped_count]` was initialized above.
            let extra_phys = unsafe { staged[mapped_count].assume_init_ref() }
                .frame
                .address()
                .expect("private frame");
            let slot = (next_va >> 12) & 511;
            let mapped = if let (Some(flags), Some(ptr)) = (leaf_flags, l0_ptr) {
                let encoded = if is_sv39 {
                    ((extra_phys.0 as u64) >> 2) | flags
                } else {
                    (extra_phys.0 as u64) | flags
                };
                // SAFETY: `l0_table` verified, `next_va` lies inside
                // `chunk_base..chunk_end` and was verified unmapped, `slot < 512`.
                unsafe { ptr.add(slot).write(encoded) };
                true
            } else {
                self.tables
                    .map_l0_slot(&mut self.store, l0_table, slot, extra_phys, perms)
                    .is_ok()
            };
            if !mapped {
                break;
            }
            mapped_count += 1;
        }
        for item in &mut staged[mapped_count..got] {
            // SAFETY: initialized unmapped tail entries dropped before returning.
            unsafe { item.assume_init_drop() };
        }
        if mapped_count > 1 && l0_ptr.is_some() {
            core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
        }
        // SAFETY: `staged[..mapped_count]` is initialized, strictly sorted,
        // disjoint from existing chunk entries, and lies in `chunk_base`.
        if let Err(err) = unsafe {
            self.pages.insert_uninit_slice_in_chunk(
                chunk_base,
                &mut staged,
                mapped_count,
                self.aux_vmas.as_deref_mut().map(|a| &mut a.spare_chunk_vec),
            )
        } {
            for item in &mut staged[..mapped_count] {
                // SAFETY: initialized above and ownership stayed with us on Err.
                let page = unsafe { item.assume_init_read() };
                let _ = self.tables.unmap(&mut self.store, VirtAddr(page.address));
            }
            return Err(err);
        }
        let last_mapped_va = page_va + (mapped_count - 1) * PAGE_SIZE;
        #[cfg(target_arch = "loongarch64")]
        {
            let trailing_buddy_mapped = (last_mapped_va & PAGE_SIZE) == 0
                && if l0_verified {
                    let buddy_slot = ((last_mapped_va >> 12) & 511) + 1;
                    // SAFETY: `l0_table` passed `verify_owned_table` and covers
                    // `chunk_base..chunk_end`; `last_mapped_va` is even so
                    // `buddy_slot <= 511` lies in the same L0 table.
                    (unsafe { self.store.read_slot_verified(l0_table, buddy_slot) } & 1) != 0
                } else {
                    self.user_page_is_mapped(last_mapped_va + PAGE_SIZE)
                };
            if trailing_buddy_mapped {
                self.record_va_flush(page_va, last_mapped_va);
            } else {
                self.record_va_flush(page_va, page_va);
            }
        }
        #[cfg(not(target_arch = "loongarch64"))]
        let _ = last_mapped_va;
        self.clear_demand_zero_cache_if_needed();
        self.resident_pages += mapped_count as u32;
        self.record_resident_peak();
        Ok(true)
    }

    /// Out-of-line batch demand-zero materializer (`2..=64` pages) for `UserHeap`
    /// forward contiguous `Reserved` runs so single-page faults pay zero stack setup.
    #[inline(never)]
    fn resolve_heap_batch(
        &mut self,
        idx: usize,
        page_va: usize,
        perms: Permissions,
        heap_limit: usize,
    ) -> Result<bool, UserError> {
        const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
        let mut hframes: [core::mem::MaybeUninit<OwnedFrames<'pool, 'storage>>; 64] =
            [const { core::mem::MaybeUninit::uninit() }; 64];
        let mut hgot = 0usize;
        if cfg!(not(feature = "user-probe")) {
            let pool = self.store.pool;
            let ram = self.store.ram;
            pool.allocate_batch(heap_limit, |frame| {
                // SAFETY: newly allocated exclusive RAM frame; zeroed before user map.
                unsafe { phys::zero_identity(ram, frame.address(), PAGE_SIZE) };
                hframes[hgot].write(frame);
                hgot += 1;
            });
            if hgot == 0 {
                return Err(UserError::NoFrames);
            }
        } else {
            let first = self.allocate_user_frame()?;
            hframes[0].write(first);
            hgot = 1;
            while hgot < heap_limit {
                let Ok(extra) = self.allocate_user_frame() else {
                    break;
                };
                hframes[hgot].write(extra);
                hgot += 1;
            }
        }
        // SAFETY: `hframes[0]` was initialized above.
        let phys = unsafe { hframes[0].assume_init_ref() }.address();
        let mut l0_table =
            match self
                .tables
                .map_page_l0(&mut self.store, VirtAddr(page_va), phys, perms)
            {
                Ok(tbl) => tbl,
                Err(err) => {
                    for item in &mut hframes[..hgot] {
                        // SAFETY: `hframes[..hgot]` is initialized and not yet moved.
                        unsafe { item.assume_init_drop() };
                    }
                    return Err(UserError::Page(err));
                }
            };
        let mut l0_base = page_va & L0_MASK;
        let mut l0_verified = self.store.verify_owned_table(l0_table).is_ok();
        let leaf_flags = self.tables.l0_leaf_flags(perms).ok();
        let is_sv39 = self.tables.format() == crate::paging::Format::Sv39;
        let mut l0_ptr = if l0_verified && leaf_flags.is_some() {
            // SAFETY: `l0_table` passed `verify_owned_table`; sole hart SIE=0.
            Some(unsafe { self.store.table_ptr_verified(l0_table) })
        } else {
            None
        };
        // SAFETY: `hframes[0]` was initialized and mapped above; ownership moves to `heap.pages[idx]`.
        let owned = unsafe { hframes[0].assume_init_read() };
        {
            let hpage = &mut self.heap.as_mut().expect("heap").pages[idx];
            hpage.frame = UserFrame::Private(owned);
            hpage.mapped = true;
            if hpage.lock_onfault {
                hpage.locked = true;
                hpage.lock_onfault = false;
            }
        }
        let mut last_mapped_va = page_va;
        let mut mapped_count = 1usize;
        let mut wrote_direct = false;
        while mapped_count < hgot {
            let next_va = page_va + mapped_count * PAGE_SIZE;
            // SAFETY: `hframes[mapped_count]` was initialized above.
            let extra_phys = unsafe { hframes[mapped_count].assume_init_ref() }.address();
            let next_base = next_va & L0_MASK;
            let slot = (next_va >> 12) & 511;
            let mapped = if next_base == l0_base {
                if let (Some(flags), Some(ptr)) = (leaf_flags, l0_ptr) {
                    let encoded = if is_sv39 {
                        ((extra_phys.0 as u64) >> 2) | flags
                    } else {
                        (extra_phys.0 as u64) | flags
                    };
                    // SAFETY: `l0_table` verified, `next` was `Reserved`, `slot < 512`.
                    unsafe { ptr.add(slot).write(encoded) };
                    wrote_direct = true;
                    true
                } else if l0_verified {
                    if let Ok(encoded) = self.tables.encode_l0_leaf(extra_phys, perms) {
                        // SAFETY: `l0_table` ownership was verified, `next` was
                        // `Reserved` (unmapped), and `slot < 512`.
                        unsafe {
                            self.store.write_slot_verified(l0_table, slot, encoded);
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                match self
                    .tables
                    .map_page_l0(&mut self.store, VirtAddr(next_va), extra_phys, perms)
                {
                    Ok(tbl) => {
                        l0_base = next_base;
                        l0_table = tbl;
                        l0_verified = self.store.verify_owned_table(tbl).is_ok();
                        l0_ptr = if l0_verified && leaf_flags.is_some() {
                            // SAFETY: `l0_table` just passed `verify_owned_table`.
                            Some(unsafe { self.store.table_ptr_verified(l0_table) })
                        } else {
                            None
                        };
                        true
                    }
                    Err(_) => false,
                }
            };
            if !mapped {
                break;
            }
            // SAFETY: `hframes[mapped_count]` was initialized and mapped above.
            let extra = unsafe { hframes[mapped_count].assume_init_read() };
            let hp = &mut self.heap.as_mut().expect("heap").pages[idx + mapped_count];
            hp.frame = UserFrame::Private(extra);
            hp.mapped = true;
            last_mapped_va = next_va;
            mapped_count += 1;
        }
        for item in &mut hframes[mapped_count..hgot] {
            // SAFETY: unmapped initialized tail frames dropped before returning.
            unsafe { item.assume_init_drop() };
        }
        if wrote_direct {
            core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
        }
        #[cfg(target_arch = "loongarch64")]
        {
            let trailing_buddy_mapped = (last_mapped_va & PAGE_SIZE) == 0
                && if l0_verified && (last_mapped_va & L0_MASK) == l0_base {
                    let buddy_slot = ((last_mapped_va >> 12) & 511) + 1;
                    // SAFETY: `l0_table` passed `verify_owned_table` and covers
                    // `last_mapped_va`; `last_mapped_va` is even so `buddy_slot <= 511`.
                    (unsafe { self.store.read_slot_verified(l0_table, buddy_slot) } & 1) != 0
                } else {
                    self.user_page_is_mapped(last_mapped_va + PAGE_SIZE)
                };
            if trailing_buddy_mapped {
                self.record_va_flush(page_va, last_mapped_va);
            } else {
                self.record_va_flush(page_va, page_va);
            }
        }
        #[cfg(not(target_arch = "loongarch64"))]
        let _ = last_mapped_va;
        self.clear_demand_zero_cache_if_needed();
        self.resident_pages += mapped_count as u32;
        self.record_resident_peak();
        Ok(true)
    }

    fn check_access(&self, address: usize, length: usize, write: bool) -> Result<(), UserError> {
        validate_user_range(address, length)?;
        let end = address + length;
        let mut cursor = address;
        while cursor < end {
            let mapping = match self.translate_user(cursor) {
                Ok(m) => m,
                Err(UserError::NotMapped)
                    if self.is_demand_accessible(cursor & !(PAGE_SIZE - 1), write)
                        || (write && self.is_stack_growable(cursor)) =>
                {
                    let next = (cursor / PAGE_SIZE + 1) * PAGE_SIZE;
                    cursor = next.min(end);
                    continue;
                }
                Err(e) => return Err(e),
            };
            if !mapping.permissions.user {
                return Err(UserError::NotUser);
            }
            if mapping.permissions.device {
                return Err(UserError::DeviceMapping);
            }
            if write {
                if !mapping.permissions.write && !self.is_cow_writable(cursor & !(PAGE_SIZE - 1)) {
                    return Err(UserError::NotWritable);
                }
            } else if !mapping.permissions.read {
                return Err(UserError::NotReadable);
            }
            // Advance to the next mapping boundary strictly above the cursor.
            let next = (cursor / mapping.size + 1) * mapping.size;
            cursor = next.min(end);
        }
        Ok(())
    }

    /// Copy `destination.len()` bytes out of the user space.
    ///
    /// Uses a single page-table translation for single-page transfers; multi-page
    /// transfers validate the whole range first and then copy page by page.
    pub fn copy_from_user(&self, address: usize, destination: &mut [u8]) -> Result<(), UserError> {
        let len = destination.len();
        validate_user_range(address, len)?;
        if len == 0 {
            return Ok(());
        }
        // Single-page fast path: check direct-mapped software micro-TLB first.
        let offset = address & (PAGE_SIZE - 1);
        if offset + len <= PAGE_SIZE {
            let page_va = address & !(PAGE_SIZE - 1);
            if let Some(pa_word) = self.lookup_tlb_cache(page_va) {
                let phys = PhysAddr((pa_word & !(PAGE_SIZE - 1)) + offset);
                // SAFETY: cached entry was validated as a single-page user-readable
                // RAM mapping and invalidated on any PTE removal or downgrade.
                unsafe {
                    phys::copy_from_identity(self.store.ram, phys, destination);
                }
                return Ok(());
            }
            let mapping = match self.translate_user(address) {
                Ok(m) => m,
                Err(UserError::NotMapped) if self.is_demand_accessible(page_va, false) => {
                    destination.fill(0);
                    return Ok(());
                }
                Err(e) => return Err(e),
            };
            if !mapping.permissions.user {
                return Err(UserError::NotUser);
            }
            if mapping.permissions.device {
                return Err(UserError::DeviceMapping);
            }
            if !mapping.permissions.read {
                return Err(UserError::NotReadable);
            }
            if !self.has_shared_file_pages {
                self.insert_tlb_cache(
                    page_va,
                    (mapping.physical.0 & !(PAGE_SIZE - 1))
                        | usize::from(mapping.permissions.write),
                );
            }
            // SAFETY: validated user-readable RAM inside one page.
            unsafe {
                phys::copy_from_identity(self.store.ram, mapping.physical, destination);
            }
            return Ok(());
        }
        // Two-page boundary-straddling fast path (e.g. 1000-byte buffers in a
        // 32 KiB ring): check adjacent direct-mapped micro-TLB slots before
        // walking page tables.
        if len <= PAGE_SIZE {
            let page0 = address & !(PAGE_SIZE - 1);
            let page1 = page0 + PAGE_SIZE;
            if let (Some(w0), Some(w1)) =
                (self.lookup_tlb_cache(page0), self.lookup_tlb_cache(page1))
            {
                let first = PAGE_SIZE - offset;
                let pa0 = PhysAddr((w0 & !(PAGE_SIZE - 1)) + offset);
                let pa1 = PhysAddr(w1 & !(PAGE_SIZE - 1));
                // SAFETY: both cached pages were validated as user-readable RAM.
                unsafe {
                    phys::copy_from_identity(self.store.ram, pa0, &mut destination[..first]);
                    phys::copy_from_identity(self.store.ram, pa1, &mut destination[first..]);
                }
                return Ok(());
            }
        }
        // Fast single-walk L0 path when all pages are already mapped and readable.
        // Falls back to `check_readable` + slow loop on demand-zero or permission errors.
        {
            const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
            let mut copied = 0usize;
            let mut l0_base = usize::MAX;
            let mut l0_table = PhysAddr(0);
            let mut fast_ok = true;
            while copied < len {
                let cursor = address + copied;
                let base = cursor & L0_MASK;
                let slot = (cursor >> 12) & 511;
                if base != l0_base {
                    match self.tables.find_l0_table(&self.store, VirtAddr(cursor)) {
                        Ok((table, _)) => {
                            l0_base = base;
                            l0_table = table;
                        }
                        Err(_) => {
                            fast_ok = false;
                            break;
                        }
                    }
                }
                let Ok((page_pa, perms)) =
                    self.tables.translate_l0_slot(&self.store, l0_table, slot)
                else {
                    fast_ok = false;
                    break;
                };
                if !perms.user || perms.device || !perms.read {
                    fast_ok = false;
                    break;
                }
                let off = cursor & (PAGE_SIZE - 1);
                let chunk = (PAGE_SIZE - off).min(len - copied);
                if !self.has_shared_file_pages && len <= 4 * PAGE_SIZE {
                    self.insert_tlb_cache(
                        cursor & !(PAGE_SIZE - 1),
                        (page_pa.0 & !(PAGE_SIZE - 1)) | usize::from(perms.write),
                    );
                }
                // SAFETY: validated user-readable RAM inside one 4 KiB page.
                unsafe {
                    phys::copy_from_identity(
                        self.store.ram,
                        PhysAddr(page_pa.0 + off),
                        &mut destination[copied..copied + chunk],
                    );
                }
                copied += chunk;
            }
            if fast_ok {
                return Ok(());
            }
        }
        // Fast path for multi-page reads from a single untouched demand-zero
        // `AnonVma` (e.g. `lmbench bw_pipe` 64 KiB anonymous buffer): avoids
        // double page-table walks and uses `fast_zero_bytes` directly.
        let range_start = address & !(PAGE_SIZE - 1);
        let range_end = page_ceil(address + len);
        if let Some(vma) = self.anon_vmas.find(range_start) {
            if vma.permissions.read
                && vma.end >= range_end
                && self.pages.range_free(range_start, range_end)
            {
                // SAFETY: `destination` is exclusively borrowed and valid for `len` bytes.
                unsafe { phys::fast_zero_bytes(destination.as_mut_ptr(), len) };
                return Ok(());
            }
        }
        self.check_readable(address, len)?;
        let mut copied = 0usize;
        while copied < len {
            let cursor = address + copied;
            let mapping = match self.translate_user(cursor) {
                Ok(m) => m,
                Err(UserError::NotMapped)
                    if self.is_demand_accessible(cursor & !(PAGE_SIZE - 1), false) =>
                {
                    let available = PAGE_SIZE - cursor % PAGE_SIZE;
                    let chunk = available.min(len - copied);
                    destination[copied..copied + chunk].fill(0);
                    copied += chunk;
                    continue;
                }
                Err(e) => return Err(e),
            };
            let available = mapping.size - cursor % mapping.size;
            let chunk = available.min(len - copied);
            // SAFETY: the mapping was validated as user readable RAM owned by
            // this space, the marker vouches for the identity mapping, and the
            // chunk stays inside that mapping.
            unsafe {
                phys::copy_from_identity(
                    self.store.ram,
                    mapping.physical,
                    &mut destination[copied..copied + chunk],
                )
            };
            copied += chunk;
        }
        Ok(())
    }

    /// Copy `source` into the user space, breaking COW pages on demand.
    pub fn copy_to_user(&mut self, address: usize, source: &[u8]) -> Result<(), UserError> {
        let len = source.len();
        validate_user_range(address, len)?;
        if len == 0 {
            return Ok(());
        }
        // Single-page fast path: check direct-mapped software micro-TLB first.
        let offset = address & (PAGE_SIZE - 1);
        if offset + len <= PAGE_SIZE {
            let page_va = address & !(PAGE_SIZE - 1);
            if let Some(pa_word) = self.lookup_tlb_cache(page_va) {
                if pa_word & 1 != 0 {
                    let phys = PhysAddr((pa_word & !(PAGE_SIZE - 1)) + offset);
                    // SAFETY: cached entry was validated as a single-page writable
                    // non-COW RAM mapping and invalidated on any mutation.
                    unsafe {
                        phys::copy_to_identity(self.store.ram, phys, source);
                    }
                    return Ok(());
                }
            }
            let mut mapping = match self.translate_user(address) {
                Ok(m) => m,
                Err(UserError::NotMapped)
                    if matches!(
                        self.resolve_demand_fault(address, false, true, false),
                        Ok(true)
                    ) =>
                {
                    self.translate_user(address)?
                }
                Err(UserError::NotMapped) if self.is_stack_growable(address) => {
                    self.grow_stack_page(address)?;
                    self.tlb_dirty = true;
                    self.translate_user(address)?
                }
                Err(e) => return Err(e),
            };
            if !mapping.permissions.user {
                return Err(UserError::NotUser);
            }
            if mapping.permissions.device {
                return Err(UserError::DeviceMapping);
            }
            if !mapping.permissions.write {
                if !self.resolve_cow_fault(address)? {
                    return Err(UserError::NotWritable);
                }
                mapping = self.translate_user(address)?;
            }
            if !self.has_shared_file_pages {
                self.insert_tlb_cache(page_va, (mapping.physical.0 & !(PAGE_SIZE - 1)) | 1);
            }
            // SAFETY: validated user-writable non-COW RAM inside one page.
            unsafe {
                phys::copy_to_identity(self.store.ram, mapping.physical, source);
            }
            return Ok(());
        }
        // Two-page boundary-straddling fast path via adjacent direct-mapped TLB slots.
        if len <= PAGE_SIZE {
            let page0 = address & !(PAGE_SIZE - 1);
            let page1 = page0 + PAGE_SIZE;
            if let (Some(w0), Some(w1)) =
                (self.lookup_tlb_cache(page0), self.lookup_tlb_cache(page1))
            {
                if (w0 & w1 & 1) != 0 {
                    let first = PAGE_SIZE - offset;
                    let pa0 = PhysAddr((w0 & !(PAGE_SIZE - 1)) + offset);
                    let pa1 = PhysAddr(w1 & !(PAGE_SIZE - 1));
                    // SAFETY: both cached pages were validated as writable non-COW RAM.
                    unsafe {
                        phys::copy_to_identity(self.store.ram, pa0, &source[..first]);
                        phys::copy_to_identity(self.store.ram, pa1, &source[first..]);
                    }
                    return Ok(());
                }
            }
        }
        // Fast single-walk L0 path for mapped writable transfers up to 128 KiB (33 pages):
        // validates all pages into a stack cache before writing any byte so user memory
        // is never partially modified if a later page is unmapped or COW.
        {
            const MAX_FAST_PAGES: usize = 33;
            const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
            let first_page = address & !(PAGE_SIZE - 1);
            let last_page = (address + len - 1) & !(PAGE_SIZE - 1);
            let page_count = ((last_page - first_page) >> 12) + 1;
            if page_count <= MAX_FAST_PAGES {
                let mut pas = [PhysAddr(0); MAX_FAST_PAGES];
                let mut l0_base = usize::MAX;
                let mut l0_table = PhysAddr(0);
                let mut fast_ok = true;
                for (i, slot_pa) in pas.iter_mut().take(page_count).enumerate() {
                    let va = first_page + (i << 12);
                    let base = va & L0_MASK;
                    let slot = (va >> 12) & 511;
                    if base != l0_base {
                        match self.tables.find_l0_table(&self.store, VirtAddr(va)) {
                            Ok((table, _)) => {
                                l0_base = base;
                                l0_table = table;
                            }
                            Err(_) => {
                                fast_ok = false;
                                break;
                            }
                        }
                    }
                    let Ok((page_pa, perms)) =
                        self.tables.translate_l0_slot(&self.store, l0_table, slot)
                    else {
                        fast_ok = false;
                        break;
                    };
                    if !perms.user || perms.device || !perms.write {
                        fast_ok = false;
                        break;
                    }
                    *slot_pa = page_pa;
                }
                if fast_ok {
                    let mut copied = 0usize;
                    let mut idx = 0usize;
                    while copied < len {
                        let off = (address + copied) & (PAGE_SIZE - 1);
                        let chunk = (PAGE_SIZE - off).min(len - copied);
                        if !self.has_shared_file_pages && len <= 4 * PAGE_SIZE {
                            self.insert_tlb_cache(
                                (address + copied) & !(PAGE_SIZE - 1),
                                (pas[idx].0 & !(PAGE_SIZE - 1)) | 1,
                            );
                        }
                        // SAFETY: every page in `pas[..page_count]` was validated as
                        // user-writable non-COW RAM inside this address space.
                        unsafe {
                            phys::copy_to_identity(
                                self.store.ram,
                                PhysAddr(pas[idx].0 + off),
                                &source[copied..copied + chunk],
                            );
                        }
                        copied += chunk;
                        idx += 1;
                    }
                    return Ok(());
                }
            }
        }
        self.check_writable(address, len)?;
        let mut copied = 0usize;
        while copied < len {
            let cursor = address + copied;
            let mut mapping = match self.translate_user(cursor) {
                Ok(m) => m,
                Err(UserError::NotMapped)
                    if matches!(
                        self.resolve_demand_fault(cursor, false, true, false),
                        Ok(true)
                    ) =>
                {
                    self.translate_user(cursor)?
                }
                Err(UserError::NotMapped) if self.is_stack_growable(cursor) => {
                    self.grow_stack_page(cursor)?;
                    self.tlb_dirty = true;
                    self.translate_user(cursor)?
                }
                Err(e) => return Err(e),
            };
            if !mapping.permissions.write {
                if !self.resolve_cow_fault(cursor)? {
                    return Err(UserError::NotWritable);
                }
                mapping = self.translate_user(cursor)?;
            }
            let available = mapping.size - cursor % mapping.size;
            let chunk = available.min(len - copied);
            // SAFETY: the mapping was validated as user writable RAM owned by
            // this space, the marker vouches for the identity mapping, and the
            // chunk stays inside that mapping.
            unsafe {
                phys::copy_to_identity(
                    self.store.ram,
                    mapping.physical,
                    &source[copied..copied + chunk],
                )
            };
            copied += chunk;
        }
        Ok(())
    }

    /// Atomically copy two contiguous slices (`first` followed by `second`)
    /// into `[address, address + first.len() + second.len())` in a single L0
    /// page-table walk when mapped writable (up to 128 KiB / 33 pages), avoiding
    /// a redundant `check_writable` full-range walk on ring-buffer wrap-around.
    pub fn copy_to_user_pair(
        &mut self,
        address: usize,
        first: &[u8],
        second: &[u8],
    ) -> Result<(), UserError> {
        let n1 = first.len();
        let n2 = second.len();
        if n2 == 0 {
            return self.copy_to_user(address, first);
        }
        if n1 == 0 {
            return self.copy_to_user(address, second);
        }
        let total = n1.checked_add(n2).ok_or(UserError::OutOfRange)?;
        validate_user_range(address, total)?;
        const MAX_FAST_PAGES: usize = 33;
        const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
        let first_page = address & !(PAGE_SIZE - 1);
        let last_page = (address + total - 1) & !(PAGE_SIZE - 1);
        let page_count = ((last_page - first_page) >> 12) + 1;
        if page_count <= MAX_FAST_PAGES {
            let mut pas = [PhysAddr(0); MAX_FAST_PAGES];
            let mut l0_base = usize::MAX;
            let mut l0_table = PhysAddr(0);
            let mut fast_ok = true;
            for (i, slot_pa) in pas.iter_mut().take(page_count).enumerate() {
                let va = first_page + (i << 12);
                let base = va & L0_MASK;
                let slot = (va >> 12) & 511;
                if base != l0_base {
                    match self.tables.find_l0_table(&self.store, VirtAddr(va)) {
                        Ok((table, _)) => {
                            l0_base = base;
                            l0_table = table;
                        }
                        Err(_) => {
                            fast_ok = false;
                            break;
                        }
                    }
                }
                let Ok((page_pa, perms)) =
                    self.tables.translate_l0_slot(&self.store, l0_table, slot)
                else {
                    fast_ok = false;
                    break;
                };
                if !perms.user || perms.device || !perms.write {
                    fast_ok = false;
                    break;
                }
                *slot_pa = page_pa;
            }
            if fast_ok {
                let mut copied = 0usize;
                let mut idx = 0usize;
                while copied < total {
                    let off = (address + copied) & (PAGE_SIZE - 1);
                    let page_rem = (PAGE_SIZE - off).min(total - copied);
                    let dst_base = pas[idx].0 + off;
                    if copied < n1 {
                        let from_first = page_rem.min(n1 - copied);
                        // SAFETY: every page in `pas[..page_count]` was validated as
                        // user-writable non-COW RAM inside this address space.
                        unsafe {
                            phys::copy_to_identity(
                                self.store.ram,
                                PhysAddr(dst_base),
                                &first[copied..copied + from_first],
                            );
                        }
                        if from_first < page_rem {
                            let from_second = page_rem - from_first;
                            // SAFETY: same validated page, disjoint tail sub-slice.
                            unsafe {
                                phys::copy_to_identity(
                                    self.store.ram,
                                    PhysAddr(dst_base + from_first),
                                    &second[..from_second],
                                );
                            }
                        }
                    } else {
                        let s_off = copied - n1;
                        // SAFETY: same validated page in `pas[..page_count]`.
                        unsafe {
                            phys::copy_to_identity(
                                self.store.ram,
                                PhysAddr(dst_base),
                                &second[s_off..s_off + page_rem],
                            );
                        }
                    }
                    copied += page_rem;
                    idx += 1;
                }
                return Ok(());
            }
        }
        self.check_writable(address, total)?;
        self.copy_to_user(address, first)?;
        self.copy_to_user(address + n1, second)
    }

    /// Current monotonic software-TLB invalidation tag for this address space.
    /// Incremented whenever any PTE is removed, downgraded, or remapped.
    #[inline(always)]
    pub fn tlb_tag(&self) -> u64 {
        self.tlb_tag.get()
    }

    /// True if this address space has ever mapped `MAP_SHARED | MAP_ANONYMOUS`
    /// or SysV shared memory pages.
    #[inline(always)]
    pub fn has_shared_anon_pages(&self) -> bool {
        self.has_shared_anon_pages
    }

    /// Walk every 4 KiB page covering `[page_lo, end)` and record its physical
    /// page base in `out_pas` ONLY if every single page is resident, user-
    /// readable, non-executable, non-device, and **strictly read-only** (`W=0`)
    /// in hardware page tables. Never faults or modifies page tables.
    pub fn resolve_ro_page_pas(
        &self,
        page_lo: usize,
        end: usize,
        out_pas: &mut [usize],
    ) -> Option<usize> {
        if page_lo >= end || (page_lo & (PAGE_SIZE - 1)) != 0 {
            return None;
        }
        let win_end = user_window_end(page_lo)?;
        if end > win_end {
            return None;
        }
        let page_count = (end - page_lo).div_ceil(PAGE_SIZE);
        if page_count == 0 || page_count > out_pas.len() {
            return None;
        }
        const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
        let mut l0_base = usize::MAX;
        let mut l0_ptr: *const u64 = core::ptr::null();
        for (i, dst_pa) in out_pas.iter_mut().take(page_count).enumerate() {
            let va = page_lo + i * PAGE_SIZE;
            let base = va & L0_MASK;
            let slot = (va >> 12) & 511;
            if base != l0_base {
                let (table, _) = self.tables.find_l0_table(&self.store, VirtAddr(va)).ok()?;
                self.store.verify_owned_table(table).ok()?;
                l0_base = base;
                // SAFETY: `verify_owned_table(table)` succeeded on this sole-hart space.
                l0_ptr = unsafe { self.store.table_ptr_const_verified(table) };
            }
            // SAFETY: `l0_ptr` points to a verified 512-entry owned L0 page table and `slot < 512`.
            let entry = unsafe { l0_ptr.add(slot).read() };
            let (page_pa, perms) = self.tables.decode_l0_leaf(entry)?;
            if !perms.user || perms.device || perms.execute || !perms.read || perms.write {
                return None;
            }
            *dst_pa = page_pa.0 & !(PAGE_SIZE - 1);
        }
        Some(page_count)
    }

    /// Hardware-write-protect (`W=0`) every writable `UserFrame::Private` page
    /// in the page-aligned span `[page_lo, page_hi)` while preserving logical
    /// `page.permissions.write = true` so the very first user or kernel store
    /// traps into [`Self::resolve_cow_fault`], invalidates any snapshot cache
    /// entries, and restores `W=1`.
    ///
    /// Fails closed (mutating zero PTEs and returning `None`) if the space has
    /// shared anonymous memory, uses shadow tables, or any page in range is not
    /// a resident non-shared `Private`/`Cow`/`RoVma` readable data page.
    pub fn write_protect_private_range(&mut self, page_lo: usize, page_hi: usize) -> Option<u64> {
        if page_lo >= page_hi
            || (page_lo & (PAGE_SIZE - 1)) != 0
            || (page_hi & (PAGE_SIZE - 1)) != 0
            || (page_hi - page_lo) > crate::loop_offload::MAX_OFFLOAD_BYTES + PAGE_SIZE
            || self.has_shared_anon_pages
            || self.use_shadow_tables()
        {
            return None;
        }
        let win_end = user_window_end(page_lo)?;
        if page_hi > win_end {
            return None;
        }
        if self.has_shared_file_pages {
            if let Some(sv) = self.shared_vmas_ref() {
                if !sv.range_free(page_lo, page_hi) {
                    return None;
                }
            }
        }
        const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
        // Pass 1: validate every page in `[page_lo, page_hi)` before mutating any PTE.
        let mut l0_base = usize::MAX;
        let mut l0_table = PhysAddr(0);
        let mut any_writable = false;
        let mut va = page_lo;
        while va < page_hi {
            let base = va & L0_MASK;
            let slot = (va >> 12) & 511;
            if base != l0_base {
                let (table, _) = self.tables.find_l0_table(&self.store, VirtAddr(va)).ok()?;
                self.store.verify_owned_table(table).ok()?;
                l0_base = base;
                l0_table = table;
            }
            let (_pa, perms) = self
                .tables
                .translate_l0_slot(&self.store, l0_table, slot)
                .ok()?;
            if !perms.user || perms.device || perms.execute || !perms.read {
                return None;
            }
            if let Some(p) = self.owned_page(va) {
                if !p.mapped || !p.visible() {
                    return None;
                }
                match p.frame {
                    UserFrame::Private(_) => {
                        if perms.write {
                            if !p.permissions.write {
                                return None;
                            }
                            any_writable = true;
                        }
                    }
                    UserFrame::Cow(_) => {
                        if perms.write {
                            return None;
                        }
                    }
                    _ => return None,
                }
            } else if perms.write || self.ro_vmas_ref().is_none_or(|rv| rv.find(va).is_none()) {
                return None;
            }
            va += PAGE_SIZE;
        }
        if !any_writable {
            return Some(self.tlb_tag());
        }
        // Pass 2: clear hardware `W` bit on writable `Private` pages via tight L0 writes.
        let mut changed_lo = usize::MAX;
        let mut changed_hi = 0usize;
        l0_base = usize::MAX;
        l0_table = PhysAddr(0);
        va = page_lo;
        while va < page_hi {
            let base = va & L0_MASK;
            let slot = (va >> 12) & 511;
            if base != l0_base {
                let (table, _) = self.tables.find_l0_table(&self.store, VirtAddr(va)).ok()?;
                l0_base = base;
                l0_table = table;
            }
            if let Ok((pa, perms)) = self.tables.translate_l0_slot(&self.store, l0_table, slot) {
                if perms.write {
                    let ro_perms = Permissions {
                        write: false,
                        ..perms
                    };
                    if self
                        .tables
                        .remap_l0_slot(&mut self.store, l0_table, slot, pa, ro_perms)
                        .is_ok()
                    {
                        if va < changed_lo {
                            changed_lo = va;
                        }
                        changed_hi = va;
                    }
                }
            }
            va += PAGE_SIZE;
        }
        if changed_lo <= changed_hi {
            core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
            #[cfg(any(target_arch = "loongarch64", target_arch = "riscv64"))]
            self.record_va_flush(changed_lo, changed_hi);
            #[cfg(not(any(target_arch = "loongarch64", target_arch = "riscv64")))]
            {
                self.tlb_dirty = true;
            }
            self.clear_tlb_cache();
        }
        Some(self.tlb_tag())
    }

    /// Restore hardware `W=1` on every logically writable mapped
    /// `UserFrame::Private` page in `[page_lo, page_hi)` after a write fault
    /// invalidates an overlapping snapshot cache entry.
    fn restore_watched_private_range(&mut self, page_lo: usize, page_hi: usize) {
        if page_lo >= page_hi
            || (page_lo & (PAGE_SIZE - 1)) != 0
            || (page_hi & (PAGE_SIZE - 1)) != 0
        {
            return;
        }
        const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
        let mut l0_base = usize::MAX;
        let mut l0_table = PhysAddr(0);
        let mut changed_lo = usize::MAX;
        let mut changed_hi = 0usize;
        let mut va = page_lo;
        while va < page_hi {
            let restore_info = self.owned_page(va).and_then(|p| {
                if p.mapped
                    && p.visible()
                    && p.permissions.write
                    && matches!(p.frame, UserFrame::Private(_))
                {
                    p.frame.address().map(|pa| (pa, p.permissions))
                } else {
                    None
                }
            });
            if let Some((phys, perms)) = restore_info {
                let base = va & L0_MASK;
                let slot = (va >> 12) & 511;
                if base != l0_base {
                    if let Ok((table, _)) = self.tables.find_l0_table(&self.store, VirtAddr(va)) {
                        l0_base = base;
                        l0_table = table;
                    } else {
                        va += PAGE_SIZE;
                        continue;
                    }
                }
                if let Ok((_, hw_perms)) =
                    self.tables.translate_l0_slot(&self.store, l0_table, slot)
                {
                    if !hw_perms.write
                        && self
                            .tables
                            .remap_l0_slot(&mut self.store, l0_table, slot, phys, perms)
                            .is_ok()
                    {
                        if va < changed_lo {
                            changed_lo = va;
                        }
                        changed_hi = va;
                    }
                }
            }
            va += PAGE_SIZE;
        }
        if changed_lo <= changed_hi {
            core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
            #[cfg(any(target_arch = "loongarch64", target_arch = "riscv64"))]
            self.record_va_flush(changed_lo, changed_hi);
            #[cfg(not(any(target_arch = "loongarch64", target_arch = "riscv64")))]
            {
                self.tlb_dirty = true;
            }
            self.clear_tlb_cache();
        }
    }

    /// Resolve a resident, strictly read-only executable user text page at `pc`
    /// to its 4 KiB-aligned physical address and kernel direct-map pointer
    /// without faulting or mutating page tables.
    pub fn resolve_ro_exec_page_with_pa(&self, pc: usize) -> Option<(PhysAddr, *const u8)> {
        user_window_end(pc)?;
        let page_va = pc & !(PAGE_SIZE - 1);
        let mapping = self.tables.translate(&self.store, VirtAddr(page_va)).ok()?;
        let perms = mapping.permissions;
        if !perms.user || perms.device || !perms.read || !perms.execute || perms.write {
            return None;
        }
        let pa = PhysAddr(mapping.physical.0 & !(PAGE_SIZE - 1));
        Some((pa, phys::phys_to_virt(pa) as *const u8))
    }

    /// Resolve a resident, strictly read-only executable user text page at `pc`
    /// to its 4 KiB-aligned kernel direct-map address without faulting or
    /// mutating page tables. Returns `None` for writable, unmapped, non-exec,
    /// or out-of-range addresses.
    pub fn resolve_ro_exec_page(&self, pc: usize) -> Option<*const u8> {
        self.resolve_ro_exec_page_with_pa(pc).map(|(_, ptr)| ptr)
    }

    /// Walk resident user pages covering `[address, address + max_bytes)` using
    /// single-walk verified L0 table pointers, coalescing physically contiguous
    /// pages into `(direct_map_ptr, byte_len)` entries inside `out`.
    ///
    /// Never faults, never allocates frames, never breaks COW, and stops at the
    /// first non-resident, device, or permission-mismatched page. Read-only
    /// walks (`write == false`) permit `R+X` pages (e.g. `.rodata` string
    /// literals inside a merged `PF_R | PF_X` static ELF segment), while
    /// writable walks (`write == true`) enforce `W^X` (`!execute`) and reject
    /// `MAP_SHARED` file pages.
    pub fn resolve_resident_runs(
        &self,
        address: usize,
        max_bytes: usize,
        write: bool,
        out: &mut [(usize, usize)],
    ) -> (usize, usize) {
        let Some(win_end) = user_window_end(address) else {
            return (0, 0);
        };
        let max_bytes = max_bytes.min(win_end - address);
        if max_bytes == 0 || out.is_empty() {
            return (0, 0);
        }
        const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
        let mut covered = 0usize;
        let mut run_count = 0usize;
        let mut l0_base = usize::MAX;
        let mut l0_ptr: *const u64 = core::ptr::null();

        while covered < max_bytes {
            let cursor = address + covered;
            let page_va = cursor & !(PAGE_SIZE - 1);
            let base = cursor & L0_MASK;
            let slot = (cursor >> 12) & 511;
            if base != l0_base {
                match self.tables.find_l0_table(&self.store, VirtAddr(cursor)) {
                    Ok((table, _)) => {
                        if self.store.verify_owned_table(table).is_err() {
                            break;
                        }
                        l0_base = base;
                        // SAFETY: `verify_owned_table(table)` succeeded on this sole-hart space.
                        l0_ptr = unsafe { self.store.table_ptr_const_verified(table) };
                    }
                    Err(_) => break,
                }
            }
            // SAFETY: `l0_ptr` points to a verified 512-entry owned L0 page table and `slot < 512`.
            let entry = unsafe { l0_ptr.add(slot).read() };
            let Some((page_pa, perms)) = self.tables.decode_l0_leaf(entry) else {
                break;
            };
            if !perms.user || perms.device || !perms.read || (write && perms.execute) {
                break;
            }
            if write
                && (!perms.write
                    || (self.has_shared_file_pages && self.is_shared_file_page(page_va)))
            {
                break;
            }
            let off = cursor & (PAGE_SIZE - 1);
            let chunk = (PAGE_SIZE - off).min(max_bytes - covered);
            let kvirt = phys::phys_to_virt(PhysAddr((page_pa.0 & !(PAGE_SIZE - 1)) + off));
            if run_count > 0 {
                let prev = &mut out[run_count - 1];
                if prev.0 + prev.1 == kvirt {
                    prev.1 += chunk;
                    covered += chunk;
                    continue;
                }
            }
            if run_count == out.len() {
                break;
            }
            out[run_count] = (kvirt, chunk);
            run_count += 1;
            covered += chunk;
        }
        (run_count, covered)
    }

    /// O(1) lookup in the bare-metal software micro-TLB for an already-validated
    /// exclusively writable non-shared user page containing `va` (zero page-table
    /// walk; returns `(va_page, direct_map_page_va | 1)`).
    #[inline(always)]
    pub fn lookup_cached_rw_page(&self, va: usize) -> Option<(usize, usize)> {
        if self.has_shared_file_pages {
            return None;
        }
        let page_va = va & !(PAGE_SIZE - 1);
        if page_va == 0 {
            return None;
        }
        let pa_word = self.lookup_tlb_cache(page_va)?;
        if (pa_word & 1) == 0 {
            return None;
        }
        let page_pa = PhysAddr(pa_word & !(PAGE_SIZE - 1));
        Some((page_va, phys::phys_to_virt(page_pa) | 1))
    }

    /// Resolve a single-page readable non-shared user buffer `[address, address + len)`
    /// to its kernel direct-map page virtual address (`| 1` when also exclusively
    /// writable). Returns `None` on page crossing, `MAP_SHARED` file pages,
    /// unmaterialized demand-zero pages, or fault/permission errors so callers
    /// fall back to the full slice path.
    #[inline(never)]
    pub fn resolve_private_read_page(&self, address: usize, len: usize) -> Option<usize> {
        if len == 0 || (address & (PAGE_SIZE - 1)) + len > PAGE_SIZE {
            return None;
        }
        validate_user_range(address, len).ok()?;
        let page_va = address & !(PAGE_SIZE - 1);
        if let Some(pa_word) = self.lookup_tlb_cache(page_va) {
            let page_pa = PhysAddr(pa_word & !(PAGE_SIZE - 1));
            return Some(phys::phys_to_virt(page_pa) | (pa_word & 1));
        }
        if self.is_shared_file_page(page_va) {
            return None;
        }
        let mapping = match self.translate_user(address) {
            Ok(m) => m,
            Err(UserError::NotMapped) if self.is_demand_accessible(page_va, false) => {
                // Unmaterialized demand-zero `AnonVma`/`Reserved` page: return
                // the 4 KiB-aligned kernel virtual address of `DEMAND_ZERO_PAGE`
                // with bit 0 clear (strictly read-only; never inserted into the
                // physical-address `tlb_cache`). Mark `has_cached_demand_zero`
                // so the next demand materialization invalidates caller caches.
                self.has_cached_demand_zero.set(true);
                return Some(core::ptr::addr_of!(DEMAND_ZERO_PAGE.0) as usize);
            }
            Err(_) => return None,
        };
        if !mapping.permissions.user || mapping.permissions.device || !mapping.permissions.read {
            return None;
        }
        let page_pa = PhysAddr(mapping.physical.0 & !(PAGE_SIZE - 1));
        let writable = usize::from(mapping.permissions.write);
        self.insert_tlb_cache(page_va, page_pa.0 | writable);
        Some(phys::phys_to_virt(page_pa) | writable)
    }

    /// Resolve a single-page exclusively writable non-shared user buffer
    /// `[address, address + len)` to its kernel direct-map page virtual address
    /// (`| 1`), breaking COW or demand-faulting only if needed. Returns `None`
    /// on page crossing, `MAP_SHARED` file pages, or errors.
    #[inline(never)]
    pub fn resolve_private_write_page(&mut self, address: usize, len: usize) -> Option<usize> {
        if len == 0 || (address & (PAGE_SIZE - 1)) + len > PAGE_SIZE {
            return None;
        }
        validate_user_range(address, len).ok()?;
        let page_va = address & !(PAGE_SIZE - 1);
        if let Some(pa_word) = self.lookup_tlb_cache(page_va) {
            if pa_word & 1 != 0 {
                let page_pa = PhysAddr(pa_word & !(PAGE_SIZE - 1));
                return Some(phys::phys_to_virt(page_pa) | 1);
            }
        }
        if self.is_shared_file_page(page_va) {
            return None;
        }
        let mut mapping = match self.translate_user(address) {
            Ok(m) => m,
            Err(UserError::NotMapped)
                if matches!(
                    self.resolve_demand_fault(address, false, true, false),
                    Ok(true)
                ) =>
            {
                self.translate_user(address).ok()?
            }
            Err(UserError::NotMapped) if self.is_stack_growable(address) => {
                self.grow_stack_page(address).ok()?;
                self.tlb_dirty = true;
                self.translate_user(address).ok()?
            }
            Err(_) => return None,
        };
        if !mapping.permissions.user || mapping.permissions.device {
            return None;
        }
        if !mapping.permissions.write {
            if !self.resolve_cow_fault(address).ok()? {
                return None;
            }
            mapping = self.translate_user(address).ok()?;
        }
        let page_pa = PhysAddr(mapping.physical.0 & !(PAGE_SIZE - 1));
        self.insert_tlb_cache(page_va, page_pa.0 | 1);
        Some(phys::phys_to_virt(page_pa) | 1)
    }

    /// Execute `f` with a direct read-only slice into a single non-file-shared
    /// user page, avoiding an intermediate kernel bounce buffer. Returns
    /// `Ok(None)` if the range spans multiple pages or targets a `MAP_SHARED`
    /// file page (caller should fall back to bounce-buffer copy).
    pub fn try_with_private_read_slice<R>(
        &self,
        address: usize,
        len: usize,
        f: impl FnOnce(&[u8]) -> R,
    ) -> Result<Option<R>, UserError> {
        validate_user_range(address, len)?;
        if len == 0 {
            return Ok(Some(f(&[])));
        }
        if (address & (PAGE_SIZE - 1)) + len > PAGE_SIZE {
            return Ok(None);
        }
        let page_va = address & !(PAGE_SIZE - 1);
        let offset = address & (PAGE_SIZE - 1);
        if let Some(pa_word) = self.lookup_tlb_cache(page_va) {
            let phys = PhysAddr((pa_word & !(PAGE_SIZE - 1)) + offset);
            // SAFETY: cached entry was validated as a single-page user-readable
            // non-shared RAM mapping and invalidated on any PTE removal/downgrade.
            return Ok(Some(unsafe {
                phys::with_identity_slice(self.store.ram, phys, len, f)
            }));
        }
        if self.is_shared_file_page(page_va) {
            return Ok(None);
        }
        let mapping = match self.translate_user(address) {
            Ok(m) => m,
            Err(UserError::NotMapped) if self.is_demand_accessible(page_va, false) => {
                // Unmaterialized demand-zero Reserved page: serve directly from
                // the shared static zero page without allocating a frame or
                // falling back out of the in-trap fast I/O path.
                static ZERO_PAGE: [u8; PAGE_SIZE] = [0u8; PAGE_SIZE];
                return Ok(Some(f(&ZERO_PAGE[..len])));
            }
            Err(e) => return Err(e),
        };
        if !mapping.permissions.user {
            return Err(UserError::NotUser);
        }
        if mapping.permissions.device {
            return Err(UserError::DeviceMapping);
        }
        if !mapping.permissions.read {
            return Err(UserError::NotReadable);
        }
        self.insert_tlb_cache(
            page_va,
            (mapping.physical.0 & !(PAGE_SIZE - 1)) | usize::from(mapping.permissions.write),
        );
        // SAFETY: validated single-page user-readable RAM, not a shared file
        // page, on the sole hart with user frozen and SIE=0.
        Ok(Some(unsafe {
            phys::with_identity_slice(self.store.ram, mapping.physical, len, f)
        }))
    }

    /// Execute `f` with a direct mutable slice into a single non-file-shared
    /// user page (breaking COW first if needed), avoiding an intermediate
    /// kernel bounce buffer. Returns `Ok(None)` if the range spans multiple
    /// pages or targets a `MAP_SHARED` file page.
    pub fn try_with_private_write_slice<R>(
        &mut self,
        address: usize,
        len: usize,
        f: impl FnOnce(&mut [u8]) -> R,
    ) -> Result<Option<R>, UserError> {
        validate_user_range(address, len)?;
        if len == 0 {
            return Ok(Some(f(&mut [])));
        }
        if (address & (PAGE_SIZE - 1)) + len > PAGE_SIZE {
            return Ok(None);
        }
        let page_va = address & !(PAGE_SIZE - 1);
        let offset = address & (PAGE_SIZE - 1);
        if let Some(pa_word) = self.lookup_tlb_cache(page_va) {
            if pa_word & 1 != 0 {
                let phys = PhysAddr((pa_word & !(PAGE_SIZE - 1)) + offset);
                // SAFETY: cached entry was validated as a single-page exclusively
                // writable non-shared RAM mapping and invalidated on any mutation.
                return Ok(Some(unsafe {
                    phys::with_identity_slice_mut(self.store.ram, phys, len, f)
                }));
            }
        }
        if self.is_shared_file_page(page_va) {
            return Ok(None);
        }
        let mut mapping = match self.translate_user(address) {
            Ok(m) => m,
            Err(UserError::NotMapped)
                if matches!(
                    self.resolve_demand_fault(address, false, true, false),
                    Ok(true)
                ) =>
            {
                self.translate_user(address)?
            }
            Err(UserError::NotMapped) if self.is_stack_growable(address) => {
                self.grow_stack_page(address)?;
                self.tlb_dirty = true;
                self.translate_user(address)?
            }
            Err(e) => return Err(e),
        };
        if !mapping.permissions.user {
            return Err(UserError::NotUser);
        }
        if mapping.permissions.device {
            return Err(UserError::DeviceMapping);
        }
        if !mapping.permissions.write {
            if !self.resolve_cow_fault(address)? {
                return Err(UserError::NotWritable);
            }
            mapping = self.translate_user(address)?;
        }
        self.insert_tlb_cache(page_va, (mapping.physical.0 & !(PAGE_SIZE - 1)) | 1);
        // SAFETY: validated single-page exclusively writable RAM (COW broken,
        // not a shared file page), on the sole hart with user frozen and SIE=0.
        Ok(Some(unsafe {
            phys::with_identity_slice_mut(self.store.ram, mapping.physical, len, f)
        }))
    }

    /// Roots of this address space, for programming `satp`.
    pub fn roots(&self) -> [PhysAddr; 2] {
        self.tables.roots()
    }

    /// Number of page-table pages owned by this space.
    pub fn table_pages(&self) -> usize {
        self.store.pages.len()
    }

    /// Number of user data pages owned by this space.
    pub fn user_pages(&self) -> usize {
        self.anon_vmas.total_pages() + self.pages.non_anon_pages() + self.aux_vmas_total_pages()
    }

    /// Free physical frames currently remaining in this space's backing pool.
    pub fn pool_free_frames(&self) -> usize {
        self.store.pool.free_frames()
    }
}

/// Stack-resident L0 page-table cursor for contiguous multi-page user I/O.
///
/// Caches the most recent 2 MiB L0 page-table physical address across pages
/// of one syscall so sequential 16 KiB–1 MiB reads/writes walk the upper
/// page-table levels once per 2 MiB instead of once per 4 KiB page.
pub struct UserL0Cursor {
    l0_base: usize,
    l0_table: PhysAddr,
}

impl Default for UserL0Cursor {
    fn default() -> Self {
        Self::new()
    }
}

impl UserL0Cursor {
    const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);

    pub const fn new() -> Self {
        Self {
            l0_base: usize::MAX,
            l0_table: PhysAddr(0),
        }
    }

    #[inline]
    pub fn with_private_read_slice<R>(
        &mut self,
        space: &UserAddressSpace<'_, '_>,
        address: usize,
        len: usize,
        f: impl FnOnce(&[u8]) -> R,
    ) -> Result<Option<R>, UserError> {
        if !space.has_shared_file_pages && len > 0 && (address & (PAGE_SIZE - 1)) + len <= PAGE_SIZE
        {
            validate_user_range(address, len)?;
            let base = address & Self::L0_MASK;
            let slot = (address >> 12) & 511;
            if base != self.l0_base {
                if let Ok((table, _)) = space.tables.find_l0_table(&space.store, VirtAddr(address))
                {
                    self.l0_base = base;
                    self.l0_table = table;
                }
            }
            if base == self.l0_base {
                if let Ok((page_pa, perms)) =
                    space
                        .tables
                        .translate_l0_slot(&space.store, self.l0_table, slot)
                {
                    if perms.user && !perms.device && perms.read {
                        let phys = PhysAddr(page_pa.0 + (address & (PAGE_SIZE - 1)));
                        // SAFETY: validated single-page user-readable non-shared RAM,
                        // sole hart with user frozen and SIE=0.
                        return Ok(Some(unsafe {
                            phys::with_identity_slice(space.store.ram, phys, len, f)
                        }));
                    }
                }
            }
        }
        self.l0_base = usize::MAX;
        space.try_with_private_read_slice(address, len, f)
    }

    #[inline]
    pub fn with_private_write_slice<R>(
        &mut self,
        space: &mut UserAddressSpace<'_, '_>,
        address: usize,
        len: usize,
        f: impl FnOnce(&mut [u8]) -> R,
    ) -> Result<Option<R>, UserError> {
        if !space.has_shared_file_pages && len > 0 && (address & (PAGE_SIZE - 1)) + len <= PAGE_SIZE
        {
            validate_user_range(address, len)?;
            let base = address & Self::L0_MASK;
            let slot = (address >> 12) & 511;
            if base != self.l0_base {
                if let Ok((table, _)) = space.tables.find_l0_table(&space.store, VirtAddr(address))
                {
                    self.l0_base = base;
                    self.l0_table = table;
                }
            }
            if base == self.l0_base {
                if let Ok((page_pa, perms)) =
                    space
                        .tables
                        .translate_l0_slot(&space.store, self.l0_table, slot)
                {
                    if perms.user && !perms.device && perms.write {
                        let phys = PhysAddr(page_pa.0 + (address & (PAGE_SIZE - 1)));
                        // SAFETY: validated single-page exclusively writable non-shared
                        // RAM (COW already broken since PTE is writable), sole hart with
                        // user frozen and SIE=0.
                        return Ok(Some(unsafe {
                            phys::with_identity_slice_mut(space.store.ram, phys, len, f)
                        }));
                    }
                }
            }
        }
        self.l0_base = usize::MAX;
        space.try_with_private_write_slice(address, len, f)
    }

    /// Resolve a single-page writable user address `[address, address + len)` to
    /// its direct-map kernel virtual page base (`phys_to_virt(page_pa)`) using
    /// the cached L0 page-table frame. Returns `None` on unmapped, COW, shared,
    /// or non-writable pages without mutating page tables.
    #[inline]
    pub fn resolve_private_write_page_base(
        &mut self,
        space: &mut UserAddressSpace<'_, '_>,
        address: usize,
        len: usize,
    ) -> Option<usize> {
        if !space.has_shared_file_pages && len > 0 && (address & (PAGE_SIZE - 1)) + len <= PAGE_SIZE
        {
            if validate_user_range(address, len).is_err() {
                return None;
            }
            let base = address & Self::L0_MASK;
            let slot = (address >> 12) & 511;
            if base != self.l0_base {
                if let Ok((table, _)) = space.tables.find_l0_table(&space.store, VirtAddr(address))
                {
                    self.l0_base = base;
                    self.l0_table = table;
                }
            }
            if base == self.l0_base {
                if let Ok((page_pa, perms)) =
                    space
                        .tables
                        .translate_l0_slot(&space.store, self.l0_table, slot)
                {
                    if perms.user && !perms.device && perms.write {
                        return Some(phys::phys_to_virt(page_pa));
                    }
                }
            }
        }
        self.l0_base = usize::MAX;
        space
            .resolve_private_write_page(address, len)
            .map(|pa_rw| pa_rw & !(PAGE_SIZE - 1))
    }
}
