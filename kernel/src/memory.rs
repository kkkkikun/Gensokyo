//! Physical-address bootstrap glue. The allocator algorithm itself is in the lib.

use gensokyo::{
    boot::{align_up, BootError, BootInfo, Region},
    mm::{FrameAllocator, FreeError, PhysAddr, FRAME_SIZE},
};

/// Publish the sole boot allocator at a stable address for filesystem leases.
///
/// # Safety
/// Called once during single-hart bootstrap with interrupts masked. The
/// allocator cannot be moved or initialized again after publication. An
/// allocator borrow must never run concurrently with another hart or IRQ.
pub unsafe fn pin_pool(
    allocator: FrameAllocator<'static>,
) -> &'static gensokyo::mm::owned::FramePool<'static> {
    use core::mem::MaybeUninit;
    use gensokyo::mm::owned::FramePool;
    static mut POOL: MaybeUninit<FramePool<'static>> = MaybeUninit::uninit();
    let slot = (&raw mut POOL).cast::<FramePool<'static>>();
    // SAFETY: this is the only initialization. The slot is aligned, exclusive
    // until publication, and remains reserved with the kernel image forever.
    unsafe {
        slot.write(FramePool::new(allocator));
        &*slot
    }
}

#[inline(never)]
pub fn check_owned(pool: &gensokyo::mm::owned::FramePool<'_>) {
    let before = pool.free_frames();
    let first = pool.allocate().expect("owned test frame");
    let second = pool
        .allocate_contiguous(3, 4)
        .expect("owned contiguous test frames");
    assert_eq!(second.address().0 % (4 * FRAME_SIZE), 0);
    assert_eq!(pool.free_frames(), before - 4);
    assert!(
        first.address().0 < second.address().0
            || first.address().0 >= second.address().0 + 3 * FRAME_SIZE
    );
    drop((first, second));
    assert_eq!(pool.free_frames(), before);
    crate::println!(
        "Gensokyo: owned-frame checks passed (simultaneous handles, aligned run, Drop recycle)"
    );
}

/// Bootstrap bitmap storage from the physical map without an existing heap.
///
/// # Safety
/// All usable regions must be real, exclusively owned writable RAM, mapped by
/// their physical addresses. Every live kernel/firmware/stack/payload region must
/// already be reserved. No concurrent CPU, DMA or references may alias this RAM.
#[inline(never)]
pub unsafe fn initialize(info: &mut BootInfo) -> Result<FrameAllocator<'static>, BootError> {
    info.finish()?;
    let before = info.usable(FRAME_SIZE)?;
    let candidate_frames = before.total_bytes()? / FRAME_SIZE;
    let words = FrameAllocator::bitmap_words(candidate_frames)?;
    let metadata_bytes = align_up(words.checked_mul(8).ok_or(BootError::Overflow)?, FRAME_SIZE)?;
    let start = before
        .as_slice()
        .iter()
        .find(|r| {
            crate::arch::boot::METADATA_MIN_ADDR.is_none_or(|min| r.start >= min)
                && r.end - r.start >= metadata_bytes
        })
        .ok_or(BootError::NoMemory)?
        .start;
    let metadata = Region::from_size(start, metadata_bytes)?;
    if start == 0 {
        return Err(BootError::Unsupported("null metadata mapping"));
    }
    info.reserve(metadata)?;
    let usable = info.usable(FRAME_SIZE)?;
    let total = usable.total_bytes()? / FRAME_SIZE;
    let needed_words = FrameAllocator::bitmap_words(total)?;
    assert!(needed_words <= words && metadata_bytes > 0);

    // SAFETY: metadata is whole, writable RAM selected from the checked usable
    // ranges and then removed from them. Physical addressing is active on both
    // supported machines. Only this boot CPU holds the slice; `new` initializes
    // it before any read. Its mapping must be preserved when enabling the MMU.
    let storage = unsafe { core::slice::from_raw_parts_mut(start as *mut u64, needed_words) };
    let allocator = FrameAllocator::new(usable, storage)?;
    crate::println!(
        "Gensokyo: memory source={}",
        crate::arch::boot::MEMORY_SOURCE
    );
    crate::println!("  DTB {:#x}..{:#x}", info.dtb.start, info.dtb.end);
    if let Some(region) = info.initrd {
        crate::println!("  INITRD {:#x}..{:#x}", region.start, region.end);
    }
    for region in info.ram.as_slice() {
        crate::println!("  RAM {:#x}..{:#x}", region.start, region.end);
    }
    for region in info.reserved.as_slice() {
        crate::println!("  RESERVED {:#x}..{:#x}", region.start, region.end);
    }
    for region in allocator.regions().as_slice() {
        crate::println!("  USABLE {:#x}..{:#x}", region.start, region.end);
    }
    crate::println!("  METADATA {:#x}..{:#x}", metadata.start, metadata.end);
    crate::println!(
        "  managed-frames={} free-frames={}",
        total,
        allocator.free_frames()
    );
    Ok(allocator)
}

