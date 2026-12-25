//! Family-scoped read-only ext4 page cache for immutable lower-volume ELF
//! executables, dynamic linkers, shared libraries, and private file mappings.
//!
//! Ownership and lifetime invariants:
//! - Every cached physical frame is wrapped in `Rc<OwnedFrames<'pool, 'storage>>`
//!   and tagged with `(disk_node.owner(), disk_node.number(), page_idx)`. Because
//!   `ext4_file::ReadOnlyVolume` is strictly immutable and hands out unique,
//!   never-reused volume identities, cached pages can never go stale or alias
//!   across volumes.
//! - The cache lives strictly inside a single `process::run` family lifetime and
//!   is dropped after all process address spaces are torn down, before the
//!   per-program `free_before == free_after` frame-balance audit.
//! - Sharing a cached frame into a `UserAddressSpace` as `UserFrame::Cow(Rc)`
//!   guarantees safety even for logically writable private mappings: while the
//!   cache holds an `Rc`, `Rc::strong_count >= 2`, so any write fault or
//!   `copy_to_user` breaks COW into a fresh private frame without mutating the
//!   cached page; if the cache later evicts its slot and `strong_count` drops to
//!   1, the sole remaining process owns the frame exclusively.
//! - A fixed 4096-slot 4-way sequential set-associative table (1024 sets ×
//!   4 ways, ~96 KiB slot array + 1 KiB clock state, max 16 MiB physical frames,
//!   0% self-conflict for `<= 4 MiB` sequential files) plus up to 8 LRU
//!   [`RoSegment`] entries and a `CACHE_MIN_FREE_FRAMES` low-water reserve
//!   bounds both heap and physical frame consumption and avoids starving OOM
//!   stress tests.

use alloc::{boxed::Box, rc::Rc, vec::Vec};

use crate::fs::{
    ext4_file::Node as DiskNode,
    ext4_ro::FsError,
    vfs::{FileSystem, Node},
};
use crate::mm::{
    owned::{FramePool, OwnedFrames},
    paging::PAGE_SIZE,
    phys::{self, IdentityRam},
};

const CACHE_SETS: usize = 1024;
const CACHE_WAYS: usize = 4;
const CACHE_SLOTS: usize = CACHE_SETS * CACHE_WAYS;
/// Minimum free physical frames left untouched in the pool before caching new
/// pages, preventing the cache from starving OOM / memory-pressure workloads.
const CACHE_MIN_FREE_FRAMES: usize = 2048;
/// Maximum contiguous pages fetched in one ext4 `read_at` batch on cache miss.
const READAHEAD_PAGES: usize = 16;
/// Maximum number of full read-only ELF segments cached per family (LRU).
const MAX_RO_SEGMENTS: usize = 16;
/// Upper bound on pages per cached read-only ELF segment (matches startup cap).
const MAX_RO_SEGMENT_PAGES: usize = 2048;

/// Cached immutable read-only ELF loadable segment (e.g. `.text` / `.rodata`).
///
/// Retaining the segment's refcounted frames and pre-extracted physical page
/// addresses once lets `execve`, `fork`, and `exit` share the entire segment
/// with O(1) metadata ownership (`1 Rc::clone` / `1 Rc::drop`) and install all
/// hardware L0 leaf PTEs in one tight direct-mapped loop.
pub struct RoSegment<'pool, 'storage> {
    pub frames: Box<[Rc<OwnedFrames<'pool, 'storage>>]>,
    pub phys_addrs: Box<[usize]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RoSegmentKey {
    owner: usize,
    inode: u32,
    seg_offset: u64,
    vaddr_page_off: u16,
    filesz: u64,
    page_count: u32,
}

struct CachedRoSegment<'pool, 'storage> {
    key: RoSegmentKey,
    segment: Rc<RoSegment<'pool, 'storage>>,
}

struct CacheSlot<'pool, 'storage> {
    owner: usize,
    inode: u32,
    page_idx: u32,
    frame: Option<Rc<OwnedFrames<'pool, 'storage>>>,
}

impl<'pool, 'storage> CacheSlot<'pool, 'storage> {
    const fn empty() -> Self {
        Self {
            owner: 0,
            inode: 0,
            page_idx: 0,
            frame: None,
        }
    }
}

/// Map sequential pages of one `(owner, inode)` to sequential sets so any
/// single file up to `CACHE_SETS * 4 KiB` (4 MiB) experiences zero self-
/// collisions, while 4-way associativity lets up to 4 active binaries/libs
/// coexist without conflict evictions.
#[inline]
fn hash_set(owner: usize, inode: u32, page_idx: u32) -> usize {
    let k = (owner as u64) ^ (u64::from(inode) << 17);
    let h = k.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let file_base = (h ^ (h >> 32)) as usize;
    file_base.wrapping_add(page_idx as usize) & (CACHE_SETS - 1)
}

/// Bounded 4-way set-associative page cache for immutable read-only ext4 files.
pub struct Ext4PageCache<'pool, 'storage> {
    slots: Box<[CacheSlot<'pool, 'storage>]>,
    clock: Box<[u8]>,
    scratch: Vec<u8>,
    ro_segments: Vec<CachedRoSegment<'pool, 'storage>>,
    populated_any: bool,
}

impl<'pool, 'storage> Ext4PageCache<'pool, 'storage> {
    /// Allocate an empty cache fallibly (`96 KiB` slot array + `1 KiB` clock).
    pub fn try_new() -> Option<Self> {
        let mut slots = Vec::new();
        slots.try_reserve_exact(CACHE_SLOTS).ok()?;
        slots.resize_with(CACHE_SLOTS, CacheSlot::empty);
        let mut clock = Vec::new();
        clock.try_reserve_exact(CACHE_SETS).ok()?;
        clock.resize(CACHE_SETS, 0);
        Some(Self {
            slots: slots.into_boxed_slice(),
            clock: clock.into_boxed_slice(),
            scratch: Vec::new(),
            ro_segments: Vec::new(),
            populated_any: false,
        })
    }

