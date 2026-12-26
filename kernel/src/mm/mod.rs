//! Physical-frame bookkeeping over disjoint RAM ranges. No physical dereferences.

use crate::boot::{BootError, Regions, MAX_USABLE_REGIONS};

pub mod ext4_cache;
pub mod heap;
pub mod owned;
pub mod paging;
pub mod phys;
pub mod shared;
pub mod user;
// The bounded arena of the memory that a device may reach. The module exists
// only together with the guest driver library that asks for that memory.
#[cfg(feature = "virtio-blk")]
pub mod dma;

/// Allocation granule only; this does not fix a future architecture's MMU page size.
pub const FRAME_SIZE: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysAddr(pub usize);

/// A physical descriptor, not an owning handle. Use OwnedFrames for ownership.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRange {
    pub start: PhysAddr,
    pub count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocError {
    InvalidRequest,
    NoFrames,
}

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
        let words = self.total.div_ceil(64);
        let mut word_idx = self.cursor / 64;
        let mut start_bit = self.cursor % 64;
        loop {
            let valid_bits = (self.total - word_idx * 64).min(64);
            let valid_mask = if valid_bits == 64 {
                u64::MAX
            } else {
                (1u64 << valid_bits) - 1
            };
            let free = (!self.bitmap[word_idx]) & valid_mask & (!0u64 << start_bit);
            if free != 0 {
                let bit = free.trailing_zeros() as usize;
                let index = word_idx * 64 + bit;
                self.bitmap[word_idx] |= 1u64 << bit;
                self.allocated += 1;
                self.cursor = if index + 1 < self.total { index + 1 } else { 0 };
                return Some(PhysAddr(self.address_at(index)));
            }
            word_idx += 1;
            if word_idx == words {
                word_idx = 0;
            }
            start_bit = 0;
        }
    }

    /// Allocate up to `out.len()` single physical frames in one bitmap scan,
    /// amortizing borrow/cursor overhead and caching the active region across
    /// sequential RAM-file and demand-zero growth.
    pub fn allocate_batch(&mut self, out: &mut [PhysAddr]) -> usize {
        let want = out.len().min(self.total - self.allocated);
        if want == 0 {
            return 0;
        }
        let regions = self.regions.as_slice();
        let mut reg_base_idx = 0usize;
        let mut reg_end_idx = (regions[0].end - regions[0].start) >> 12;
        let mut reg_start = regions[0].start;
        let words = self.total.div_ceil(64);
        let mut word_idx = self.cursor / 64;
        let mut start_bit = self.cursor % 64;
        let mut got = 0usize;
        let mut last_index = self.cursor;
        while got < want {
            let valid_bits = (self.total - word_idx * 64).min(64);
            let valid_mask = if valid_bits == 64 {
                u64::MAX
            } else {
                (1u64 << valid_bits) - 1
            };
            let mut word = self.bitmap[word_idx];
            if word == 0 && start_bit == 0 && valid_bits == 64 {
                let idx_base = word_idx * 64;
                let take = (want - got).min(64);
                if idx_base < reg_base_idx || idx_base >= reg_end_idx {
                    let mut base = 0usize;
                    for r in regions {
                        let cnt = (r.end - r.start) >> 12;
                        if idx_base < base + cnt {
                            reg_base_idx = base;
                            reg_end_idx = base + cnt;
                            reg_start = r.start;
                            break;
                        }
                        base += cnt;
                    }
                }
                if idx_base + take <= reg_end_idx {
                    self.bitmap[word_idx] = if take == 64 {
                        u64::MAX
                    } else {
                        (1u64 << take) - 1
                    };
                    let mut addr = reg_start + ((idx_base - reg_base_idx) << 12);
                    for slot in &mut out[got..got + take] {
                        *slot = PhysAddr(addr);
                        addr += FRAME_SIZE;
                    }
                    got += take;
                    last_index = idx_base + take - 1;
                    if got < want {
                        word_idx += 1;
                        if word_idx == words {
                            word_idx = 0;
                        }
                    }
                    continue;
                }
            }
            let mut free = (!word) & valid_mask & (!0u64 << start_bit);
            if free != 0 {
                let idx_base = word_idx * 64;
                while free != 0 && got < want {
                    let bit = free.trailing_zeros() as usize;
                    free &= free - 1;
                    word |= 1u64 << bit;
                    let index = idx_base + bit;
                    let addr = if index >= reg_base_idx && index < reg_end_idx {
                        reg_start + ((index - reg_base_idx) << 12)
                    } else {
                        let mut base = 0usize;
                        let mut found = 0usize;
                        for r in regions {
                            let cnt = (r.end - r.start) >> 12;
                            if index < base + cnt {
                                reg_base_idx = base;
                                reg_end_idx = base + cnt;
                                reg_start = r.start;
                                found = r.start + ((index - base) << 12);
                                break;
                            }
                            base += cnt;
                        }
                        found
                    };
                    out[got] = PhysAddr(addr);
                    got += 1;
                    last_index = index;
                }
                self.bitmap[word_idx] = word;
            }
            if got < want {
                word_idx += 1;
                if word_idx == words {
                    word_idx = 0;
                }
                start_bit = 0;
            }
        }
        self.allocated += got;
        self.cursor = if last_index + 1 < self.total {
            last_index + 1
        } else {
            0
        };
        got
    }

    /// Allocate one physically contiguous run without crossing a RAM hole.
    /// Count is nonzero; alignment is a power-of-two number of frames.
    /// Failure leaves all allocation bits and counts unchanged.
    pub fn allocate_contiguous(
        &mut self,
        count: usize,
        alignment: usize,
    ) -> Result<FrameRange, AllocError> {
        if count == 0 || !alignment.is_power_of_two() {
            return Err(AllocError::InvalidRequest);
        }
        let bytes = count
            .checked_mul(FRAME_SIZE)
            .ok_or(AllocError::InvalidRequest)?;
        let align = alignment
            .checked_mul(FRAME_SIZE)
            .ok_or(AllocError::InvalidRequest)?;
        if count > self.free_frames() {
            return Err(AllocError::NoFrames);
        }
        let mut base = 0;
        for region in self.regions.as_slice() {
            let mut candidate = region
                .start
                .checked_add(align - 1)
                .map(|v| v & !(align - 1));
            while let Some(start) = candidate {
                if start.checked_add(bytes).is_none_or(|end| end > region.end) {
                    break;
                }
                let first = base + (start - region.start) / FRAME_SIZE;
                let occupied = (0..count).find(|&offset| {
                    let index = first + offset;
                    self.bitmap[index / 64] & (1 << (index % 64)) != 0
                });
                if let Some(offset) = occupied {
                    candidate = start
                        .checked_add((offset + 1) * FRAME_SIZE)
                        .and_then(|v| v.checked_add(align - 1))
                        .map(|v| v & !(align - 1));
                    continue;
                }
                for index in first..first + count {
                    self.bitmap[index / 64] |= 1 << (index % 64);
                }
                self.allocated += count;
                self.cursor = (first + count) % self.total;
                return Ok(FrameRange {
                    start: PhysAddr(start),
                    count,
                });
            }
            base += (region.end - region.start) / FRAME_SIZE;
        }
        Err(AllocError::NoFrames)
    }

    /// Release a frame, rejecting unaligned, unmanaged or currently free addresses.
    ///
    /// # Safety
    /// On a successful release the caller must exclusively own the current
    /// allocation, with no owning mappings/references/DMA users. A permanent
    /// kernel RAM identity/direct map is a non-owning view, not an allocation.
    /// The bitmap cannot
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
        crate::loop_offload::bump_frame_free_gen();
        Ok(())
    }

    /// Release a batch of physical frame ranges under one borrow, coalescing
    /// allocator cursor updates and region lookups on large `munmap` teardowns.
    ///
    /// # Safety
    /// Same exclusive-ownership and inactive-mapping contract as [`Self::deallocate`]
    /// for every frame in every range of `ranges`.
    pub unsafe fn deallocate_ranges(&mut self, ranges: &[FrameRange]) -> Result<(), FreeError> {
        let mut min_cursor = self.cursor;
        let mut freed = 0usize;
        let regions = self.regions.as_slice();
        if regions.is_empty() {
            return if ranges.iter().all(|r| r.count == 0) {
                Ok(())
            } else {
                Err(FreeError::Unmanaged)
            };
        }
        let mut cached_base = 0usize;
        let mut cur_start = regions[0].start;
        let mut cur_end = regions[0].end;
        let mut pending_word = usize::MAX;
        let mut pending_mask = 0u64;
        for range in ranges {
            let mut addr = range.start.0;
            for _ in 0..range.count {
                if (addr & (FRAME_SIZE - 1)) != 0 {
                    if pending_mask != 0 {
                        let w = &mut self.bitmap[pending_word];
                        if (*w & pending_mask) == pending_mask {
                            *w &= !pending_mask;
                            freed += pending_mask.count_ones() as usize;
                        }
                    }
                    self.allocated -= freed;
                    self.cursor = min_cursor;
                    return Err(FreeError::Unaligned);
                }
                let index = if addr >= cur_start && addr < cur_end {
                    cached_base + ((addr - cur_start) >> 12)
                } else if let Some((ri, base, idx)) = self.index_of_with_region(addr) {
                    cached_base = base;
                    cur_start = regions[ri].start;
                    cur_end = regions[ri].end;
                    idx
                } else {
                    if pending_mask != 0 {
                        let w = &mut self.bitmap[pending_word];
                        if (*w & pending_mask) == pending_mask {
                            *w &= !pending_mask;
                            freed += pending_mask.count_ones() as usize;
                        }
                    }
                    self.allocated -= freed;
                    self.cursor = min_cursor;
                    return Err(FreeError::Unmanaged);
                };
                let widx = index >> 6;
                let bit = 1u64 << (index & 63);
                if widx == pending_word {
                    if (pending_mask & bit) != 0 {
                        // Duplicate frame within the same batch: flush earlier
                        // valid bits in this word (if allocated) and report error.
                        let w = &mut self.bitmap[pending_word];
                        if (*w & pending_mask) == pending_mask {
                            *w &= !pending_mask;
                            freed += pending_mask.count_ones() as usize;
                        }
                        self.allocated -= freed;
                        self.cursor = min_cursor;
                        return Err(FreeError::NotAllocated);
                    }
                    pending_mask |= bit;
                } else {
                    if pending_mask != 0 {
                        let w = &mut self.bitmap[pending_word];
                        if (*w & pending_mask) != pending_mask {
                            self.allocated -= freed;
                            self.cursor = min_cursor;
                            return Err(FreeError::NotAllocated);
                        }
                        *w &= !pending_mask;
                        freed += pending_mask.count_ones() as usize;
                    }
                    pending_word = widx;
                    pending_mask = bit;
                }
                if index < min_cursor {
                    min_cursor = index;
                }
                addr += FRAME_SIZE;
            }
        }
        if pending_mask != 0 {
            let w = &mut self.bitmap[pending_word];
            if (*w & pending_mask) != pending_mask {
                self.allocated -= freed;
                self.cursor = min_cursor;
                return Err(FreeError::NotAllocated);
            }
            *w &= !pending_mask;
            freed += pending_mask.count_ones() as usize;
        }
        self.allocated -= freed;
        self.cursor = min_cursor;
        if freed > 0 {
            crate::loop_offload::bump_frame_free_gen();
        }
        Ok(())
    }

    fn index_of_with_region(&self, address: usize) -> Option<(usize, usize, usize)> {
        let mut base = 0;
        for (ri, region) in self.regions.as_slice().iter().enumerate() {
            if region.contains(address) {
                return Some((ri, base, base + (address - region.start) / FRAME_SIZE));
            }
            base += (region.end - region.start) / FRAME_SIZE;
        }
        None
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

    #[test]
    fn contiguous_allocations_respect_holes_alignment_and_fragmentation() {
        let mut ranges = Regions::default();
        ranges
            .push(Region {
                start: 0x1000,
                end: 0x5000,
            })
            .unwrap();
        ranges
            .push(Region {
                start: 0x8000,
                end: 0xc000,
            })
            .unwrap();
        let mut bitmap = [0; 1];
        let mut allocator = FrameAllocator::new(ranges, &mut bitmap).unwrap();
        assert_eq!(
            allocator.allocate_contiguous(5, 1),
            Err(AllocError::NoFrames)
        );
        assert_eq!(allocator.free_frames(), 8);
        let run = allocator.allocate_contiguous(3, 4).unwrap();
        assert_eq!(
            run,
            FrameRange {
                start: PhysAddr(0x8000),
                count: 3
            }
        );
        let mut remaining = BTreeSet::new();
        while let Some(address) = allocator.allocate() {
            remaining.insert(address.0);
        }
        assert_eq!(
            remaining,
            BTreeSet::from([0x1000, 0x2000, 0x3000, 0x4000, 0xb000])
        );
        // SAFETY: bookkeeping-only test, every released frame is owned here.
        unsafe {
            for address in [0x1000, 0x3000, 0xb000] {
                allocator.deallocate(PhysAddr(address)).unwrap();
            }
        }
        let before = allocator.free_frames();
        assert_eq!(
            allocator.allocate_contiguous(2, 1),
            Err(AllocError::NoFrames)
        );
        assert_eq!(allocator.free_frames(), before);
    }

    #[test]
    fn invalid_contiguous_requests_preserve_bitmap_and_cursor() {
        let mut storage = [0; 2];
        let mut allocator = FrameAllocator::new(regions(), &mut storage).unwrap();
        for (count, alignment) in [(0, 1), (1, 0), (1, 3), (usize::MAX, 1), (1, 1usize << 63)] {
            assert_eq!(
                allocator.allocate_contiguous(count, alignment),
                Err(AllocError::InvalidRequest)
            );
        }
        assert_eq!(allocator.free_frames(), 74);
        assert_eq!(allocator.allocate(), Some(PhysAddr(0x1000)));
    }

    #[test]
    fn batch_deallocate_ranges_handles_multi_region_and_errors() {
        let mut storage = [0; 2];
        let mut allocator = FrameAllocator::new(regions(), &mut storage).unwrap();
        let mut first_region = alloc::vec::Vec::new();
        for _ in 0..4 {
            first_region.push(allocator.allocate().unwrap());
        }
        let cross = allocator.allocate_contiguous(4, 1).unwrap();
        let second_region_base = PhysAddr(0x20_000);
        // Drain until we allocate frames in the second region (0x20_000..0x2a_000).
        let mut second_frames = alloc::vec::Vec::new();
        while let Some(addr) = allocator.allocate() {
            if addr.0 >= second_region_base.0 {
                second_frames.push(addr);
                if second_frames.len() == 3 {
                    break;
                }
            }
        }
        assert_eq!(second_frames.len(), 3);
        let free_before = allocator.free_frames();
        let batch = [
            FrameRange {
                start: second_frames[0],
                count: 3,
            },
            cross,
            FrameRange {
                start: first_region[1],
                count: 2,
            },
        ];
        // SAFETY: bookkeeping-only test, every released frame is exclusively owned here.
        unsafe {
            allocator.deallocate_ranges(&batch).unwrap();
        }
        assert_eq!(allocator.free_frames(), free_before + 9);
        // Cursor must roll back to the lowest freed frame (`first_region[1]`).
        assert_eq!(allocator.allocate(), Some(first_region[1]));
        // Error paths reject unaligned, unmanaged, and already-free frames.
        // SAFETY: invalid addresses are rejected before modifying bitmap state.
        unsafe {
            assert_eq!(
                allocator.deallocate_ranges(&[FrameRange {
                    start: PhysAddr(first_region[0].0 + 1),
                    count: 1,
                }]),
                Err(FreeError::Unaligned)
            );
            assert_eq!(
                allocator.deallocate_ranges(&[FrameRange {
                    start: PhysAddr(0x10_000),
                    count: 1,
                }]),
                Err(FreeError::Unmanaged)
            );
            assert_eq!(
                allocator.deallocate_ranges(&[FrameRange {
                    start: first_region[2],
                    count: 1,
                }]),
                Err(FreeError::NotAllocated)
            );
        }
    }

    #[test]
    fn allocate_batch_and_deallocate_ranges_word_fast_paths_preserve_exact_bitmap() {
        let mut usable = Regions::default();
        // Region 0: 70 frames (crosses a 64-frame word boundary); Region 1: 70 frames.
        usable
            .push(Region {
                start: 0x8020_0000,
                end: 0x8020_0000 + 70 * FRAME_SIZE,
            })
            .unwrap();
        usable
            .push(Region {
                start: 0x9000_0000,
                end: 0x9000_0000 + 70 * FRAME_SIZE,
            })
            .unwrap();
        let mut storage = [0u64; 4];
        let mut allocator = FrameAllocator::new(usable, &mut storage).unwrap();
        assert_eq!(allocator.total_frames(), 140);

        // Allocate 130 frames in one batch: word 0 takes the whole-word fast path,
        // word 1 crosses Region 0 -> Region 1 and falls back cleanly, word 2 is partial.
        let mut out = [PhysAddr(0); 130];
        assert_eq!(allocator.allocate_batch(&mut out), 130);
        assert_eq!(allocator.free_frames(), 10);
        for (i, &pa) in out.iter().enumerate() {
            let expected = if i < 70 {
                0x8020_0000 + i * FRAME_SIZE
            } else {
                0x9000_0000 + (i - 70) * FRAME_SIZE
            };
            assert_eq!(pa.0, expected, "mismatch at frame {i}");
        }

        // Duplicate entry inside the same word must be rejected without leaking count.
        let dup = [
            FrameRange {
                start: out[10],
                count: 1,
            },
            FrameRange {
                start: out[10],
                count: 1,
            },
        ];
        // SAFETY: test-owned frames.
        assert_eq!(
            unsafe { allocator.deallocate_ranges(&dup) },
            Err(FreeError::NotAllocated)
        );
        // out[10] was freed before the duplicate was rejected.
        assert_eq!(allocator.free_frames(), 11);
        assert_eq!(allocator.allocate(), Some(out[10]));
        assert_eq!(allocator.free_frames(), 10);

        // Release all 130 frames as single-frame ranges (same-word coalescing across words).
        let ranges: alloc::vec::Vec<FrameRange> = out
            .iter()
            .map(|&start| FrameRange { start, count: 1 })
            .collect();
        // SAFETY: all 130 frames are exclusively owned here.
        unsafe { allocator.deallocate_ranges(&ranges).unwrap() };
        assert_eq!(allocator.free_frames(), 140);
        assert_eq!(allocator.total_frames() - allocator.free_frames(), 0);
        // Re-allocating 64 frames must hit the fast path from index 0 again.
        let mut out64 = [PhysAddr(0); 64];
        assert_eq!(allocator.allocate_batch(&mut out64), 64);
        assert_eq!(out64[0], PhysAddr(0x8020_0000));
        assert_eq!(out64[63], PhysAddr(0x8020_0000 + 63 * FRAME_SIZE));
    }
}
