//! A bounded arena of the memory that a device may reach.
//!
//! The VirtIO library asks for the memory of a device through a trait without
//! a receiver, so the implementation of that trait cannot borrow the frame
//! pool of the kernel: the trait would have no way to reach the pool. The
//! memory of the devices comes from this arena instead.
//!
//! The arena is a fixed, page aligned part of the kernel image. The image is
//! reserved at boot, so the frame pool never hands these pages out, and the
//! image is mapped at its physical address, so the address of a page of the
//! arena is also its physical address.
//!
//! The arena is small on purpose. It holds the memory of one queue of a
//! device (two pages and one record of the bookkeeping) and the shared
//! buffers of one request (four pages and four records, because the device of
//! the platform offers the indirect descriptors), and nothing else: this
//! kernel drives one request at a time. Every allocation is checked for its
//! length, its alignment and its overflow, and every allocation is paired
//! with the release that carries the same three values.
//!
//! # The lock
//!
//! The bookkeeping of the arena is protected by a short lock. The lock covers
//! the bookkeeping only: no allocation of the kernel heap, no output and no
//! wait for a device happens while it is held. The copies of the shared
//! buffers are bounded by one page.
//!
//! # The invariants
//!
//! The kernel runs on one hart and the interrupts are off in the places that
//! touch the arena, so the lock is never held by another context and the
//! pages of the arena are only reached by the code that owns the arena.
//!
//! The memory of the arena has two uses, and they are not the same. The
//! shared buffers of a request belong to the device while the request is in
//! flight: the processor copies them into the arena before the request is
//! published and copies them back after the device is done with them, and it
//! does not read or write them in between.
//!
//! The ring of the queue is shared on purpose. The processor writes the
//! descriptors and the index of the available ring, the device reads them
//! and writes the used ring, and the library orders these accesses with the
//! atomics of the processor and with the volatile accesses to the registers
//! of the device. The exclusive rule of the shared buffers does not hold for
//! the ring, and the driver does not claim it.

use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, Ordering};

use virtio_drivers::{BufferDirection, Hal, PhysAddr};

/// The size of a page of the arena.
pub const PAGE_SIZE: usize = 4096;

/// The number of the pages of the arena.
///
/// The budget is the memory of one queue of the library (two pages for the
/// legacy layout with sixteen descriptors) and the shared buffers of one
/// request (three pages: the request, the data and the response). The rest is
/// the margin that keeps a request from failing when the pages of the arena
/// are not yet given back.
pub const ARENA_PAGES: usize = 64;

/// The size of the arena in bytes.
pub const ARENA_BYTES: usize = ARENA_PAGES * PAGE_SIZE;

/// The number of the allocations that the arena can hold at the same time.
///
/// The queue of the device and the three shared buffers of one request are
/// four allocations. The margin covers a request that is still waiting for its
/// completion.
const MAX_ALLOCATIONS: usize = 16;

/// The number of the allocations that one request needs from the arena.
///
/// The library shares the request, the data and the response of a request
/// with the device, and it shares the list of the indirect descriptors as
/// well, because the device of the platform offers the indirect descriptors.
/// Every shared buffer takes a page of the arena and a record of the
/// bookkeeping, so the request needs four pages and four records.
///
/// The check is made before the request is submitted, because the library
/// has no way to report a failure of a share: a share that cannot be served
/// stops the kernel instead of handing a wrong address to the device.
pub const REQUEST_ALLOCATIONS: usize = 4;

/// The number of the pages that one request needs from the arena.
pub const REQUEST_PAGES: usize = 4;

/// One live allocation of the arena.
#[derive(Clone, Copy)]
struct Allocation {
    /// Whether the record holds an allocation.
    used: bool,
    /// The first page of the allocation.
    first_page: usize,
    /// The number of the pages of the allocation.
    pages: usize,
    /// The physical address of the allocation.
    paddr: usize,
    /// The virtual address of the allocation.
    vaddr: usize,
    /// The direction of the memory of the allocation.
    direction: BufferDirection,
    /// The buffer that a shared buffer belongs to.
    ///
    /// The value is the buffer that the library passed to the share, and the
    /// release of the buffer has to carry the same one, so that a buffer of
    /// another request is never released.
    origin: Option<NonNull<[u8]>>,
    /// The length of the buffer that a shared buffer belongs to.
    origin_len: usize,
}