    /// Return and clear whether any new physical frame was populated into the
    /// cache since the last check (used to skip redundant `fence.i`/`ibar` on
    /// pure cache-hit `execve`s).
    #[inline]
    pub fn take_populated_any(&mut self) -> bool {
        core::mem::replace(&mut self.populated_any, false)
    }

    /// Look up one cached 4 KiB page (`O(1)`, 4-way check).
    #[inline]
    pub fn get(
        &self,
        owner: usize,
        inode: u32,
        page_idx: u32,
    ) -> Option<Rc<OwnedFrames<'pool, 'storage>>> {
        if owner == 0 {
            return None;
        }
        let base = hash_set(owner, inode, page_idx) * CACHE_WAYS;
        for slot in &self.slots[base..base + CACHE_WAYS] {
            if slot.owner == owner && slot.inode == inode && slot.page_idx == page_idx {
                return slot.frame.as_ref().map(Rc::clone);
            }
        }
        None
    }

    #[inline]
    fn contains(&self, owner: usize, inode: u32, page_idx: u32) -> bool {
        if owner == 0 {
            return false;
        }
        let base = hash_set(owner, inode, page_idx) * CACHE_WAYS;
        self.slots[base..base + CACHE_WAYS].iter().any(|slot| {
            slot.owner == owner
                && slot.inode == inode
                && slot.page_idx == page_idx
                && slot.frame.is_some()
        })
    }

    fn insert(
        &mut self,
        owner: usize,
        inode: u32,
        page_idx: u32,
        frame: Rc<OwnedFrames<'pool, 'storage>>,
    ) {
        if owner == 0 {
            return;
        }
        let set = hash_set(owner, inode, page_idx);
        let base = set * CACHE_WAYS;
        for way in 0..CACHE_WAYS {
            let slot = &self.slots[base + way];
            if slot.frame.is_none()
                || (slot.owner == owner && slot.inode == inode && slot.page_idx == page_idx)
            {
                self.slots[base + way] = CacheSlot {
                    owner,
                    inode,
                    page_idx,
                    frame: Some(frame),
                };
                self.populated_any = true;
                return;
            }
        }
        let way = usize::from(self.clock[set] & (CACHE_WAYS as u8 - 1));
        self.clock[set] = self.clock[set].wrapping_add(1) & (CACHE_WAYS as u8 - 1);
        self.slots[base + way] = CacheSlot {
            owner,
            inode,
            page_idx,
            frame: Some(frame),
        };
        self.populated_any = true;
    }