/// Check real frame reads/writes, isolation and release error behavior.
///
/// # Safety
/// The allocator must manage exclusively owned, identity-mapped physical RAM;
/// allocated frames must have no other memory users. A descriptive host-test
/// allocator with integer-only fake addresses must never be passed here.
#[inline(never)]
pub unsafe fn check_basic(allocator: &mut FrameAllocator<'_>, info: &BootInfo) {
    let before = allocator.free_frames();
    let first = allocator.allocate().expect("first physical frame");
    let second = allocator.allocate().expect("second physical frame");
    assert_ne!(first, second);
    for address in [first, second] {
        let page = Region::from_size(address.0, FRAME_SIZE).unwrap();
        assert!(info
            .ram
            .as_slice()
            .iter()
            .any(|r| r.start <= page.start && page.end <= r.end));
        assert!(!info.reserved.as_slice().iter().any(|r| r.overlaps(page)));
    }
    // SAFETY: frames are exclusively allocated, writable physical RAM, do not
    // overlap metadata/firmware/kernel, and have no other references or mappings.
    unsafe {
        (first.0 as *mut usize).write_volatile(0x1234);
        ((first.0 + FRAME_SIZE - size_of::<usize>()) as *mut usize).write_volatile(0x5678);
        (second.0 as *mut usize).write_volatile(0x9abc);
        assert_eq!((first.0 as *const usize).read_volatile(), 0x1234);
        assert_eq!(
            ((first.0 + FRAME_SIZE - size_of::<usize>()) as *const usize).read_volatile(),
            0x5678
        );
        assert_eq!((second.0 as *const usize).read_volatile(), 0x9abc);
        allocator.deallocate(first).unwrap();
        assert_eq!(allocator.deallocate(first), Err(FreeError::NotAllocated));
        assert_eq!(
            allocator.deallocate(PhysAddr(second.0 + 1)),
            Err(FreeError::Unaligned)
        );
        assert_eq!(allocator.deallocate(PhysAddr(0)), Err(FreeError::Unmanaged));
        allocator.deallocate(second).unwrap();
    }
    assert_eq!(allocator.free_frames(), before);
    crate::println!("Gensokyo: frame checks passed (isolation, recycle, invalid-free rejection)");
}

#[cfg(feature = "memory-stress")]
pub fn check_exhaustion(allocator: &mut FrameAllocator<'_>) {
    assert_eq!(allocator.free_frames(), allocator.total_frames());
    let regions = *allocator.regions();
    let mut allocated = 0;
    while let Some(address) = allocator.allocate() {
        assert!(regions.as_slice().iter().any(|r| r.contains(address.0)));
        allocated += 1;
    }
    assert_eq!(allocated, allocator.total_frames());
    assert_eq!(allocator.free_frames(), 0);
    assert!(allocator.allocate().is_none());
    // SAFETY: the stress check owns every managed frame and created no mappings
    // or references to their contents; reclaim once in reverse physical order.
    for region in regions.as_slice().iter().rev() {
        let mut address = region.end;
        while address > region.start {
            address -= FRAME_SIZE;
            unsafe { allocator.deallocate(PhysAddr(address)).unwrap() };
        }
    }
    assert_eq!(allocator.free_frames(), allocated);
    let probe = allocator.allocate().expect("allocation after full recycle");
    // SAFETY: the just-allocated frame has no memory users.
    unsafe { allocator.deallocate(probe).unwrap() };
    crate::println!(
        "Gensokyo: frame stress passed allocated={} recovered={}",
        allocated,
        allocator.free_frames()
    );
}