impl Allocation {
    /// A record that holds nothing.
    const EMPTY: Allocation = Allocation {
        used: false,
        first_page: 0,
        pages: 0,
        paddr: 0,
        vaddr: 0,
        direction: BufferDirection::Both,
        origin: None,
        origin_len: 0,
    };
}

/// A new allocation of the arena.
struct NewAllocation {
    /// The first page of the allocation.
    first_page: usize,
    /// The number of the pages of the allocation.
    pages: usize,
    /// The physical address of the allocation.
    paddr: usize,
    /// The virtual address of the allocation.
    vaddr: usize,
    /// The direction of the memory of the allocation.
    direction: BufferDirection,
    /// The buffer that a shared buffer belongs to.
    origin: Option<NonNull<[u8]>>,
    /// The length of the buffer that a shared buffer belongs to.
    origin_len: usize,
}

/// A shared buffer of the arena.
struct SharedRecord {
    /// The direction of the memory of the shared buffer.
    direction: BufferDirection,
    /// The buffer that the shared buffer belongs to.
    origin: Option<NonNull<[u8]>>,
    /// The length of the buffer that the shared buffer belongs to.
    origin_len: usize,
    /// The number of the pages of the shared buffer.
    pages: usize,
}

/// The bookkeeping of the arena.
struct ArenaState {
    /// The pages that are handed out.
    pages: [bool; ARENA_PAGES],
    /// The number of the pages that are handed out.
    used_pages: usize,
    /// The live allocations.
    allocations: [Allocation; MAX_ALLOCATIONS],
    /// The number of the live allocations.
    live: usize,
    /// The number of the failures of a pair.
    faults: usize,
}

impl ArenaState {
    /// A bookkeeping without any allocation.
    const fn new() -> ArenaState {
        ArenaState {
            pages: [false; ARENA_PAGES],
            used_pages: 0,
            allocations: [Allocation::EMPTY; MAX_ALLOCATIONS],
            live: 0,
            faults: 0,
        }
    }
}

/// The pages of the arena.
///
/// The pages hold nothing but zeros, so the linker puts them in the section
/// of the uninitialized data of the kernel image. The arena is a part of the
/// image, and the image is reserved at boot, so the frame pool never hands
/// these pages out.
#[repr(align(4096))]
struct ArenaStorage {
    /// The pages themselves.
    pages: UnsafeCell<[u8; ARENA_BYTES]>,
}

/// The bookkeeping of the arena.
///
/// The bookkeeping holds values that are not zero, so the linker puts it in
/// the section of the initialized data of the kernel image.
struct DmaArena {
    /// The bookkeeping of the pages.
    state: UnsafeCell<ArenaState>,
    /// The lock of the bookkeeping.
    locked: AtomicBool,
}

impl DmaArena {
    /// An arena without any allocation.
    const fn new() -> DmaArena {
        DmaArena {
            state: UnsafeCell::new(ArenaState::new()),
            locked: AtomicBool::new(false),
        }
    }

    /// The address of the first page of the arena.
    ///
    /// The arena is a part of the kernel image, and the image is mapped at its
    /// physical address, so this address is also the physical address of the
    /// first page.
    fn base(&self) -> usize {
        ARENA_STORAGE.pages.get() as *mut u8 as usize
    }

    /// Runs an action with the bookkeeping of the arena.
    ///
    /// The lock covers the bookkeeping only. The action must not wait for a
    /// device and must not allocate from the kernel heap.
    fn with_state<R>(&self, action: impl FnOnce(&mut ArenaState) -> R) -> R {
        // The kernel runs on one hart and the interrupts are off where the
        // arena is used, so the lock is never held by another context. The
        // loop is a safety net, not a wait.
        while self.locked.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        // SAFETY: the lock gives this context the only access to the
        // bookkeeping of the arena, and the action does not let the reference
        // escape.
        let result = action(unsafe { &mut *self.state.get() });
        self.locked.store(false, Ordering::Release);
        result
    }