    /// Return a cached frame for `(node, page_idx)`, or read up to
    /// `READAHEAD_PAGES` contiguous missing pages up to `batch_end_page` in one
    /// ext4 `read_at` call.
    ///
    /// Returns `Ok(None)` without failing when `page_idx` is past EOF, when the
    /// pool is below the low-water reserve, or when `Rc` metadata allocation
    /// fails so the caller can fall back to an uncached direct read.
    #[allow(clippy::too_many_arguments)]
    pub fn get_or_load_page(
        &mut self,
        fs: &mut dyn FileSystem,
        pool: &'pool FramePool<'storage>,
        ram: &IdentityRam,
        disk_node: DiskNode,
        page_idx: u32,
        batch_end_page: u32,
    ) -> Result<Option<Rc<OwnedFrames<'pool, 'storage>>>, FsError> {
        let owner = disk_node.owner();
        let inode = disk_node.number();
        if let Some(hit) = self.get(owner, inode, page_idx) {
            return Ok(Some(hit));
        }
        let file_size = disk_node.size();
        let start_offset = u64::from(page_idx) * (PAGE_SIZE as u64);
        if start_offset >= file_size || owner == 0 {
            return Ok(None);
        }
        let free = pool.free_frames();
        if free <= CACHE_MIN_FREE_FRAMES {
            return Ok(None);
        }
        let file_pages = file_size.div_ceil(PAGE_SIZE as u64).min(u32::MAX as u64) as u32;
        let max_budget = (free - CACHE_MIN_FREE_FRAMES).min(READAHEAD_PAGES);
        let mut end = batch_end_page
            .max(page_idx.saturating_add(1))
            .min(file_pages)
            .min(page_idx.saturating_add(max_budget as u32));
        // Stop read-ahead at the first page already resident in cache.
        let mut probe = page_idx.saturating_add(1);
        while probe < end {
            if self.contains(owner, inode, probe) {
                end = probe;
                break;
            }
            probe += 1;
        }
        let mut n_pages = (end - page_idx) as usize;
        if n_pages == 0 {
            return Ok(None);
        }
        let vfs_node = Node::Disk(disk_node);
        if n_pages > 1 {
            let need = n_pages * PAGE_SIZE;
            if self.scratch.len() < need {
                if self.scratch.try_reserve(need - self.scratch.len()).is_ok() {
                    self.scratch.resize(need, 0);
                } else {
                    n_pages = 1;
                }
            }
        }
        if n_pages == 1 {
            let Some(frame) = pool.allocate() else {
                return Ok(None);
            };
            let read_len = (file_size - start_offset).min(PAGE_SIZE as u64) as usize;
            // SAFETY: `frame` is a newly allocated exclusive aligned RAM frame
            // with no active user mapping or alias; we fill `[..read_len]` and
            // zero `[read_len..PAGE_SIZE]`.
            unsafe {
                phys::with_identity_slice_mut(
                    ram,
                    frame.address(),
                    PAGE_SIZE,
                    |dst| -> Result<(), FsError> {
                        read_exact_file(fs, &vfs_node, start_offset, &mut dst[..read_len])?;
                        if read_len < PAGE_SIZE {
                            phys::fast_zero_bytes(
                                dst.as_mut_ptr().add(read_len),
                                PAGE_SIZE - read_len,
                            );
                        }
                        Ok(())
                    },
                )?;
            }
            let Ok(rc) = Rc::try_new(frame) else {
                return Ok(None);
            };
            self.insert(owner, inode, page_idx, Rc::clone(&rc));
            return Ok(Some(rc));
        }
        let total_bytes = (file_size - start_offset).min((n_pages * PAGE_SIZE) as u64) as usize;
        read_exact_file(
            fs,
            &vfs_node,
            start_offset,
            &mut self.scratch[..total_bytes],
        )?;
        let mut first_rc: Option<Rc<OwnedFrames<'pool, 'storage>>> = None;
        for k in 0..n_pages {
            let Some(frame) = pool.allocate() else {
                break;
            };
            let slice_start = k * PAGE_SIZE;
            let valid = total_bytes.saturating_sub(slice_start).min(PAGE_SIZE);
            // SAFETY: `frame` is a newly allocated exclusive aligned RAM frame
            // on the sole hart; `[0..valid]` copies from `self.scratch` and
            // `[valid..PAGE_SIZE]` is zeroed.
            unsafe {
                phys::copy_to_identity(
                    ram,
                    frame.address(),
                    &self.scratch[slice_start..slice_start + valid],
                );
                if valid < PAGE_SIZE {
                    phys::zero_identity(
                        ram,
                        crate::mm::PhysAddr(frame.address().0 + valid),
                        PAGE_SIZE - valid,
                    );
                }
            }
            let Ok(rc) = Rc::try_new(frame) else {
                break;
            };
            let cur_page = page_idx + k as u32;
            if k == 0 {
                first_rc = Some(Rc::clone(&rc));
            }
            self.insert(owner, inode, cur_page, rc);
        }
        Ok(first_rc)
    }

