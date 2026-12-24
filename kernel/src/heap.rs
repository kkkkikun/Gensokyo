//! Fixed kernel-lifetime heap backed by owned contiguous RAM after paging.
//! GlobalAlloc holds a short spinlock; no allocation/formatting under that lock.
//! Interrupts must stay disabled on callers until an IRQ-safe policy is added.

use alloc::{boxed::Box, vec::Vec};
use core::{
    alloc::{GlobalAlloc, Layout},
    cell::UnsafeCell,
    mem::MaybeUninit,
    ptr::null_mut,
    sync::atomic::{AtomicBool, Ordering},
};
use gensokyo::mm::{
    heap::{Heap, HeapStats},
    owned::FramePool,
    FRAME_SIZE,
};

// Contest/disk-suite builds boot with 1 GiB RAM and run 400-task `glibc`
// `hackbench` (`cyclictest` stress) with 200 socketpairs; 32 MiB leaves plenty
// of contiguous headroom above peak task/FD/socket metadata and fragmentation.
const HEAP_BYTES: usize = if cfg!(feature = "disk-suite") {
    32 * 1024 * 1024
} else {
    2 * 1024 * 1024
};

struct LockedHeap {
    locked: AtomicBool,
    arena: UnsafeCell<Option<Heap<'static>>>,
}
// SAFETY: acquire/release serializes every access to the Send heap. The current
// kernel disables interrupts; recursive allocation and IRQ entry are unsupported.
unsafe impl Sync for LockedHeap {}

struct Unlock<'a>(&'a AtomicBool);
impl Drop for Unlock<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
impl LockedHeap {
    fn with<R>(&self, f: impl FnOnce(&mut Option<Heap<'static>>) -> R) -> R {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        let _unlock = Unlock(&self.locked);
        // SAFETY: the lock uniquely guards this cell until _unlock is dropped.
        f(unsafe { &mut *self.arena.get() })
    }
    fn stats(&self) -> HeapStats {
        self.with(|heap| heap.as_ref().map(Heap::stats))
            .expect("heap not initialized")
    }
}

// SAFETY: Heap honors Layout, returns disjoint blocks/null, and only reuses dead
// storage on dealloc with the caller's original layout. Allocation hooks never
// allocate or format under the lock. All kernel profiles abort rather than unwind.
unsafe impl GlobalAlloc for LockedHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.with(|heap| {
            heap.as_mut()
                .map_or(null_mut(), |heap| heap.allocate(layout))
        })
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        let valid = self.with(|heap| {
            heap.as_mut().is_some_and(|heap| {
                // SAFETY: GlobalAlloc caller supplies the matching live allocation.
                unsafe { heap.deallocate(pointer, layout).is_ok() }
            })
        });
        if !valid {
            panic!("kernel heap deallocation invariant failed");
        }
    }
}

#[global_allocator]
static ALLOCATOR: LockedHeap = LockedHeap {
    locked: AtomicBool::new(false),
    arena: UnsafeCell::new(None),
};

/// # Safety
/// All pool allocations must describe exclusive real writable RAM, with valid
/// direct-map kernel mappings (`phys_to_virt`) lasting for the kernel lifetime.
/// Call once, interrupts off. The backing is explicitly pinned; it must never be
/// returned to the frame pool while global allocation remains possible. No alias
/// may access heap payload.
pub unsafe fn initialize(pool: &FramePool<'_>) {
    let before = pool.free_frames();
    let backing = pool
        .allocate_contiguous(HEAP_BYTES / FRAME_SIZE, 1)
        .expect("kernel heap backing frames");
    let range = backing.leak();
    // SAFETY: pinned exclusive contiguous mapped RAM; MaybeUninit permits old
    // contents. Its static lifetime is justified by never releasing these frames.
    let bytes = unsafe {
        core::slice::from_raw_parts_mut(
            gensokyo::mm::phys::phys_to_virt(range.start) as *mut MaybeUninit<u8>,
            HEAP_BYTES,
        )
    };
    let heap = Heap::new(bytes).expect("kernel heap arena");
    let initialized = ALLOCATOR.with(|slot| {
        if slot.is_some() {
            return false;
        }
        *slot = Some(heap);
        true
    });
    assert!(initialized, "heap initialized twice");
    assert_eq!(before - pool.free_frames(), range.count);
    crate::println!("Gensokyo: heap ready start={:#x} bytes={} frames={} free-before-heap={} free-after-heap={}",
        range.start.0, HEAP_BYTES, range.count, before, pool.free_frames());
}