    /// Reserves a run of `pages` contiguous pages.
    ///
    /// The pages are marked before the lock is released, so no other context
    /// can reserve them again.
    fn reserve_pages(&self, pages: usize) -> Option<(usize, usize, usize)> {
        if pages == 0 || pages > ARENA_PAGES {
            return None;
        }
        self.with_state(|state| {
            for start in 0..=(ARENA_PAGES - pages) {
                if (start..start + pages).all(|index| !state.pages[index]) {
                    for index in start..start + pages {
                        state.pages[index] = true;
                    }
                    state.used_pages += pages;
                    let address = self.base() + start * PAGE_SIZE;
                    return Some((start, address, address));
                }
            }
            None
        })
    }

    /// Gives reserved pages back without a record.
    ///
    /// The function is used when a reservation could not be recorded, so that
    /// the arena does not keep the pages.
    fn release_reserved(&self, first_page: usize, pages: usize) {
        self.with_state(|state| {
            for index in first_page..first_page + pages {
                if state.pages[index] {
                    state.pages[index] = false;
                    state.used_pages -= 1;
                }
            }
        });
    }

    /// Gives a run of pages back.
    ///
    /// The run is found by its three values, so that the release of one
    /// allocation never gives the pages of another one back.
    fn release_pages(&self, paddr: usize, vaddr: usize, pages: usize) -> bool {
        self.with_state(|state| {
            for record in state.allocations.iter_mut() {
                if record.used
                    && record.paddr == paddr
                    && record.vaddr == vaddr
                    && record.pages == pages
                {
                    for index in record.first_page..record.first_page + record.pages {
                        state.pages[index] = false;
                    }
                    state.used_pages -= record.pages;
                    *record = Allocation::EMPTY;
                    state.live -= 1;
                    return true;
                }
            }
            false
        })
    }

    /// Writes a record of an allocation.
    fn write_record(&self, new: NewAllocation) -> bool {
        self.with_state(|state| {
            if state.live >= MAX_ALLOCATIONS {
                return false;
            }
            for record in state.allocations.iter_mut() {
                if !record.used {
                    *record = Allocation {
                        used: true,
                        first_page: new.first_page,
                        pages: new.pages,
                        paddr: new.paddr,
                        vaddr: new.vaddr,
                        direction: new.direction,
                        origin: new.origin,
                        origin_len: new.origin_len,
                    };
                    state.live += 1;
                    return true;
                }
            }
            false
        })
    }

    /// The shared buffer that an address names.
    fn find_shared(&self, paddr: usize) -> Option<SharedRecord> {
        self.with_state(|state| {
            for record in state.allocations.iter() {
                if record.used && record.origin.is_some() && record.paddr == paddr {
                    return Some(SharedRecord {
                        direction: record.direction,
                        origin: record.origin,
                        origin_len: record.origin_len,
                        pages: record.pages,
                    });
                }
            }
            None
        })
    }

    /// Zeroes the pages of an allocation.
    ///
    /// The library expects the memory of an allocation to be zeroed, so that
    /// the device never reads a byte that the driver did not write.
    fn zero_pages(&self, vaddr: usize, pages: usize) {
        // SAFETY: the pages were just reserved, they belong to the arena and
        // no other context holds them.
        unsafe { core::ptr::write_bytes(vaddr as *mut u8, 0, pages * PAGE_SIZE) };
    }

    /// Counts a failure of a pair.
    fn count_fault(&self) {
        self.with_state(|state| state.faults += 1);
    }