    /// Read arbitrary bytes from an immutable ext4 file through the page cache
    /// (serving ELF headers, PHDRs, `.interp`, and partial segment boundary
    /// pages without redundant disk I/O).
    pub fn read_bytes(
        &mut self,
        fs: &mut dyn FileSystem,
        pool: &'pool FramePool<'storage>,
        ram: &IdentityRam,
        disk_node: DiskNode,
        offset: u64,
        out: &mut [u8],
    ) -> Result<usize, FsError> {
        let file_size = disk_node.size();
        if offset >= file_size || out.is_empty() {
            return Ok(0);
        }
        let max_len = (file_size - offset).min(out.len() as u64) as usize;
        let mut done = 0usize;
        while done < max_len {
            let pos = offset + done as u64;
            let page_idx_u64 = pos >> 12;
            let page_off = (pos as usize) & (PAGE_SIZE - 1);
            let take = (max_len - done).min(PAGE_SIZE - page_off);
            let batch_end =
                ((offset + max_len as u64).div_ceil(PAGE_SIZE as u64)).min(u32::MAX as u64) as u32;
            if let Ok(page_idx) = u32::try_from(page_idx_u64) {
                if let Some(rc) =
                    self.get_or_load_page(fs, pool, ram, disk_node, page_idx, batch_end)?
                {
                    // SAFETY: `rc` owns a live aligned physical RAM frame whose
                    // contents are immutable and identity-mapped.
                    unsafe {
                        phys::copy_from_identity(
                            ram,
                            crate::mm::PhysAddr(rc.address().0 + page_off),
                            &mut out[done..done + take],
                        );
                    }
                    done += take;
                    continue;
                }
            }
            let vfs_node = Node::Disk(disk_node);
            read_exact_file(fs, &vfs_node, pos, &mut out[done..done + take])?;
            done += take;
        }
        Ok(done)
    }

