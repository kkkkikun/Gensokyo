//! First-fit arena with an address-ordered intrusive free list and coalescing.
//! Owns an exclusive borrowed byte arena; metadata lives only in free blocks.
//! No growth, external metadata allocation, locking or physical-address knowledge.

use core::{alloc::Layout, marker::PhantomData, mem::MaybeUninit, ptr::null_mut};

const GRANULE: usize = 16;
#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct FreeNode {
    size: usize,
    next: *mut FreeNode,
}
const _: () = assert!(size_of::<FreeNode>() == GRANULE);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeapError {
    InvalidArena,
    InvalidFree,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeapStats {
    pub capacity: usize,
    pub free: usize,
    pub allocations: usize,
    pub largest_free: usize,
}

pub struct Heap<'arena> {
    head: *mut FreeNode,
    /// Last inserted/coalesced free node in the address-ordered list (or null).
    /// Accelerates sequential/clustered frees (e.g. `lat_fs remove`) to O(1).
    dealloc_cursor: *mut FreeNode,
    /// Predecessor of the most recently split free block (null = `head`), valid
    /// only while `alloc_hint_valid` is true (cleared on any `deallocate`).
    alloc_hint_prev: *mut FreeNode,
    alloc_hint_valid: bool,
    start: usize,
    end: usize,
    free: usize,
    min_free: usize,
    allocations: usize,
    _arena: PhantomData<&'arena mut [MaybeUninit<u8>]>,
}

// SAFETY: all pointers stay within the exclusively borrowed arena. Moving the
// allocator transfers that ownership; access still requires &mut or an outer lock.
unsafe impl Send for Heap<'_> {}

fn align_up(value: usize, alignment: usize) -> Option<usize> {
    value
        .checked_add(alignment - 1)
        .map(|v| v & !(alignment - 1))
}

fn request(layout: Layout) -> Option<(usize, usize)> {
    Some((
        align_up(layout.size().max(GRANULE), GRANULE)?,
        layout.align().max(GRANULE),
    ))
}

impl<'arena> Heap<'arena> {
    /// The arena stays exclusively borrowed until this allocator is dropped.
    /// At most 15 bytes at either end are discarded for metadata alignment.
    pub fn new(arena: &'arena mut [MaybeUninit<u8>]) -> Result<Self, HeapError> {
        let address = arena.as_mut_ptr() as usize;
        let start = align_up(address, GRANULE).ok_or(HeapError::InvalidArena)?;
        let end = address
            .checked_add(arena.len())
            .ok_or(HeapError::InvalidArena)?
            & !(GRANULE - 1);
        if end.checked_sub(start).is_none_or(|size| size < GRANULE) {
            return Err(HeapError::InvalidArena);
        }
        let head = start as *mut FreeNode;
        // SAFETY: align/length checks establish one complete aligned metadata
        // slot within the exclusive byte arena. No initialized contents required.
        unsafe {
            head.write(FreeNode {
                size: end - start,
                next: null_mut(),
            })
        };
        Ok(Self {
            head,
            dealloc_cursor: null_mut(),
            alloc_hint_prev: null_mut(),
            alloc_hint_valid: false,
            start,
            end,
            free: end - start,
            min_free: end - start,
            allocations: 0,
            _arena: PhantomData,
        })
    }

