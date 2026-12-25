//! Non-cloneable physical-frame ownership over a shared, single-threaded pool.
//! Handles carry a pool lifetime and recycle on Drop. Addresses are non-owning;
//! this module never dereferences RAM or creates a hardware mapping.

use super::{AllocError, FrameAllocator, FrameRange, PhysAddr, FRAME_SIZE};
use core::cell::RefCell;

/// Interior borrowing permits multiple live handles, not concurrent CPU access.
/// RefCell deliberately makes this pool !Sync. No pool borrow spans a callback.
pub struct FramePool<'storage> {
    allocator: RefCell<FrameAllocator<'storage>>,
}

pub struct OwnedFrames<'pool, 'storage> {
    pool: &'pool FramePool<'storage>,
    range: FrameRange,
}

impl<'storage> FramePool<'storage> {
    pub fn new(allocator: FrameAllocator<'storage>) -> Self {
        Self {
            allocator: RefCell::new(allocator),
        }
    }
    pub fn total_frames(&self) -> usize {
        self.allocator.borrow().total_frames()
    }
    pub fn free_frames(&self) -> usize {
        self.allocator.borrow().free_frames()
    }
    pub fn contains_frame(&self, address: PhysAddr) -> bool {
        address.0 % FRAME_SIZE == 0
            && self
                .allocator
                .borrow()
                .regions()
                .as_slice()
                .iter()
                .any(|r| r.contains(address.0))
    }
    pub fn allocate(&self) -> Option<OwnedFrames<'_, 'storage>> {
        let address = self.allocator.borrow_mut().allocate()?;
        Some(OwnedFrames {
            pool: self,
            range: FrameRange {
                start: address,
                count: 1,
            },
        })
    }

    /// Allocate up to `count` single frames under a single allocator borrow,
    /// handing each RAII [`OwnedFrames`] handle to `push` without intermediate
    /// `Option` array zeroing or per-slot drop loops on the normal path.
    pub fn allocate_batch<'pool, F>(&'pool self, count: usize, mut push: F) -> usize
    where
        F: FnMut(OwnedFrames<'pool, 'storage>),
    {
        struct UnpushedGuard<'p, 's> {
            pool: &'p FramePool<'s>,
            addrs: [PhysAddr; 32],
            next: usize,
            got: usize,
        }
        impl Drop for UnpushedGuard<'_, '_> {
            #[inline]
            fn drop(&mut self) {
                if self.next < self.got {
                    let mut allocator = self.pool.allocator.borrow_mut();
                    for &addr in &self.addrs[self.next..self.got] {
                        // SAFETY: every unpushed address in `addrs[next..got]` was
                        // freshly allocated from `self.pool` and never exposed.
                        let _ = unsafe { allocator.deallocate(addr) };
                    }
                }
            }
        }
        let mut total = 0usize;
        while total < count {
            let step = (count - total).min(32);
            let mut guard = UnpushedGuard {
                pool: self,
                addrs: [PhysAddr(0); 32],
                next: 0,
                got: 0,
            };
            guard.got = self
                .allocator
                .borrow_mut()
                .allocate_batch(&mut guard.addrs[..step]);
            let got = guard.got;
            while guard.next < got {
                let addr = guard.addrs[guard.next];
                guard.next += 1;
                push(OwnedFrames {
                    pool: self,
                    range: FrameRange {
                        start: addr,
                        count: 1,
                    },
                });
            }
            total += got;
            if got < step {
                break;
            }
        }
        total
    }
    pub fn allocate_contiguous(
        &self,
        count: usize,
        alignment: usize,
    ) -> Result<OwnedFrames<'_, 'storage>, AllocError> {
        let range = self
            .allocator
            .borrow_mut()
            .allocate_contiguous(count, alignment)?;
        Ok(OwnedFrames { pool: self, range })
    }

    /// Release a batch of exclusively-owned frame ranges extracted via
    /// [`OwnedFrames::into_raw_range`] under a single allocator borrow.
    ///
    /// # Safety
    /// Every range in `ranges` must have been allocated from `self`, extracted
    /// without double-dropping, and have no active mappings or DMA users.
    pub(crate) unsafe fn deallocate_ranges(&self, ranges: &[FrameRange]) {
        if ranges.is_empty() {
            return;
        }
        let mut allocator = self.allocator.borrow_mut();
        // SAFETY: forwarded from caller's exclusive-ownership contract.
        unsafe { allocator.deallocate_ranges(ranges) }
            .expect("owned frame batch allocation state corrupted");
    }
}