    /// Return a cached [`RoSegment`] for an immutable read-only ELF segment
    /// `(disk_node, seg_vaddr, seg_offset, filesz, page_count)`, or build and
    /// cache it in the 8-entry LRU table.
    ///
    /// Full page-aligned in-file pages are shared directly with `self.slots`
    /// without duplicating physical frames; partial leading/trailing or pure
    /// zero tail pages are materialized once into immutable refcounted frames.
    /// Returns `Ok(None)` when the segment exceeds the cap, when the frame pool
    /// is at or below `CACHE_MIN_FREE_FRAMES`, or on metadata OOM so the caller
    /// can fall back to the per-page loader.
    #[allow(clippy::too_many_arguments)]
    pub fn get_or_build_ro_segment(
        &mut self,
        fs: &mut dyn FileSystem,
        pool: &'pool FramePool<'storage>,
        ram: &IdentityRam,
        disk_node: DiskNode,
        seg_vaddr: u64,
        seg_offset: u64,
        filesz: u64,
        page_count: usize,
    ) -> Result<Option<Rc<RoSegment<'pool, 'storage>>>, FsError> {
        let owner = disk_node.owner();
        let inode = disk_node.number();
        if owner == 0 || page_count == 0 || page_count > MAX_RO_SEGMENT_PAGES {
            return Ok(None);
        }
        let key = RoSegmentKey {
            owner,
            inode,
            seg_offset,
            vaddr_page_off: (seg_vaddr & (PAGE_SIZE as u64 - 1)) as u16,
            filesz,
            page_count: page_count as u32,
        };
        if let Some(idx) = self.ro_segments.iter().position(|e| e.key == key) {
            if idx != 0 {
                self.ro_segments[..=idx].rotate_right(1);
            }
            return Ok(Some(Rc::clone(&self.ro_segments[0].segment)));
        }
        if pool.free_frames() <= CACHE_MIN_FREE_FRAMES {
            return Ok(None);
        }
        let mut frames = Vec::new();
        if frames.try_reserve_exact(page_count).is_err() {
            return Ok(None);
        }
        let mut phys_addrs = Vec::new();
        if phys_addrs.try_reserve_exact(page_count).is_err() {
            return Ok(None);
        }
        let file_len = disk_node.size();
        let file_low = u64::from(key.vaddr_page_off);
        let file_high = file_low.saturating_add(filesz);
        let batch_end_page = seg_offset
            .saturating_add(filesz)
            .div_ceil(PAGE_SIZE as u64)
            .min(u32::MAX as u64) as u32;
        for i in 0..page_count {
            let rel_va = (i as u64) * (PAGE_SIZE as u64);
            let low = rel_va.max(file_low);
            let high = (rel_va + PAGE_SIZE as u64).min(file_high);
            let rc = if low < high {
                let lead = (low - rel_va) as usize;
                let count = (high - low) as usize;
                let offset = seg_offset + (low - file_low);
                let direct_cacheable = lead == 0
                    && (offset & (PAGE_SIZE as u64 - 1)) == 0
                    && (count == PAGE_SIZE || offset + count as u64 == file_len);
                if direct_cacheable {
                    let Ok(page_idx) = u32::try_from(offset >> 12) else {
                        return Ok(None);
                    };
                    let Some(hit) =
                        self.get_or_load_page(fs, pool, ram, disk_node, page_idx, batch_end_page)?
                    else {
                        return Ok(None);
                    };
                    hit
                } else {
                    if pool.free_frames() <= CACHE_MIN_FREE_FRAMES {
                        return Ok(None);
                    }
                    let Some(frame) = pool.allocate() else {
                        return Ok(None);
                    };
                    let addr = frame.address();
                    let trail_off = lead + count;
                    if lead > 0 {
                        // SAFETY: newly allocated exclusive frame; `[0..lead]` in bounds.
                        unsafe { phys::zero_identity(ram, addr, lead) };
                    }
                    // SAFETY: newly allocated exclusive frame; `[lead..lead+count]` in bounds.
                    unsafe {
                        phys::with_identity_slice_mut(
                            ram,
                            crate::mm::PhysAddr(addr.0 + lead),
                            count,
                            |dst| -> Result<(), FsError> {
                                let got = self.read_bytes(fs, pool, ram, disk_node, offset, dst)?;
                                if got != count {
                                    return Err(FsError::Corrupt("short ro segment read"));
                                }
                                Ok(())
                            },
                        )?;
                    }
                    if trail_off < PAGE_SIZE {
                        // SAFETY: newly allocated exclusive frame; `[trail_off..PAGE_SIZE]` in bounds.
                        unsafe {
                            phys::zero_identity(
                                ram,
                                crate::mm::PhysAddr(addr.0 + trail_off),
                                PAGE_SIZE - trail_off,
                            );
                        }
                    }
                    let Ok(rc) = Rc::try_new(frame) else {
                        return Ok(None);
                    };
                    self.populated_any = true;
                    rc
                }
            } else {
                if pool.free_frames() <= CACHE_MIN_FREE_FRAMES {
                    return Ok(None);
                }
                let Some(frame) = pool.allocate() else {
                    return Ok(None);
                };
                // SAFETY: newly allocated exclusive frame; zeroed for pure BSS tail page.
                unsafe { phys::zero_identity(ram, frame.address(), PAGE_SIZE) };
                let Ok(rc) = Rc::try_new(frame) else {
                    return Ok(None);
                };
                self.populated_any = true;
                rc
            };
            phys_addrs.push(rc.address().0);
            frames.push(rc);
        }
        let Ok(seg) = Rc::try_new(RoSegment {
            frames: frames.into_boxed_slice(),
            phys_addrs: phys_addrs.into_boxed_slice(),
        }) else {
            return Ok(None);
        };
        if self.ro_segments.len() >= MAX_RO_SEGMENTS {
            self.ro_segments.pop();
        }
        if self.ro_segments.try_reserve(1).is_ok() {
            self.ro_segments.insert(
                0,
                CachedRoSegment {
                    key,
                    segment: Rc::clone(&seg),
                },
            );
        }
        Ok(Some(seg))
    }