    /// Returns null on exhaustion/overflow without altering existing allocations.
    /// Returned storage is uninitialized and valid until matching deallocation
    /// or the allocator/arena is destroyed; dereferencing it remains the caller's
    /// responsibility. No internal reference aliases an allocated block.
    pub fn allocate(&mut self, layout: Layout) -> *mut u8 {
        let Some((size, alignment)) = request(layout) else {
            return null_mut();
        };
        // SAFETY: list links reference only aligned, initialized free nodes in
        // this exclusive arena. Nodes are copied, not borrowed across mutation.
        // All splits use 16-byte units, so no unusable prefix/suffix is lost.
        unsafe {
            // O(1) burst bump path: when consecutive allocations occur with no
            // intervening frees, try the remaining suffix of the last split block
            // directly instead of rescanning small prefix holes.
            if self.alloc_hint_valid {
                let prev = self.alloc_hint_prev;
                let link = if prev.is_null() {
                    &mut self.head as *mut *mut FreeNode
                } else {
                    core::ptr::addr_of_mut!((*prev).next)
                };
                let node = *link;
                if !node.is_null() {
                    let hole = node.read();
                    let begin = node as usize;
                    let end = begin + hole.size;
                    if let Some(start) = align_up(begin, alignment) {
                        if let Some(stop) = start.checked_add(size) {
                            if stop <= end {
                                let mut next = hole.next;
                                if stop < end {
                                    let suffix = stop as *mut FreeNode;
                                    suffix.write(FreeNode {
                                        size: end - stop,
                                        next,
                                    });
                                    next = suffix;
                                }
                                if start > begin {
                                    node.write(FreeNode {
                                        size: start - begin,
                                        next,
                                    });
                                } else {
                                    *link = next;
                                }
                                if self.dealloc_cursor == node {
                                    self.dealloc_cursor = null_mut();
                                }
                                if stop < end {
                                    self.alloc_hint_prev = if start > begin { node } else { prev };
                                    self.alloc_hint_valid = true;
                                } else {
                                    self.alloc_hint_valid = false;
                                }
                                self.free -= size;
                                self.min_free = self.min_free.min(self.free);
                                self.allocations += 1;
                                return start as *mut u8;
                            }
                        }
                    }
                }
            }
            let mut prev_node: *mut FreeNode = null_mut();
            let mut link = &mut self.head as *mut *mut FreeNode;
            while !(*link).is_null() {
                let node = *link;
                let hole = node.read();
                let begin = node as usize;
                let end = begin + hole.size;
                let Some(start) = align_up(begin, alignment) else {
                    return null_mut();
                };
                let Some(stop) = start.checked_add(size) else {
                    return null_mut();
                };
                if stop > end {
                    prev_node = node;
                    link = core::ptr::addr_of_mut!((*node).next);
                    continue;
                }
                let mut next = hole.next;
                if stop < end {
                    let suffix = stop as *mut FreeNode;
                    suffix.write(FreeNode {
                        size: end - stop,
                        next,
                    });
                    next = suffix;
                }
                if start > begin {
                    node.write(FreeNode {
                        size: start - begin,
                        next,
                    });
                } else {
                    *link = next;
                }
                if self.dealloc_cursor == node {
                    self.dealloc_cursor = null_mut();
                }
                if stop < end {
                    self.alloc_hint_prev = if start > begin { node } else { prev_node };
                    self.alloc_hint_valid = true;
                } else {
                    self.alloc_hint_valid = false;
                }
                self.free -= size;
                self.min_free = self.min_free.min(self.free);
                self.allocations += 1;
                return start as *mut u8;
            }
        }
        null_mut()
    }