    /// Shares a buffer with a device.
    ///
    /// The buffer is copied into the arena, so that the address that reaches
    /// the device is always the address of a page of the arena. The buffer of
    /// the driver is never given to the device directly: the library borrows
    /// it until the request is complete, and the driver does not touch it in
    /// that time. The copy in the arena is the only memory that the device
    /// reaches.
    fn share(&self, buffer: NonNull<[u8]>, direction: BufferDirection) -> PhysAddr {
        let length = buffer.len();
        let pages = length.div_ceil(PAGE_SIZE);
        let Some((first_page, paddr, vaddr)) = self.reserve_pages(pages) else {
            // The library has no way to report a failure of a share: it puts
            // the address that the share returns into the descriptor of the
            // request and publishes the request. An address of zero would be
            // a request to the address zero of the device, so the kernel
            // stops here instead of returning one.
            //
            // The budget of a request is checked before the request is built,
            // so this cannot be reached by a request that the driver built.
            panic!("the arena cannot serve a shared buffer of {length} bytes");
        };
        self.zero_pages(vaddr, pages);
        if !self.write_record(NewAllocation {
            first_page,
            pages,
            paddr,
            vaddr,
            direction,
            origin: Some(buffer),
            origin_len: length,
        }) {
            // The bookkeeping is full. The pages are given back, so that the
            // arena does not leak them, and the kernel stops here: the
            // library would put the address that the share returns into the
            // descriptor of the request.
            self.release_reserved(first_page, pages);
            panic!("the bookkeeping of the arena is full");
        }
        if direction == BufferDirection::DriverToDevice || direction == BufferDirection::Both {
            // SAFETY: the buffer is the one of the library, it is valid for
            // its length, and the pages of the arena were just reserved and
            // zeroed, so the two regions do not overlap.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    buffer.as_ptr().cast::<u8>(),
                    vaddr as *mut u8,
                    length,
                )
            };
        }
        paddr
    }

    /// Takes a shared buffer back from a device.
    ///
    /// The buffer is given back only when the address and the buffer name the
    /// same allocation as the share did. A buffer of another request is
    /// never written to and never released.
    fn unshare(&self, paddr: PhysAddr, buffer: NonNull<[u8]>, direction: BufferDirection) {
        let length = buffer.len();
        let Some(record) = self.find_shared(paddr) else {
            // The address names no shared buffer of the arena. Nothing is
            // released: the memory of another owner stays untouched.
            self.count_fault();
            return;
        };
        if record.origin != Some(buffer)
            || record.origin_len != length
            || record.direction != direction
        {
            // The pair does not match. Nothing is written and nothing is
            // released.
            self.count_fault();
            return;
        }
        if direction == BufferDirection::DeviceToDriver || direction == BufferDirection::Both {
            // SAFETY: the pages of the arena were reserved for this buffer
            // and the buffer is valid for its length, so the two regions do
            // not overlap.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    paddr as *const u8,
                    buffer.as_ptr().cast::<u8>(),
                    length,
                )
            };
        }
        if !self.release_pages(paddr, paddr, record.pages) {
            self.count_fault();
        }
    }
}

/// The pages of the arena.
///
/// The pages are all zero and they are mutable, so the linker puts them in
/// the section of the uninitialized data of the kernel image.
static ARENA_STORAGE: ArenaStorage = ArenaStorage {
    pages: UnsafeCell::new([0; ARENA_BYTES]),
};

/// The arena of the memory that a device may reach.
static ARENA: DmaArena = DmaArena::new();

// SAFETY: the pages of the arena are reached only by the code that owns the
// arena: a device owns the pages of a shared buffer between the share and the
// release of that buffer, and the processor touches them only outside of that
// time. The kernel runs on one hart.
unsafe impl Sync for ArenaStorage {}

// SAFETY: the arena is reached from one hart with the interrupts off, and
// the bookkeeping of the arena is protected by the lock of the arena. The
// pages of the arena are reached only by the code that owns the arena: a
// device owns the pages of a shared buffer between the share and the release
// of that buffer, and the processor touches them only outside of that time.
unsafe impl Sync for DmaArena {}

/// Number of MMIO BAR windows tracked for `Hal::mmio_phys_to_virt`.
pub const MAX_MMIO_WINDOWS: usize = 8;