    /// Count currently populated cache slots (for diagnostics and unit tests).
    #[cfg(test)]
    pub fn populated_slots(&self) -> usize {
        self.slots.iter().filter(|s| s.frame.is_some()).count()
    }
}

fn read_exact_file(
    fs: &mut dyn FileSystem,
    node: &Node,
    mut offset: u64,
    mut out: &mut [u8],
) -> Result<(), FsError> {
    while !out.is_empty() {
        let got = fs.read_at(node, offset, out)?;
        if got == 0 {
            return Err(FsError::Corrupt("short ext4 cache read"));
        }
        offset = offset.checked_add(got as u64).ok_or(FsError::TooLarge)?;
        out = &mut out[got..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::{Region, Regions};
    use crate::fs::{
        ext4_file::ReadOnlyVolume,
        ext4_ro::{BlockRead, BLOCK_SIZE},
    };
    use crate::mm::{FrameAllocator, FRAME_SIZE};
    use alloc::{vec, vec::Vec};

    /// Build a minimal valid single-file read-only ext4 image in memory.
    fn make_ext4_image(file_data: &[u8]) -> Vec<u8> {
        let data_blocks = file_data.len().div_ceil(BLOCK_SIZE).max(1);
        let first_data_block = 6usize;
        let total_blocks = first_data_block + data_blocks;
        let mut img = vec![0u8; total_blocks * BLOCK_SIZE];
        let sb = 1024;
        let write_u16 = |buf: &mut [u8], off: usize, v: u16| {
            buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
        };
        let write_u32 = |buf: &mut [u8], off: usize, v: u32| {
            buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
        };
        write_u32(&mut img, sb + 0x00, 16); // inodes_count
        write_u32(&mut img, sb + 0x04, total_blocks as u32); // blocks_count_lo
        write_u32(&mut img, sb + 0x18, 2); // log_block_size -> 4096
        write_u32(&mut img, sb + 0x20, total_blocks as u32); // blocks_per_group
        write_u32(&mut img, sb + 0x28, 16); // inodes_per_group
        write_u16(&mut img, sb + 0x38, 0xef53); // magic
        write_u16(&mut img, sb + 0x3a, 1); // s_state = EXT4_VALID_FS
        write_u32(&mut img, sb + 0x4c, 1); // rev_level
        write_u16(&mut img, sb + 0x58, 128); // inode_size
        write_u32(&mut img, sb + 0x60, 0x42); // feature_incompat = EXTENTS | FILETYPE
        write_u16(&mut img, sb + 0xfe, 32); // desc_size

        // Group descriptor at block 1: inode table at block 2.
        let gd = BLOCK_SIZE;
        write_u32(&mut img, gd + 0x08, 2);

        // Root inode (ino=2 -> index 1) at block 2 + 128.
        let root_off = 2 * BLOCK_SIZE + 128;
        write_u16(&mut img, root_off + 0x00, 0o040755);
        write_u32(&mut img, root_off + 0x04, BLOCK_SIZE as u32);
        write_u32(&mut img, root_off + 0x20, 0x0008_0000); // EXT4_EXTENTS_FL
                                                           // Extent header + 1 leaf pointing to block 5 (root dir).
        let rh = root_off + 0x28;
        write_u16(&mut img, rh, 0xf30a);
        write_u16(&mut img, rh + 2, 1);
        write_u16(&mut img, rh + 4, 4);
        write_u16(&mut img, rh + 6, 0);
        write_u32(&mut img, rh + 12, 0); // ee_block
        write_u16(&mut img, rh + 16, 1); // ee_len
        write_u16(&mut img, rh + 18, 0); // ee_start_hi
        write_u32(&mut img, rh + 20, 5); // ee_start_lo

        // Regular file inode (ino=12 -> index 11) at block 2 + 11*128.
        let file_off = 2 * BLOCK_SIZE + 11 * 128;
        write_u16(&mut img, file_off + 0x00, 0o100644);
        write_u32(&mut img, file_off + 0x04, file_data.len() as u32);
        write_u32(&mut img, file_off + 0x20, 0x0008_0000);
        let fh = file_off + 0x28;
        write_u16(&mut img, fh, 0xf30a);
        write_u16(&mut img, fh + 2, 1);
        write_u16(&mut img, fh + 4, 4);
        write_u16(&mut img, fh + 6, 0);
        write_u32(&mut img, fh + 12, 0);
        write_u16(&mut img, fh + 16, data_blocks as u16);
        write_u16(&mut img, fh + 18, 0);
        write_u32(&mut img, fh + 20, first_data_block as u32);

        // Root directory at block 5: single entry "blob" -> ino=12.
        let dir = 5 * BLOCK_SIZE;
        write_u32(&mut img, dir, 12);
        write_u16(&mut img, dir + 4, BLOCK_SIZE as u16);
        img[dir + 6] = 4;
        img[dir + 7] = 1;
        img[dir + 8..dir + 12].copy_from_slice(b"blob");

        let dst_start = first_data_block * BLOCK_SIZE;
        img[dst_start..dst_start + file_data.len()].copy_from_slice(file_data);
        img
    }

    struct CountingMemDisk {
        data: Vec<u8>,
        reads: usize,
    }

    impl BlockRead for CountingMemDisk {
        fn block_count(&self) -> u64 {
            (self.data.len() / BLOCK_SIZE) as u64
        }
        fn read_block(&mut self, index: u64, out: &mut [u8; BLOCK_SIZE]) -> Result<(), FsError> {
            self.reads += 1;
            let start = (index as usize) * BLOCK_SIZE;
            out.copy_from_slice(&self.data[start..start + BLOCK_SIZE]);
            Ok(())
        }
    }

    #[test]
    fn ext4_cache_batches_hits_pads_eof_and_releases_all_frames() {
        let file_len = PAGE_SIZE * 3 + 123;
        let mut payload = vec![0u8; file_len];
        for (i, b) in payload.iter_mut().enumerate() {
            *b = ((i * 37 + 11) & 0xff) as u8;
        }
        let disk = CountingMemDisk {
            data: make_ext4_image(&payload),
            reads: 0,
        };
        let mut fs = ReadOnlyVolume::open(disk).expect("open ext4");
        let disk_node = fs.lookup(b"/blob").expect("lookup /blob");

        // Host RAM backing large enough to exceed `CACHE_MIN_FREE_FRAMES`.
        let total_frames = CACHE_MIN_FREE_FRAMES + 32;
        let mut backing = vec![0u8; (total_frames + 2) * FRAME_SIZE];
        let base = (backing.as_mut_ptr() as usize).next_multiple_of(FRAME_SIZE);
        let mut regions = Regions::default();
        regions
            .push(Region::from_size(base, total_frames * FRAME_SIZE).expect("region"))
            .expect("push");
        let mut bitmap = vec![0u64; total_frames.div_ceil(64)];
        let alloc = FrameAllocator::new(regions, &mut bitmap).expect("alloc");
        let pool = FramePool::new(alloc);
        // SAFETY: `backing` is live, aligned RAM owned exclusively by this test.
        let ram = unsafe { IdentityRam::new() };
        let free_before = pool.free_frames();

        {
            let mut cache = Ext4PageCache::try_new().expect("cache alloc");
            let p0 = cache
                .get_or_load_page(&mut fs, &pool, &ram, disk_node, 0, 4)
                .expect("load p0")
                .expect("cached p0");
            assert_eq!(cache.populated_slots(), 4);
            let reads_after_batch = fs.device().reads;

            // Pages 0..4 must all hit cache with zero additional disk reads.
            for idx in 0..4u32 {
                let rc = cache
                    .get_or_load_page(&mut fs, &pool, &ram, disk_node, idx, 4)
                    .expect("hit")
                    .expect("cached");
                let mut buf = [0u8; PAGE_SIZE];
                // SAFETY: `rc` owns a valid test frame.
                unsafe { phys::copy_from_identity(&ram, rc.address(), &mut buf) };
                let off = (idx as usize) * PAGE_SIZE;
                let valid = file_len.saturating_sub(off).min(PAGE_SIZE);
                assert_eq!(&buf[..valid], &payload[off..off + valid]);
                assert!(buf[valid..].iter().all(|&b| b == 0));
            }
            assert_eq!(fs.device().reads, reads_after_batch);

            // `read_bytes` crossing page boundary also hits cache with zero reads.
            let mut cross = [0u8; 200];
            let got = cache
                .read_bytes(
                    &mut fs,
                    &pool,
                    &ram,
                    disk_node,
                    PAGE_SIZE as u64 - 50,
                    &mut cross,
                )
                .expect("read_bytes");
            assert_eq!(got, 200);
            assert_eq!(&cross[..], &payload[PAGE_SIZE - 50..PAGE_SIZE + 150]);
            assert_eq!(fs.device().reads, reads_after_batch);

            // Cross-volume isolation: different owner never aliases.
            assert!(cache
                .get(disk_node.owner() + 1, disk_node.number(), 0)
                .is_none());
            drop(p0);
        }
        assert_eq!(pool.free_frames(), free_before);
    }

    #[test]
    fn ext4_cache_respects_low_water_reserve() {
        let payload = vec![0x5a; PAGE_SIZE * 2];
        let disk = CountingMemDisk {
            data: make_ext4_image(&payload),
            reads: 0,
        };
        let mut fs = ReadOnlyVolume::open(disk).expect("open ext4");
        let disk_node = fs.lookup(b"/blob").expect("lookup /blob");

        let total_frames = 32;
        let mut backing = vec![0u8; (total_frames + 2) * FRAME_SIZE];
        let base = (backing.as_mut_ptr() as usize).next_multiple_of(FRAME_SIZE);
        let mut regions = Regions::default();
        regions
            .push(Region::from_size(base, total_frames * FRAME_SIZE).expect("region"))
            .expect("push");
        let mut bitmap = vec![0u64; total_frames.div_ceil(64)];
        let alloc = FrameAllocator::new(regions, &mut bitmap).expect("alloc");
        let pool = FramePool::new(alloc);
        // SAFETY: test RAM.
        let ram = unsafe { IdentityRam::new() };
        let free_before = pool.free_frames();

        let mut cache = Ext4PageCache::try_new().expect("cache alloc");
        let res = cache
            .get_or_load_page(&mut fs, &pool, &ram, disk_node, 0, 2)
            .expect("low water ok");
        assert!(res.is_none());
        assert_eq!(cache.populated_slots(), 0);
        assert_eq!(pool.free_frames(), free_before);
    }

    #[test]
    fn ext4_cache_builds_reuses_and_releases_ro_segments() {
        let file_len = PAGE_SIZE * 3 + 500;
        let mut payload = vec![0u8; file_len];
        for (i, b) in payload.iter_mut().enumerate() {
            *b = ((i * 29 + 7) & 0xff) as u8;
        }
        let disk = CountingMemDisk {
            data: make_ext4_image(&payload),
            reads: 0,
        };
        let mut fs = ReadOnlyVolume::open(disk).expect("open ext4");
        let disk_node = fs.lookup(b"/blob").expect("lookup /blob");

        let total_frames = CACHE_MIN_FREE_FRAMES + 64;
        let mut backing = vec![0u8; (total_frames + 2) * FRAME_SIZE];
        let base = (backing.as_mut_ptr() as usize).next_multiple_of(FRAME_SIZE);
        let mut regions = Regions::default();
        regions
            .push(Region::from_size(base, total_frames * FRAME_SIZE).expect("region"))
            .expect("push");
        let mut bitmap = vec![0u64; total_frames.div_ceil(64)];
        let alloc = FrameAllocator::new(regions, &mut bitmap).expect("alloc");
        let pool = FramePool::new(alloc);
        // SAFETY: `backing` is live aligned RAM owned by this test.
        let ram = unsafe { IdentityRam::new() };
        let free_before = pool.free_frames();

        {
            let mut cache = Ext4PageCache::try_new().expect("cache alloc");
            // 1. Page-aligned RO segment with trailing EOF + 1 pure zero BSS page.
            let seg1 = cache
                .get_or_build_ro_segment(
                    &mut fs,
                    &pool,
                    &ram,
                    disk_node,
                    0x10000,
                    0,
                    file_len as u64,
                    5,
                )
                .expect("build seg1")
                .expect("cached seg1");
            assert_eq!(seg1.frames.len(), 5);
            assert_eq!(seg1.phys_addrs.len(), 5);
            assert!(cache.take_populated_any());
            let reads_after_first = fs.device().reads;

            // Second lookup hits LRU cache: identical Rc, zero disk reads, populated_any=false.
            let seg1_hit = cache
                .get_or_build_ro_segment(
                    &mut fs,
                    &pool,
                    &ram,
                    disk_node,
                    0x20000, // same page_off=0, seg_offset=0, filesz, page_count
                    0,
                    file_len as u64,
                    5,
                )
                .expect("hit seg1")
                .expect("cached seg1 hit");
            assert!(Rc::ptr_eq(&seg1, &seg1_hit));
            assert_eq!(fs.device().reads, reads_after_first);
            assert!(!cache.take_populated_any());

            // Verify contents of all 5 pages including partial EOF and pure-zero page 4.
            for i in 0..5usize {
                let mut buf = [0u8; PAGE_SIZE];
                // SAFETY: `seg1.frames[i]` owns a live frame in `backing`.
                unsafe {
                    phys::copy_from_identity(
                        &ram,
                        crate::mm::PhysAddr(seg1.phys_addrs[i]),
                        &mut buf,
                    )
                };
                let off = i * PAGE_SIZE;
                let valid = file_len.saturating_sub(off).min(PAGE_SIZE);
                if valid > 0 {
                    assert_eq!(&buf[..valid], &payload[off..off + valid]);
                }
                assert!(buf[valid..].iter().all(|&b| b == 0));
            }

            // 2. Partial leading + partial trailing boundary RO segment (lead=128, len=600).
            let seg2 = cache
                .get_or_build_ro_segment(&mut fs, &pool, &ram, disk_node, 0x30080, 200, 600, 1)
                .expect("build seg2")
                .expect("cached seg2");
            assert!(cache.take_populated_any());
            let mut buf = [0u8; PAGE_SIZE];
            // SAFETY: `seg2.frames[0]` owns a live frame in `backing`.
            unsafe {
                phys::copy_from_identity(&ram, crate::mm::PhysAddr(seg2.phys_addrs[0]), &mut buf)
            };
            assert!(buf[..128].iter().all(|&b| b == 0));
            assert_eq!(&buf[128..728], &payload[200..800]);
            assert!(buf[728..].iter().all(|&b| b == 0));

            drop((seg1, seg1_hit, seg2));
        }
        assert_eq!(pool.free_frames(), free_before);
    }
}