    /// Return a block and merge with either/both adjacent free blocks.
    /// Rejected basic bounds/overlap errors preserve the list and counters.
    ///
    /// # Safety
    /// Pointer/layout must match one current allocation from this heap, and all
    /// references/users must have ended. Bounds checks cannot prove its layout,
    /// ownership or freshness after reuse; they do not make arbitrary frees safe.
    pub unsafe fn deallocate(&mut self, pointer: *mut u8, layout: Layout) -> Result<(), HeapError> {
        let (size, alignment) = request(layout).ok_or(HeapError::InvalidFree)?;
        let start = pointer as usize;
        let end = start.checked_add(size).ok_or(HeapError::InvalidFree)?;
        if start < self.start || end > self.end || start % alignment != 0 || self.allocations == 0 {
            return Err(HeapError::InvalidFree);
        }
        // SAFETY: existing free nodes satisfy the arena/list invariant, and
        // `dealloc_cursor` is either null or a live `FreeNode` in the list. The
        // caller supplies a dead allocated block; overlap checks run before its
        // contents are reused for metadata. Adjacent nodes have no live clients.
        unsafe {
            let (mut previous, mut next) =
                if !self.dealloc_cursor.is_null() && (self.dealloc_cursor as usize) < start {
                    (self.dealloc_cursor, (*self.dealloc_cursor).next)
                } else {
                    (null_mut(), self.head)
                };
            while !next.is_null() && (next as usize) < start {
                previous = next;
                next = (*next).next;
            }
            if (!previous.is_null() && previous as usize + (*previous).size > start)
                || (!next.is_null() && end > next as usize)
            {
                return Err(HeapError::InvalidFree);
            }
            let node = pointer.cast::<FreeNode>();
            let mut released = FreeNode { size, next };
            if !next.is_null() && end == next as usize {
                released.size += (*next).size;
                released.next = (*next).next;
            }
            node.write(released);
            if previous.is_null() {
                self.head = node;
                self.dealloc_cursor = node;
            } else if previous as usize + (*previous).size == start {
                (*previous).size += released.size;
                (*previous).next = released.next;
                self.dealloc_cursor = previous;
            } else {
                (*previous).next = node;
                self.dealloc_cursor = node;
            }
        }
        self.alloc_hint_valid = false;
        self.free += size;
        self.allocations -= 1;
        Ok(())
    }

    pub fn stats(&self) -> HeapStats {
        let mut node = self.head;
        let mut largest_free = 0;
        // SAFETY: immutable traversal of initialized free nodes; &self prevents
        // concurrent list mutation unless the surrounding synchronization fails.
        unsafe {
            while !node.is_null() {
                largest_free = largest_free.max((*node).size);
                node = (*node).next;
            }
        }
        HeapStats {
            capacity: self.end - self.start,
            free: self.free,
            allocations: self.allocations,
            largest_free,
        }
    }

    pub fn peak_used(&self) -> usize {
        (self.end - self.start).saturating_sub(self.min_free)
    }

    pub fn reset_peak(&mut self) {
        self.min_free = self.free;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{vec, vec::Vec};

    #[test]
    fn alignment_exhaustion_and_two_sided_coalescing_preserve_live_bytes() {
        let mut arena = [MaybeUninit::uninit(); 65536];
        let mut heap = Heap::new(&mut arena).unwrap();
        let initial = heap.stats();
        let mut live = Vec::new();
        for (size, alignment) in [(1, 1), (31, 64), (512, 4096), (17, 16), (1000, 256)] {
            let layout = Layout::from_size_align(size, alignment).unwrap();
            let pointer = heap.allocate(layout);
            assert!(!pointer.is_null());
            assert_eq!(pointer as usize % alignment, 0);
            // SAFETY: owned allocated bytes, initialized before reading.
            unsafe { pointer.write_bytes(live.len() as u8 + 1, size) };
            live.push((pointer, layout));
        }
        let before = heap.stats();
        assert!(heap
            .allocate(Layout::from_size_align(65536, 1).unwrap())
            .is_null());
        assert_eq!(heap.stats(), before);
        // Free middle blocks before their neighbors, then check both-side merge.
        for index in [2, 0, 4, 1, 3] {
            let (pointer, layout) = live[index];
            // SAFETY: allocation is still live; read only initialized payload,
            // then return that exact block once, after all reads have ended.
            unsafe {
                for byte in 0..layout.size() {
                    assert_eq!(*pointer.add(byte), index as u8 + 1);
                }
                heap.deallocate(pointer, layout).unwrap();
            }
        }
        assert_eq!(heap.stats(), initial);
        let layout = Layout::from_size_align(initial.capacity, 16).unwrap();
        let pointer = heap.allocate(layout);
        assert!(!pointer.is_null());
        assert_eq!(heap.stats().free, 0);
        unsafe { heap.deallocate(pointer, layout).unwrap() };
        assert_eq!(heap.stats(), initial);
        assert_eq!(heap.peak_used(), initial.capacity);
        heap.reset_peak();
        assert_eq!(heap.peak_used(), 0);
    }

    #[test]
    fn deterministic_mixed_lifetimes_do_not_overlap_or_lose_space() {
        let mut arena = vec![MaybeUninit::uninit(); 131072];
        let mut heap = Heap::new(&mut arena).unwrap();
        let initial = heap.stats();
        let mut live: Vec<(*mut u8, Layout, u8)> = Vec::new();
        let mut seed = 0x12345678u64;
        for step in 0..4000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            if seed & 3 == 0 && !live.is_empty() {
                let index = (seed >> 32) as usize % live.len();
                let (pointer, layout, value) = live.swap_remove(index);
                // SAFETY: each pointer is a unique live allocation with known
                // initialized contents; the original layout is retained.
                unsafe {
                    for i in 0..layout.size() {
                        assert_eq!(*pointer.add(i), value);
                    }
                    heap.deallocate(pointer, layout).unwrap();
                }
            } else {
                let layout = Layout::from_size_align(
                    1 + (seed >> 16) as usize % 1024,
                    1 << ((seed >> 48) % 10),
                )
                .unwrap();
                let pointer = heap.allocate(layout);
                if pointer.is_null() {
                    continue;
                }
                assert_eq!(pointer as usize % layout.align(), 0);
                for &(other, other_layout, _) in &live {
                    assert!(
                        (pointer as usize + layout.size() <= other as usize)
                            || (other as usize + other_layout.size() <= pointer as usize)
                    );
                }
                unsafe { pointer.write_bytes(step as u8, layout.size()) };
                live.push((pointer, layout, step as u8));
            }
        }
        for (pointer, layout, _) in live {
            // SAFETY: remaining live allocations are returned exactly once.
            unsafe { heap.deallocate(pointer, layout).unwrap() };
        }
        assert_eq!(heap.stats(), initial);
    }