/// The state of the heap of the kernel.
///
/// The function reads the bookkeeping of the heap and changes nothing. It
/// exists for the probes of the block device, which have to show that the
/// memory of a request is still held.
#[cfg(any(
    feature = "ramfs-probe",
    feature = "block-timeout",
    feature = "user-elf",
    feature = "disk-suite",
    feature = "disk-elf"
))]
pub fn stats() -> HeapStats {
    ALLOCATOR.stats()
}

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn peak_used() -> usize {
    ALLOCATOR.with(|heap| {
        heap.as_ref()
            .map(Heap::peak_used)
            .expect("heap not initialized")
    })
}

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn reset_peak() {
    ALLOCATOR.with(|heap| heap.as_mut().expect("heap not initialized").reset_peak());
}

#[inline(never)]
pub fn check() {
    let initial = ALLOCATOR.stats();
    assert_eq!(initial.free, HEAP_BYTES);
    assert_eq!(initial.allocations, 0);
    let mut values = Vec::new();
    for index in 0..8192u64 {
        values.push(index ^ 0xabcdef);
    }
    let boxed = Box::new([0x5au8; 3072]);
    #[repr(align(4096))]
    struct Aligned([u8; 4096]);
    let aligned = Box::new(Aligned([0x83; 4096]));
    core::hint::black_box((&values, &boxed, &aligned));
    assert_eq!(core::ptr::addr_of!(*aligned) as usize % 4096, 0);
    assert_eq!(aligned.0[4095], 0x83);
    assert!(boxed.iter().all(|&byte| byte == 0x5a));
    for (index, &value) in values.iter().enumerate() {
        assert_eq!(value, index as u64 ^ 0xabcdef);
    }
    let layout = Layout::from_size_align(33, 16384).unwrap();
    // SAFETY: a real allocator request; null checked before reading exactly 33
    // initialized bytes, then released once with the original layout.
    unsafe {
        let pointer = alloc::alloc::alloc_zeroed(layout);
        assert!(!pointer.is_null());
        assert_eq!(pointer as usize % layout.align(), 0);
        assert!(core::slice::from_raw_parts(pointer, 33)
            .iter()
            .all(|&byte| byte == 0));
        alloc::alloc::dealloc(pointer, layout);
    }
    assert!(ALLOCATOR.stats().allocations >= 3);
    let before_failure = ALLOCATOR.stats();
    let mut oversized: Vec<u8> = Vec::new();
    assert!(oversized.try_reserve_exact(HEAP_BYTES * 2).is_err());
    assert_eq!(ALLOCATOR.stats(), before_failure);
    drop((values, boxed, aligned, oversized));
    assert_eq!(ALLOCATOR.stats(), initial);
    crate::println!("Gensokyo: heap checks passed (Box, Vec, alignment, zeroing, OOM, coalescing) free={} live=0 largest={}", initial.free, initial.largest_free);
}

pub fn maybe_trigger_oom() {
    if cfg!(feature = "heap-oom") {
        crate::println!("Gensokyo: heap probe kind=oom");
        core::hint::black_box(Vec::<u8>::with_capacity(HEAP_BYTES * 2));
        panic!("heap OOM probe unexpectedly returned")
    }
}

#[alloc_error_handler]
fn allocation_failure(layout: Layout) -> ! {
    panic!(
        "kernel allocation failed: size={} align={}",
        layout.size(),
        layout.align()
    )
}
