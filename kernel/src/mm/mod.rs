//! Physical-frame bookkeeping over disjoint RAM ranges. No physical dereferences.

use crate::boot::{BootError, Regions, MAX_USABLE_REGIONS};

/// Allocation granule only; this does not fix a future architecture's MMU page size.
pub const FRAME_SIZE: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysAddr(pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreeError {
    Unaligned,
    Unmanaged,
    NotAllocated,
}

pub struct FrameAllocator<'a> {
    regions: Regions<MAX_USABLE_REGIONS>,
    bitmap: &'a mut [u64],
    total: usize,
    allocated: usize,
    cursor: usize,
}

impl<'a> FrameAllocator<'a> {
    /// Storage must be exclusive and must not itself be in the managed ranges.
    /// This constructor only manipulates that storage, not the described RAM.
    pub fn new(
        mut regions: Regions<MAX_USABLE_REGIONS>,
        bitmap: &'a mut [u64],
    ) -> Result<Self, BootError> {
        regions.normalize(false)?;
        if regions
            .as_slice()
            .iter()
            .any(|r| r.start % FRAME_SIZE != 0 || r.end % FRAME_SIZE != 0)
        {
            return Err(BootError::Malformed("unaligned frame region"));
        }
        let total = regions.total_bytes()? / FRAME_SIZE;
        if total == 0 {
            return Err(BootError::NoMemory);
        }
        if bitmap.len() < Self::bitmap_words(total)? {
            return Err(BootError::Capacity);
        }
        bitmap.fill(0);
        Ok(Self {
            regions,
            bitmap,
            total,
            allocated: 0,
            cursor: 0,
        })
    }

    pub fn bitmap_words(frames: usize) -> Result<usize, BootError> {
        frames
            .checked_add(63)
            .map(|n| n / 64)
            .ok_or(BootError::Overflow)
    }

    pub fn total_frames(&self) -> usize {
        self.total
    }
    pub fn free_frames(&self) -> usize {
        self.total - self.allocated
    }
    pub fn regions(&self) -> &Regions<MAX_USABLE_REGIONS> {
        &self.regions
    }

    pub fn allocate(&mut self) -> Option<PhysAddr> {
        if self.allocated == self.total {
            return None;
        }
        loop {
            let index = self.cursor;
            self.cursor = (index + 1) % self.total;
            let mask = 1u64 << (index % 64);
            if self.bitmap[index / 64] & mask == 0 {
                self.bitmap[index / 64] |= mask;
                self.allocated += 1;
                return Some(PhysAddr(self.address_at(index)));
            }
        }
    }

    /// Release a frame, rejecting unaligned, unmanaged or currently free addresses.
    ///
    /// # Safety
    /// On a successful release the caller must exclusively own the current
    /// allocation, with no live mappings/references/DMA users. The bitmap cannot
    /// detect a stale address after that frame has been reallocated. Invalid
    /// addresses rejected with Err do not alter allocation state.
    pub unsafe fn deallocate(&mut self, address: PhysAddr) -> Result<(), FreeError> {
        if address.0 % FRAME_SIZE != 0 {
            return Err(FreeError::Unaligned);
        }
        let index = self.index_of(address.0).ok_or(FreeError::Unmanaged)?;
        let mask = 1u64 << (index % 64);
        if self.bitmap[index / 64] & mask == 0 {
            return Err(FreeError::NotAllocated);
        }
        self.bitmap[index / 64] &= !mask;
        self.allocated -= 1;
        self.cursor = self.cursor.min(index);
        Ok(())
    }

    fn address_at(&self, mut index: usize) -> usize {
        for region in self.regions.as_slice() {
            let count = (region.end - region.start) / FRAME_SIZE;
            if index < count {
                return region.start + index * FRAME_SIZE;
            }
            index -= count;
        }
        unreachable!("bitmap index outside managed regions")
    }

    fn index_of(&self, address: usize) -> Option<usize> {
        let mut index = 0;
        for region in self.regions.as_slice() {
            if region.contains(address) {
                return Some(index + (address - region.start) / FRAME_SIZE);
            }
            index += (region.end - region.start) / FRAME_SIZE;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::Region;
    use std::collections::BTreeSet;

    fn regions() -> Regions<MAX_USABLE_REGIONS> {
        let mut regions = Regions::default();
        regions
            .push(Region {
                start: 0x1000,
                end: 0x6000,
            })
            .unwrap();
        regions
            .push(Region {
                start: 0x80000000,
                end: 0x80045000,
            })
            .unwrap();
        regions
    }

    #[test]
    fn exhausts_unique_frames_across_holes_and_partial_bitmap_word() {
        let mut storage = [u64::MAX; 2];
        let mut allocator = FrameAllocator::new(regions(), &mut storage).unwrap();
        let mut addresses = BTreeSet::new();
        while let Some(address) = allocator.allocate() {
            assert!(addresses.insert(address.0));
            assert!(address.0 < 0x6000 || address.0 >= 0x80000000);
        }
        assert_eq!(addresses.len(), 74);
        assert_eq!(allocator.free_frames(), 0);
        assert!(allocator.allocate().is_none());
        // SAFETY: these test allocations have no mappings or memory users.
        for address in addresses {
            unsafe { allocator.deallocate(PhysAddr(address)).unwrap() };
        }
        assert_eq!(allocator.free_frames(), 74);
    }

    #[test]
    fn errors_preserve_counts_and_freed_frame_can_be_reused() {
        let mut storage = [0; 2];
        let mut allocator = FrameAllocator::new(regions(), &mut storage).unwrap();
        let frame = allocator.allocate().unwrap();
        let count = allocator.free_frames();
        // SAFETY: rejected addresses do not release a live allocation; `frame`
        // is owned by this test and has no mapping or references.
        unsafe {
            assert_eq!(
                allocator.deallocate(PhysAddr(frame.0 + 1)),
                Err(FreeError::Unaligned)
            );
            assert_eq!(
                allocator.deallocate(PhysAddr(0x10000000)),
                Err(FreeError::Unmanaged)
            );
            assert_eq!(allocator.free_frames(), count);
            allocator.deallocate(frame).unwrap();
            assert_eq!(allocator.deallocate(frame), Err(FreeError::NotAllocated));
        }
        assert_eq!(allocator.free_frames(), count + 1);
        assert_eq!(allocator.allocate(), Some(frame));
    }

    #[test]
    fn rejects_insufficient_metadata_and_invalid_regions() {
        assert!(matches!(
            FrameAllocator::new(regions(), &mut [0; 1]),
            Err(BootError::Capacity)
        ));
        let mut bad = Regions::default();
        bad.push(Region {
            start: 1,
            end: FRAME_SIZE,
        })
        .unwrap();
        assert!(FrameAllocator::new(bad, &mut [0; 1]).is_err());
        assert!(FrameAllocator::new(Regions::default(), &mut [0; 1]).is_err());
    }
}