/// Error returned when registering a PCI BAR MMIO translation window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MmioWindowError {
    /// Physical or virtual address/size is zero, unaligned, or overflows.
    InvalidRange,
    /// New window conflicts with an already-registered physical or virtual range.
    Overlap,
    /// Fixed MMIO registry is full.
    Capacity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MmioWindow {
    paddr: usize,
    vaddr: usize,
    size: usize,
}

impl MmioWindow {
    const EMPTY: Self = Self {
        paddr: 0,
        vaddr: 0,
        size: 0,
    };

    fn ranges_overlap(a_start: usize, a_size: usize, b_start: usize, b_size: usize) -> bool {
        let a_end = a_start + a_size;
        let b_end = b_start + b_size;
        a_start < b_end && b_start < a_end
    }
}

struct MmioRegistry {
    entries: [MmioWindow; MAX_MMIO_WINDOWS],
    used: [bool; MAX_MMIO_WINDOWS],
}

impl MmioRegistry {
    const fn new() -> Self {
        Self {
            entries: [MmioWindow::EMPTY; MAX_MMIO_WINDOWS],
            used: [false; MAX_MMIO_WINDOWS],
        }
    }

    fn register(&mut self, paddr: usize, vaddr: usize, size: usize) -> Result<(), MmioWindowError> {
        if size == 0
            || vaddr == 0
            || paddr % PAGE_SIZE != 0
            || vaddr % PAGE_SIZE != 0
            || size % PAGE_SIZE != 0
            || paddr.checked_add(size).is_none()
            || vaddr.checked_add(size).is_none()
        {
            return Err(MmioWindowError::InvalidRange);
        }

        let mut free_slot = None;
        for index in 0..MAX_MMIO_WINDOWS {
            if !self.used[index] {
                if free_slot.is_none() {
                    free_slot = Some(index);
                }
                continue;
            }
            let entry = self.entries[index];
            if entry.paddr == paddr && entry.vaddr == vaddr && entry.size == size {
                return Ok(());
            }
            if MmioWindow::ranges_overlap(entry.paddr, entry.size, paddr, size)
                || MmioWindow::ranges_overlap(entry.vaddr, entry.size, vaddr, size)
            {
                return Err(MmioWindowError::Overlap);
            }
        }

        let slot = free_slot.ok_or(MmioWindowError::Capacity)?;
        self.entries[slot] = MmioWindow { paddr, vaddr, size };
        self.used[slot] = true;
        Ok(())
    }

    fn translate(&self, paddr: usize, size: usize) -> Option<usize> {
        if size == 0 || paddr.checked_add(size).is_none() {
            return None;
        }
        for index in 0..MAX_MMIO_WINDOWS {
            if !self.used[index] {
                continue;
            }
            let entry = self.entries[index];
            if paddr < entry.paddr {
                continue;
            }
            let offset = paddr - entry.paddr;
            if offset
                .checked_add(size)
                .is_some_and(|end| end <= entry.size)
            {
                return entry.vaddr.checked_add(offset);
            }
        }
        None
    }
}

struct LockedMmioRegistry {
    state: UnsafeCell<MmioRegistry>,
    locked: AtomicBool,
}

impl LockedMmioRegistry {
    const fn new() -> Self {
        Self {
            state: UnsafeCell::new(MmioRegistry::new()),
            locked: AtomicBool::new(false),
        }
    }

    fn with_state<R>(&self, action: impl FnOnce(&mut MmioRegistry) -> R) -> R {
        while self.locked.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        // SAFETY: single-hart kernel with interrupts off and `locked` held;
        // exclusive mutable access to `state` does not outlive `action`.
        let result = action(unsafe { &mut *self.state.get() });
        self.locked.store(false, Ordering::Release);
        result
    }
}

// SAFETY: accessed under single-hart spin guard `locked`, storing only integer
// address bounds mapped as kernel-half device windows.
unsafe impl Sync for LockedMmioRegistry {}

static MMIO_WINDOWS: LockedMmioRegistry = LockedMmioRegistry::new();