    #[test]
    fn undersized_arena_and_unrepresentable_request_are_rejected() {
        assert!(Heap::new(&mut [MaybeUninit::uninit(); 8]).is_err());
        let mut arena = [MaybeUninit::uninit(); 64];
        let mut heap = Heap::new(&mut arena).unwrap();
        let initial = heap.stats();
        let huge = Layout::from_size_align(isize::MAX as usize - 15, 16).unwrap();
        assert!(heap.allocate(huge).is_null());
        assert_eq!(heap.stats(), initial);
    }

    #[test]
    fn cursor_and_burst_hint_preserve_coalescing_and_reject_double_free() {
        let mut arena = vec![MaybeUninit::uninit(); 131072];
        let mut heap = Heap::new(&mut arena).unwrap();
        let initial = heap.stats();
        let layout = Layout::from_size_align(128, 16).unwrap();
        let obstacle_layout = Layout::from_size_align(64, 16).unwrap();
        let mut items = Vec::new();
        let mut obstacles = Vec::new();
        // Create interleaved obstacles + bursts to simulate `lat_fs` dir/node layout.
        for group in 0..16usize {
            let obs = heap.allocate(obstacle_layout);
            assert!(!obs.is_null());
            obstacles.push(obs);
            for i in 0..24usize {
                let p = heap.allocate(layout);
                assert!(!p.is_null());
                unsafe { p.write_bytes(((group + i) & 0xff) as u8, 128) };
                items.push(p);
            }
        }
        // Free items in forward order (exercises `dealloc_cursor` O(1) path).
        for &p in &items {
            unsafe { heap.deallocate(p, layout).unwrap() };
        }
        // Double-free must still be rejected.
        assert_eq!(
            unsafe { heap.deallocate(items[0], layout) },
            Err(HeapError::InvalidFree)
        );
        // Re-allocate burst and free in reverse order (exercises `next == cursor` merge).
        let mut rev = Vec::new();
        for _ in 0..128 {
            let p = heap.allocate(layout);
            assert!(!p.is_null());
            rev.push(p);
        }
        for &p in rev.iter().rev() {
            unsafe { heap.deallocate(p, layout).unwrap() };
        }
        for &obs in &obstacles {
            unsafe { heap.deallocate(obs, obstacle_layout).unwrap() };
        }
        assert_eq!(heap.stats(), initial);
    }
}