impl OwnedFrames<'_, '_> {
    pub fn range(&self) -> FrameRange {
        self.range
    }
    pub fn address(&self) -> PhysAddr {
        self.range.start
    }
    /// Extract the raw range for deferred batch deallocation via
    /// [`FramePool::deallocate_ranges`], suppressing individual `Drop`.
    #[inline]
    pub(crate) fn into_raw_range(self) -> FrameRange {
        let range = self.range;
        core::mem::forget(self);
        range
    }
    /// Permanently retain these allocations in the pool. This descriptor does
    /// not release them on Drop. Used for the current active tables/static heap;
    /// address spaces with finite lifetimes must instead retain owning handles.
    pub fn leak(self) -> FrameRange {
        let range = self.range;
        core::mem::forget(self);
        range
    }
}

impl Drop for OwnedFrames<'_, '_> {
    fn drop(&mut self) {
        let mut allocator = self.pool.allocator.borrow_mut();
        for offset in 0..self.range.count {
            // SAFETY: only this non-cloneable handle owns the allocation; the
            // pool exposes no raw free operation. Any external hardware mapping
            // or DMA must honor the handle lifetime before using its address.
            unsafe { allocator.deallocate(PhysAddr(self.range.start.0 + offset * FRAME_SIZE)) }
                .expect("owned frame allocation state corrupted");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::{Region, Regions};

    #[test]
    fn simultaneous_handles_drop_recycle_and_leak_is_explicit() {
        let mut regions = Regions::default();
        regions
            .push(Region {
                start: 0x1000,
                end: 0x11000,
            })
            .unwrap();
        let mut bitmap = [0; 1];
        let pool = FramePool::new(FrameAllocator::new(regions, &mut bitmap).unwrap());
        assert_eq!(pool.total_frames(), 16);
        let first = pool.allocate().unwrap();
        let range = pool.allocate_contiguous(4, 4).unwrap();
        assert_eq!(range.address().0 % (4 * FRAME_SIZE), 0);
        assert_eq!(pool.free_frames(), 11);
        let address = first.address();
        drop(first);
        assert_eq!(pool.allocate().unwrap().address(), address);
        drop(range);
        assert_eq!(pool.free_frames(), 16);
        pool.allocate().unwrap().leak();
        assert_eq!(pool.free_frames(), 15);
    }

    #[test]
    fn early_error_drops_partial_work_and_restores_the_pool() {
        let mut regions = Regions::default();
        regions
            .push(Region {
                start: 0x1000,
                end: 0x5000,
            })
            .unwrap();
        let mut bitmap = [0; 1];
        let pool = FramePool::new(FrameAllocator::new(regions, &mut bitmap).unwrap());
        let operation = || -> Result<(), AllocError> {
            let _first = pool.allocate_contiguous(2, 1)?;
            let _second = pool.allocate_contiguous(3, 1)?;
            Ok(())
        };
        assert_eq!(operation(), Err(AllocError::NoFrames));
        assert_eq!(pool.free_frames(), 4);
        let whole = pool.allocate_contiguous(4, 1).unwrap();
        assert_eq!(pool.free_frames(), 0);
        drop(whole);
        assert_eq!(pool.free_frames(), 4);
    }
}