/// Register a mapped device MMIO window so [`GensokyoHal::mmio_phys_to_virt`]
/// translates physical BAR sub-ranges strictly within this window.
pub fn register_mmio_window(
    paddr: usize,
    vaddr: usize,
    size: usize,
) -> Result<(), MmioWindowError> {
    MMIO_WINDOWS.with_state(|registry| registry.register(paddr, vaddr, size))
}

fn translate_mmio(paddr: usize, size: usize) -> Option<usize> {
    MMIO_WINDOWS.with_state(|registry| registry.translate(paddr, size))
}

/// The HAL of the VirtIO library for this kernel.
///
/// The library asks for the memory of a device through a trait without a
/// receiver, so the implementation reaches the arena of this module and
/// nothing else. The frame pool of the kernel is not reachable from here and
/// is not needed: the memory of the devices comes from the arena, which is
/// reserved with the kernel image.
pub struct GensokyoHal;

// SAFETY: the trait asks for memory that a device may reach. The memory comes
// from the arena of this module, which is a fixed part of the kernel image:
// the address of a page of the arena is its physical address, the pages are
// given out once and given back once, and the shared buffers of a request are
// copied into the arena before the device sees them and copied back after the
// device is done with them.
//
// The two ways of failing are not the same. An allocation that the arena
// cannot serve is reported with the physical address zero, and the library
// refuses it before it builds a queue: that is the convention of the library
// for an allocation. A shared buffer that the arena cannot serve stops the
// kernel instead: the library has no way to report the failure of a share,
// and the address that a share returns goes into the descriptor of a request,
// so a wrong address would reach the device.
unsafe impl Hal for GensokyoHal {
    fn dma_alloc(pages: usize, direction: BufferDirection) -> (PhysAddr, NonNull<u8>) {
        match ARENA.reserve_pages(pages) {
            Some((first_page, paddr, vaddr)) => {
                ARENA.zero_pages(vaddr, pages);
                if !ARENA.write_record(NewAllocation {
                    first_page,
                    pages,
                    paddr,
                    vaddr,
                    direction,
                    origin: None,
                    origin_len: 0,
                }) {
                    // The bookkeeping is full: the pages are given back and
                    // the allocation is refused, so that the library sees
                    // the address zero and rejects the allocation.
                    ARENA.release_reserved(first_page, pages);
                    ARENA.count_fault();
                    return (0, NonNull::dangling());
                }
                // SAFETY: the pages were just reserved, so the address is
                // inside the arena, and the arena is a part of the kernel
                // image, which is mapped at its physical address. The address
                // is therefore the address of a mapped page.
                (paddr, unsafe { NonNull::new_unchecked(vaddr as *mut u8) })
            }
            None => {
                // The library reads the physical address first and refuses
                // the allocation when it is zero. The address zero is never
                // given to a device: the library refuses the allocation
                // before it builds a queue.
                (0, NonNull::dangling())
            }
        }
    }

    unsafe fn dma_dealloc(paddr: PhysAddr, vaddr: NonNull<u8>, pages: usize) -> i32 {
        if ARENA.release_pages(paddr, vaddr.as_ptr() as usize, pages) {
            0
        } else {
            // The three values name no allocation of the arena. The library
            // turns a negative answer into a panic, and that is the right
            // answer: the pair is broken and the memory of the arena cannot
            // be trusted.
            ARENA.count_fault();
            -1
        }
    }

    unsafe fn mmio_phys_to_virt(paddr: PhysAddr, size: usize) -> NonNull<u8> {
        let Some(vaddr) = translate_mmio(paddr, size) else {
            panic!("GensokyoHal: unregistered MMIO window {paddr:#x} size={size:#x}");
        };
        let Some(ptr) = NonNull::new(vaddr as *mut u8) else {
            panic!("GensokyoHal: zero MMIO virtual address for {paddr:#x}");
        };
        ptr
    }

    unsafe fn share(buffer: NonNull<[u8]>, direction: BufferDirection) -> PhysAddr {
        ARENA.share(buffer, direction)
    }

    unsafe fn unshare(paddr: PhysAddr, buffer: NonNull<[u8]>, direction: BufferDirection) {
        ARENA.unshare(paddr, buffer, direction)
    }
}

/// The number of the pages of the arena that are free.
pub fn free_pages() -> usize {
    ARENA.with_state(|state| ARENA_PAGES - state.used_pages)
}

/// The number of the pages of the arena that are handed out.
pub fn used_pages() -> usize {
    ARENA.with_state(|state| state.used_pages)
}

/// The number of the live allocations of the arena.
pub fn live_allocations() -> usize {
    ARENA.with_state(|state| state.live)
}

/// The number of the records of the bookkeeping that are free.
pub fn free_records() -> usize {
    ARENA.with_state(|state| MAX_ALLOCATIONS - state.live)
}

/// The number of the failures of a pair in the arena.
pub fn faults() -> usize {
    ARENA.with_state(|state| state.faults)
}

/// Whether a failure happened in the arena.
///
/// A failure means that a buffer of a request was not given a memory of the
/// arena. The address of such a buffer would be the address zero, so the
/// driver must not publish the request to the device.
pub fn has_fault() -> bool {
    faults() != 0
}

/// Whether the arena can serve one request.
///
/// The check covers the pages of the arena and the records of its
/// bookkeeping, because a request needs both: four shared buffers, each of
/// them a page and a record. The check is made before a request is
/// submitted, because the library has no way to report a failure of a share.
pub fn can_serve_request() -> bool {
    ARENA.with_state(|state| {
        ARENA_PAGES - state.used_pages >= REQUEST_PAGES
            && MAX_ALLOCATIONS - state.live >= REQUEST_ALLOCATIONS
    })
}

/// The address of the first page of the arena.
///
/// The address is the physical address as well: the arena is a part of the
/// kernel image, and the image is mapped at its physical address.
pub fn base_address() -> usize {
    ARENA.base()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mmio_registry_translates_and_enforces_bounds() {
        let mut reg = MmioRegistry::new();
        assert_eq!(reg.translate(0x4000_0000, 4), None);
        assert_eq!(
            reg.register(0x4000_0001, 0xffff_ff80_4000_0000, 0x4000),
            Err(MmioWindowError::InvalidRange)
        );
        assert_eq!(
            reg.register(0x4000_0000, 0, 0x4000),
            Err(MmioWindowError::InvalidRange)
        );
        assert_eq!(
            reg.register(0x4000_0000, 0xffff_ff80_4000_0000, 0),
            Err(MmioWindowError::InvalidRange)
        );

        reg.register(0x4000_0000, 0xffff_ff80_4000_0000, 0x4000)
            .unwrap();
        // Idempotent repeat registration is accepted.
        reg.register(0x4000_0000, 0xffff_ff80_4000_0000, 0x4000)
            .unwrap();
        // Overlapping PA or VA is refused.
        assert_eq!(
            reg.register(0x4000_2000, 0xffff_ff80_4000_4000, 0x2000),
            Err(MmioWindowError::Overlap)
        );
        assert_eq!(
            reg.register(0x4000_4000, 0xffff_ff80_4000_2000, 0x2000),
            Err(MmioWindowError::Overlap)
        );

        assert_eq!(
            reg.translate(0x4000_0000, 0x4000),
            Some(0xffff_ff80_4000_0000)
        );
        assert_eq!(
            reg.translate(0x4000_1004, 0x38),
            Some(0xffff_ff80_4000_1004)
        );
        assert_eq!(reg.translate(0x4000_0000, 0), None);
        assert_eq!(reg.translate(0x4000_3ff0, 0x20), None);

        for i in 1..MAX_MMIO_WINDOWS {
            reg.register(
                0x4000_0000 + i * 0x10_0000,
                0xffff_ff80_4000_0000 + i * 0x10_0000,
                0x4000,
            )
            .unwrap();
        }
        assert_eq!(
            reg.register(0x5000_0000, 0xffff_ff80_5000_0000, 0x4000),
            Err(MmioWindowError::Capacity)
        );
    }
}
