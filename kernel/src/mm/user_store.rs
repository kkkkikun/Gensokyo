//! Two-tier virtual-memory metadata store for [`super::UserAddressSpace`]:
//!
//! 1. [`AnonVmas`]: sorted, non-overlapping, coalesced intervals backing private
//!    anonymous mappings (`MAP_PRIVATE | MAP_ANONYMOUS`) outside `self.heap`.
//!    An entire 64 MiB `PROT_NONE` glibc arena or 128 KiB pthread stack occupies
//!    one 32-byte record with zero per-page allocation until touched.
//! 2. [`PageChunks`]: sorted 256 KiB chunks holding materialized or
//!    non-anonymous [`UserPage`] records. A single insert shifts at most
//!    63 existing page records in its chunk. Whole chunks can be detached
//!    without moving individual records across chunk boundaries.
//!
//! # Invariants
//! - `AnonVmas` intervals are page-aligned, non-empty (`start < end`), sorted,
//!   strictly non-overlapping, and disjoint from `self.heap` and from every
//!   non-anonymous (`!page.anonymous`) entry in `PageChunks`.
//! - Every `UserPage` in `PageChunks` is backed (`!matches!(frame, Reserved)`).
//!   Every `anonymous == true` page in `PageChunks` has its address covered by
//!   an [`AnonVma`] with matching `permissions`, and any address inside an
//!   [`AnonVma`] absent from `PageChunks` is logically an unmapped demand-zero
//!   `Reserved` page with that VMA's `(permissions, locked, lock_onfault)`.

use super::phys;
use super::{Permissions, PhysAddr, UserError, UserFrame, UserPage, PAGE_SIZE};
use crate::mm::ext4_cache::RoSegment;
use alloc::{rc::Rc, vec::Vec};

// A metadata chunk must fit entirely inside one hardware leaf table.
// The base is naturally aligned, so a power-of-two divisor is sufficient.
const CHUNK_SHIFT: usize = 18;
pub(super) const CHUNK_SIZE: usize = 1 << CHUNK_SHIFT;
pub(super) const CHUNK_MASK: usize = !(CHUNK_SIZE - 1);
pub(super) const PAGES_PER_CHUNK: usize = CHUNK_SIZE / PAGE_SIZE;
const _: () = assert!(CHUNK_SIZE >= PAGE_SIZE && super::L0_SPAN.is_multiple_of(CHUNK_SIZE));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AnonVma {
    pub start: usize,
    pub end: usize,
    pub permissions: Permissions,
    pub locked: bool,
    pub lock_onfault: bool,
}

impl AnonVma {
    #[inline]
    pub fn page_count(&self) -> usize {
        (self.end - self.start) / PAGE_SIZE
    }

    #[inline]
    pub fn same_attrs(&self, other: &Self) -> bool {
        self.permissions == other.permissions
            && self.locked == other.locked
            && self.lock_onfault == other.lock_onfault
    }
}

pub(super) struct AnonVmas {
    vmas: Vec<AnonVma>,
    total_pages: u32,
}

impl AnonVmas {
    pub const fn new() -> Self {
        Self {
            vmas: Vec::new(),
            total_pages: 0,
        }
    }

    #[inline]
    pub fn total_pages(&self) -> usize {
        self.total_pages as usize
    }

    #[inline]
    pub fn as_slice(&self) -> &[AnonVma] {
        &self.vmas
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.vmas.is_empty()
    }

    #[inline]
    pub fn find(&self, page_va: usize) -> Option<&AnonVma> {
        let idx = self.vmas.partition_point(|v| v.end <= page_va);
        self.vmas.get(idx).filter(|v| v.start <= page_va)
    }

    #[inline]
    pub fn is_locked_at(&self, page_va: usize) -> bool {
        self.find(page_va).is_some_and(|v| v.locked)
    }

    #[inline]
    pub fn range_free(&self, start: usize, end: usize) -> bool {
        let idx = self.vmas.partition_point(|v| v.end <= start);
        self.vmas.get(idx).is_none_or(|v| v.start >= end)
    }

    /// If any VMA overlaps `[cursor, end)`, return that VMA's exclusive `end`.
    #[inline]
    pub fn next_overlap_end(&self, cursor: usize, end: usize) -> Option<usize> {
        let idx = self.vmas.partition_point(|v| v.end <= cursor);
        self.vmas.get(idx).filter(|v| v.start < end).map(|v| v.end)
    }

    /// Count virtual pages inside `[start, end)` covered by `AnonVmas`.
    pub fn covered_pages(&self, start: usize, end: usize) -> usize {
        if start >= end || self.vmas.is_empty() {
            return 0;
        }
        let mut idx = self.vmas.partition_point(|v| v.end <= start);
        let mut count = 0usize;
        while let Some(v) = self.vmas.get(idx) {
            if v.start >= end {
                break;
            }
            let lo = v.start.max(start);
            let hi = v.end.min(end);
            count += (hi - lo) / PAGE_SIZE;
            idx += 1;
        }
        count
    }

    /// Return `Some(permissions)` if `[start, end)` is 100% covered by VMAs all
    /// sharing identical permissions (for `mremap` validation).
    pub fn uniform_permissions(&self, start: usize, end: usize) -> Option<Permissions> {
        if start >= end {
            return None;
        }
        let mut idx = self.vmas.partition_point(|v| v.end <= start);
        let first = self.vmas.get(idx)?;
        if first.start > start {
            return None;
        }
        let perms = first.permissions;
        let mut cur = start;
        while cur < end {
            let v = self.vmas.get(idx)?;
            if v.start > cur || v.permissions != perms {
                return None;
            }
            cur = v.end.min(end);
            idx += 1;
        }
        Some(perms)
    }

    pub fn any_locked_in(&self, start: usize, end: usize) -> bool {
        let mut idx = self.vmas.partition_point(|v| v.end <= start);
        while let Some(v) = self.vmas.get(idx) {
            if v.start >= end {
                break;
            }
            if v.locked {
                return true;
            }
            idx += 1;
        }
        false
    }

    pub fn locked_vma_pages(&self) -> usize {
        self.vmas
            .iter()
            .filter(|v| v.locked)
            .map(AnonVma::page_count)
            .sum()
    }

    pub fn reserve_for_insert(&mut self, extra: usize) -> Result<(), UserError> {
        self.vmas
            .try_reserve(extra)
            .map_err(|_| UserError::OutOfMemory)
    }

    /// Insert a disjoint VMA, coalescing with adjacent matching neighbors.
    /// Caller must ensure `[vma.start, vma.end)` does not overlap existing VMAs.
    pub fn insert_disjoint(&mut self, vma: AnonVma) -> Result<(), UserError> {
        debug_assert!(vma.start < vma.end);
        debug_assert!(vma.start.is_multiple_of(PAGE_SIZE) && vma.end.is_multiple_of(PAGE_SIZE));
        let idx = self.vmas.partition_point(|v| v.start < vma.start);
        let merge_left =
            idx > 0 && self.vmas[idx - 1].end == vma.start && self.vmas[idx - 1].same_attrs(&vma);
        let merge_right = idx < self.vmas.len()
            && vma.end == self.vmas[idx].start
            && self.vmas[idx].same_attrs(&vma);
        let added = vma.page_count();
        match (merge_left, merge_right) {
            (true, true) => {
                let right_end = self.vmas[idx].end;
                self.vmas[idx - 1].end = right_end;
                self.vmas.remove(idx);
            }
            (true, false) => {
                self.vmas[idx - 1].end = vma.end;
            }
            (false, true) => {
                self.vmas[idx].start = vma.start;
            }
            (false, false) => {
                self.vmas
                    .try_reserve(1)
                    .map_err(|_| UserError::OutOfMemory)?;
                self.vmas.insert(idx, vma);
            }
        }
        self.total_pages += added as u32;
        Ok(())
    }

    /// Remove `[start, end)` from all overlapping VMAs (splitting if strictly
    /// interior to one VMA). Reserves before mutating so OOM is rollback-free.
    /// Returns the number of virtual pages removed.
    pub fn remove_range(&mut self, start: usize, end: usize) -> Result<usize, UserError> {
        if start >= end || self.vmas.is_empty() {
            return Ok(0);
        }
        let first = self.vmas.partition_point(|v| v.end <= start);
        if first >= self.vmas.len() || self.vmas[first].start >= end {
            return Ok(0);
        }
        // Strictly interior hole in one VMA requires splitting into two VMAs.
        if self.vmas[first].start < start && self.vmas[first].end > end {
            self.vmas
                .try_reserve(1)
                .map_err(|_| UserError::OutOfMemory)?;
            let orig = self.vmas[first];
            self.vmas[first].end = start;
            self.vmas.insert(first + 1, AnonVma { start: end, ..orig });
            let removed = (end - start) / PAGE_SIZE;
            self.total_pages -= removed as u32;
            return Ok(removed);
        }
        let mut removed = 0usize;
        let mut del_lo = first;
        let mut idx = first;
        if self.vmas[idx].start < start {
            removed += (self.vmas[idx].end - start) / PAGE_SIZE;
            self.vmas[idx].end = start;
            idx += 1;
            del_lo = idx;
        }
        while idx < self.vmas.len() && self.vmas[idx].end <= end {
            removed += self.vmas[idx].page_count();
            idx += 1;
        }
        let del_hi = idx;
        if idx < self.vmas.len() && self.vmas[idx].start < end {
            removed += (end - self.vmas[idx].start) / PAGE_SIZE;
            self.vmas[idx].start = end;
        }
        if del_lo < del_hi {
            self.vmas.drain(del_lo..del_hi);
        }
        self.total_pages -= removed as u32;
        Ok(removed)
    }

    /// Split any VMA crossing `start` or `end`, apply `f` to every VMA inside
    /// `[start, end)`, and coalesce adjacent matching neighbors.
    /// Reserves up to 2 slots before mutating so OOM leaves VMAs untouched.
    pub fn update_range(
        &mut self,
        start: usize,
        end: usize,
        mut f: impl FnMut(&mut AnonVma),
    ) -> Result<(), UserError> {
        if start >= end || self.vmas.is_empty() {
            return Ok(());
        }
        let first = self.vmas.partition_point(|v| v.end <= start);
        if first >= self.vmas.len() || self.vmas[first].start >= end {
            return Ok(());
        }
        self.vmas
            .try_reserve(2)
            .map_err(|_| UserError::OutOfMemory)?;
        let mut lo = first;
        if self.vmas[lo].start < start {
            let orig = self.vmas[lo];
            self.vmas[lo].end = start;
            self.vmas.insert(lo + 1, AnonVma { start, ..orig });
            lo += 1;
        }
        let mut idx = lo;
        while idx < self.vmas.len() && self.vmas[idx].start < end {
            if self.vmas[idx].end > end {
                let orig = self.vmas[idx];
                self.vmas[idx].end = end;
                self.vmas.insert(idx + 1, AnonVma { start: end, ..orig });
            }
            f(&mut self.vmas[idx]);
            idx += 1;
        }
        // Coalesce touched span `[lo.saturating_sub(1)..=(idx)]` including right neighbor.
        let mut c = lo.saturating_sub(1);
        let mut limit = (idx + 1).min(self.vmas.len());
        while c + 1 < limit {
            if self.vmas[c].end == self.vmas[c + 1].start
                && self.vmas[c].same_attrs(&self.vmas[c + 1])
            {
                let next_end = self.vmas[c + 1].end;
                self.vmas[c].end = next_end;
                self.vmas.remove(c + 1);
                limit -= 1;
            } else {
                c += 1;
            }
        }
        Ok(())
    }

    pub fn update_all(&mut self, mut f: impl FnMut(&mut AnonVma)) {
        for v in &mut self.vmas {
            f(v);
        }
        self.coalesce_all();
    }

    pub fn coalesce_all(&mut self) {
        let mut i = 0usize;
        while i + 1 < self.vmas.len() {
            if self.vmas[i].end == self.vmas[i + 1].start
                && self.vmas[i].same_attrs(&self.vmas[i + 1])
            {
                let next_end = self.vmas[i + 1].end;
                self.vmas[i].end = next_end;
                self.vmas.remove(i + 1);
            } else {
                i += 1;
            }
        }
    }

    /// Clone all VMAs for `fork` with `mlock` state cleared (per Linux semantics).
    pub fn clone_for_fork(&self) -> Result<Self, UserError> {
        let mut out: Vec<AnonVma> = Vec::new();
        out.try_reserve_exact(self.vmas.len())
            .map_err(|_| UserError::OutOfMemory)?;
        for &v in &self.vmas {
            let forked = AnonVma {
                locked: false,
                lock_onfault: false,
                ..v
            };
            if let Some(last) = out.last_mut() {
                if last.end == forked.start && last.same_attrs(&forked) {
                    last.end = forked.end;
                    continue;
                }
            }
            out.push(forked);
        }
        Ok(Self {
            vmas: out,
            total_pages: self.total_pages,
        })
    }
}

/// Compact O(1) VMA backing a contiguous `MAP_SHARED` RAM-file mapping outside
/// `self.pages` and `self.anon_vmas`.
///
/// Hardware PTEs are installed lazily in batches by `resolve_demand_fault` and
/// bounded by `[mapped_lo, mapped_hi)`. Cold metadata mutations (`mprotect`,
/// `mlock`, `madvise`, partial `munmap`, `MAP_FIXED` overlap) materialize the
/// overlapping VMA(s) into `self.pages` before running the standard page path.
pub(super) struct SharedFileVma {
    pub start: usize,
    pub end: usize,
    pub permissions: Permissions,
    pub mapping: crate::fs::ramfs::SharedFileMapping,
    /// Conservative `[mapped_lo, mapped_hi)` VA envelope of installed leaf PTEs
    /// (`mapped_lo >= mapped_hi` means no hardware PTE is currently installed).
    pub mapped_lo: usize,
    pub mapped_hi: usize,
}

impl SharedFileVma {
    #[inline]
    pub fn page_count(&self) -> usize {
        (self.end - self.start) / PAGE_SIZE
    }

    #[inline]
    pub fn in_eof_pages(&self) -> usize {
        self.mapping.in_eof_pages(self.page_count())
    }

    #[inline]
    pub fn in_eof_end(&self) -> usize {
        self.start + self.in_eof_pages() * PAGE_SIZE
    }

    #[inline]
    pub fn visible(&self) -> bool {
        self.permissions.read || self.permissions.write || self.permissions.execute
    }

    #[inline]
    pub fn rel_page(&self, page_va: usize) -> usize {
        (page_va - self.start) / PAGE_SIZE
    }

    #[inline]
    pub fn is_beyond_eof(&self, page_va: usize) -> bool {
        self.mapping.is_beyond_eof(self.rel_page(page_va))
    }
}

pub(super) struct SharedFileVmas {
    vmas: Vec<SharedFileVma>,
    total_pages: usize,
}

impl SharedFileVmas {
    pub const fn new() -> Self {
        Self {
            vmas: Vec::new(),
            total_pages: 0,
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.vmas.is_empty()
    }

    #[inline]
    pub fn total_pages(&self) -> usize {
        self.total_pages
    }

    #[inline]
    pub fn as_slice(&self) -> &[SharedFileVma] {
        &self.vmas
    }

    #[inline]
    pub fn find(&self, page_va: usize) -> Option<&SharedFileVma> {
        let idx = self.vmas.partition_point(|v| v.end <= page_va);
        self.vmas.get(idx).filter(|v| v.start <= page_va)
    }

    #[inline]
    pub fn find_mut(&mut self, page_va: usize) -> Option<&mut SharedFileVma> {
        let idx = self.vmas.partition_point(|v| v.end <= page_va);
        self.vmas.get_mut(idx).filter(|v| v.start <= page_va)
    }

    #[inline]
    pub fn range_free(&self, start: usize, end: usize) -> bool {
        if start >= end || self.vmas.is_empty() {
            return true;
        }
        let idx = self.vmas.partition_point(|v| v.end <= start);
        self.vmas.get(idx).is_none_or(|v| v.start >= end)
    }

    #[inline]
    pub fn next_overlap_end(&self, cursor: usize, end: usize) -> Option<usize> {
        let idx = self.vmas.partition_point(|v| v.end <= cursor);
        self.vmas.get(idx).filter(|v| v.start < end).map(|v| v.end)
    }

    pub fn covered_pages(&self, start: usize, end: usize) -> usize {
        if start >= end || self.vmas.is_empty() {
            return 0;
        }
        let mut idx = self.vmas.partition_point(|v| v.end <= start);
        let mut total = 0usize;
        while let Some(v) = self.vmas.get(idx) {
            if v.start >= end {
                break;
            }
            let lo = v.start.max(start);
            let hi = v.end.min(end);
            total += (hi - lo) / PAGE_SIZE;
            idx += 1;
        }
        total
    }

    pub fn reserve_for_insert(&mut self, extra: usize) -> Result<(), UserError> {
        self.vmas
            .try_reserve(extra)
            .map_err(|_| UserError::OutOfMemory)
    }

    pub fn insert_disjoint(&mut self, vma: SharedFileVma) -> Result<(), UserError> {
        let pages = vma.page_count();
        if pages == 0 {
            return Ok(());
        }
        self.vmas
            .try_reserve(1)
            .map_err(|_| UserError::OutOfMemory)?;
        let idx = self.vmas.partition_point(|v| v.end <= vma.start);
        debug_assert!(self.vmas.get(idx).is_none_or(|v| v.start >= vma.end));
        self.vmas.insert(idx, vma);
        self.total_pages += pages;
        Ok(())
    }

    /// Return true iff any VMA overlaps `[start, end)` without being wholly
    /// contained inside `[start, end)`.
    pub fn has_partial_overlap(&self, start: usize, end: usize) -> bool {
        let mut idx = self.vmas.partition_point(|v| v.end <= start);
        while let Some(v) = self.vmas.get(idx) {
            if v.start >= end {
                break;
            }
            if v.start < start || v.end > end {
                return true;
            }
            idx += 1;
        }
        false
    }

    /// Remove and yield every VMA overlapping `[start, end)` in ascending order.
    pub fn take_overlapping(
        &mut self,
        start: usize,
        end: usize,
    ) -> Result<Vec<SharedFileVma>, UserError> {
        let lo = self.vmas.partition_point(|v| v.end <= start);
        let mut hi = lo;
        while let Some(v) = self.vmas.get(hi) {
            if v.start >= end {
                break;
            }
            hi += 1;
        }
        let count = hi - lo;
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        out.try_reserve_exact(count)
            .map_err(|_| UserError::OutOfMemory)?;
        for v in self.vmas.drain(lo..hi) {
            self.total_pages -= v.page_count();
            out.push(v);
        }
        Ok(out)
    }

    /// Remove and return all stored shared file VMAs.
    pub fn take_all(&mut self) -> Vec<SharedFileVma> {
        self.total_pages = 0;
        core::mem::take(&mut self.vmas)
    }

    /// Clone all shared file VMAs for `fork_cow` with empty hardware-mapped
    /// envelopes (`mapped_lo = usize::MAX, mapped_hi = 0`), returning `(cloned, resident_pages)`.
    pub fn clone_for_fork(&self) -> Result<(Self, usize), UserError> {
        let mut out = Vec::new();
        out.try_reserve_exact(self.vmas.len())
            .map_err(|_| UserError::OutOfMemory)?;
        let mut resident = 0usize;
        for v in &self.vmas {
            resident += v.in_eof_pages();
            out.push(SharedFileVma {
                start: v.start,
                end: v.end,
                permissions: v.permissions,
                mapping: v.mapping.clone(),
                mapped_lo: usize::MAX,
                mapped_hi: 0,
            });
        }
        Ok((
            Self {
                vmas: out,
                total_pages: self.total_pages,
            },
            resident,
        ))
    }
}

/// Compact O(1) VMA backing an immutable read-only ELF loadable segment
/// (`.text` / `.rodata`) outside `self.pages` and `self.anon_vmas`.
///
/// Supports O(1) splitting via `seg_page_off` on partial `munmap` and
/// read-only/PROT_NONE `mprotect`; writable/lock mutations materialize only the
/// overlapping sub-range into per-page `UserFrame::Cow` records in `self.pages`.
pub(super) struct RoVma<'pool, 'storage> {
    pub start: usize,
    pub end: usize,
    /// Starting page index inside `self.segment` corresponding to `self.start`.
    pub seg_page_off: usize,
    pub permissions: Permissions,
    pub segment: Rc<RoSegment<'pool, 'storage>>,
    /// Conservative `[mapped_lo, mapped_hi)` VA envelope of installed leaf PTEs
    /// (`mapped_lo >= mapped_hi` means no hardware PTE is currently installed).
    pub mapped_lo: usize,
    pub mapped_hi: usize,
}

#[inline]
fn clamp_mapped_span(
    mapped_lo: usize,
    mapped_hi: usize,
    start: usize,
    end: usize,
) -> (usize, usize) {
    if mapped_lo < mapped_hi {
        let lo = mapped_lo.max(start);
        let hi = mapped_hi.min(end);
        if lo < hi {
            return (lo, hi);
        }
    }
    (usize::MAX, 0)
}

impl<'pool, 'storage> RoVma<'pool, 'storage> {
    #[inline]
    pub fn page_count(&self) -> usize {
        (self.end - self.start) / PAGE_SIZE
    }

    #[inline]
    pub fn visible(&self) -> bool {
        self.permissions.read || self.permissions.write || self.permissions.execute
    }

    #[inline]
    pub fn rel_page(&self, page_va: usize) -> usize {
        self.seg_page_off + (page_va - self.start) / PAGE_SIZE
    }

    #[inline]
    pub fn phys_at(&self, page_va: usize) -> PhysAddr {
        PhysAddr(self.segment.phys_addrs[self.rel_page(page_va)])
    }

    #[inline]
    pub fn phys_slice(&self) -> &[usize] {
        &self.segment.phys_addrs[self.seg_page_off..self.seg_page_off + self.page_count()]
    }

    #[inline]
    pub fn frames_slice(&self) -> &[Rc<crate::mm::owned::OwnedFrames<'pool, 'storage>>] {
        &self.segment.frames[self.seg_page_off..self.seg_page_off + self.page_count()]
    }
}

pub(super) struct RoVmas<'pool, 'storage> {
    vmas: Vec<RoVma<'pool, 'storage>>,
    total_pages: usize,
}

impl<'pool, 'storage> RoVmas<'pool, 'storage> {
    pub const fn new() -> Self {
        Self {
            vmas: Vec::new(),
            total_pages: 0,
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.vmas.is_empty()
    }

    #[inline]
    pub fn total_pages(&self) -> usize {
        self.total_pages
    }

    #[inline]
    pub fn as_slice(&self) -> &[RoVma<'pool, 'storage>] {
        &self.vmas
    }

    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [RoVma<'pool, 'storage>] {
        &mut self.vmas
    }

    #[inline]
    pub fn find(&self, page_va: usize) -> Option<&RoVma<'pool, 'storage>> {
        let idx = self.vmas.partition_point(|v| v.end <= page_va);
        self.vmas.get(idx).filter(|v| v.start <= page_va)
    }

    #[inline]
    pub fn find_mut(&mut self, page_va: usize) -> Option<&mut RoVma<'pool, 'storage>> {
        let idx = self.vmas.partition_point(|v| v.end <= page_va);
        self.vmas.get_mut(idx).filter(|v| v.start <= page_va)
    }

    #[inline]
    pub fn range_free(&self, start: usize, end: usize) -> bool {
        if start >= end || self.vmas.is_empty() {
            return true;
        }
        let idx = self.vmas.partition_point(|v| v.end <= start);
        self.vmas.get(idx).is_none_or(|v| v.start >= end)
    }

    #[inline]
    pub fn next_overlap_end(&self, cursor: usize, end: usize) -> Option<usize> {
        let idx = self.vmas.partition_point(|v| v.end <= cursor);
        self.vmas.get(idx).filter(|v| v.start < end).map(|v| v.end)
    }

    pub fn covered_pages(&self, start: usize, end: usize) -> usize {
        if start >= end || self.vmas.is_empty() {
            return 0;
        }
        let mut idx = self.vmas.partition_point(|v| v.end <= start);
        let mut total = 0usize;
        while let Some(v) = self.vmas.get(idx) {
            if v.start >= end {
                break;
            }
            let lo = v.start.max(start);
            let hi = v.end.min(end);
            total += (hi - lo) / PAGE_SIZE;
            idx += 1;
        }
        total
    }

    pub fn reserve_for_insert(&mut self, extra: usize) -> Result<(), UserError> {
        self.vmas
            .try_reserve(extra)
            .map_err(|_| UserError::OutOfMemory)
    }

    pub fn insert_disjoint(&mut self, vma: RoVma<'pool, 'storage>) -> Result<(), UserError> {
        let pages = vma.page_count();
        if pages == 0 {
            return Ok(());
        }
        self.vmas
            .try_reserve(1)
            .map_err(|_| UserError::OutOfMemory)?;
        let idx = self.vmas.partition_point(|v| v.end <= vma.start);
        debug_assert!(self.vmas.get(idx).is_none_or(|v| v.start >= vma.end));
        self.vmas.insert(idx, vma);
        self.total_pages += pages;
        Ok(())
    }

    /// Remove and yield the exact overlapping sub-slices inside `[start, end)`
    /// in ascending order, splitting edge VMAs in place via `seg_page_off`.
    ///
    /// Caller MUST have reserved at least `1` spare slot via
    /// `reserve_for_insert(1)` before calling when an interior hole split is
    /// possible; this method then performs zero heap allocations.
    pub fn remove_range(
        &mut self,
        start: usize,
        end: usize,
        mut on_removed: impl FnMut(RoVma<'pool, 'storage>),
    ) {
        if start >= end || self.vmas.is_empty() {
            return;
        }
        let mut idx = self.vmas.partition_point(|v| v.end <= start);
        while idx < self.vmas.len() && self.vmas[idx].start < end {
            let v_start = self.vmas[idx].start;
            let v_end = self.vmas[idx].end;
            if v_start >= start && v_end <= end {
                let removed = self.vmas.remove(idx);
                self.total_pages -= removed.page_count();
                on_removed(removed);
            } else if v_start < start && v_end > end {
                // Interior hole: keep left in `self.vmas[idx]`, insert right at `idx + 1`.
                let v = &mut self.vmas[idx];
                let old_lo = v.mapped_lo;
                let old_hi = v.mapped_hi;
                let perms = v.permissions;
                let base_off = v.seg_page_off;
                let left_pages = (start - v_start) / PAGE_SIZE;
                let rem_pages = (end - start) / PAGE_SIZE;
                let (l_lo, l_hi) = clamp_mapped_span(old_lo, old_hi, v_start, start);
                let (m_lo, m_hi) = clamp_mapped_span(old_lo, old_hi, start, end);
                let (r_lo, r_hi) = clamp_mapped_span(old_lo, old_hi, end, v_end);
                let removed = RoVma {
                    start,
                    end,
                    seg_page_off: base_off + left_pages,
                    permissions: perms,
                    segment: Rc::clone(&v.segment),
                    mapped_lo: m_lo,
                    mapped_hi: m_hi,
                };
                let right = RoVma {
                    start: end,
                    end: v_end,
                    seg_page_off: base_off + left_pages + rem_pages,
                    permissions: perms,
                    segment: Rc::clone(&v.segment),
                    mapped_lo: r_lo,
                    mapped_hi: r_hi,
                };
                v.end = start;
                v.mapped_lo = l_lo;
                v.mapped_hi = l_hi;
                self.vmas.insert(idx + 1, right);
                self.total_pages -= rem_pages;
                on_removed(removed);
                break;
            } else if v_start < start {
                // Trim right tail `[start, v_end)` off `self.vmas[idx]`.
                let v = &mut self.vmas[idx];
                let old_lo = v.mapped_lo;
                let old_hi = v.mapped_hi;
                let left_pages = (start - v_start) / PAGE_SIZE;
                let rem_pages = (v_end - start) / PAGE_SIZE;
                let (l_lo, l_hi) = clamp_mapped_span(old_lo, old_hi, v_start, start);
                let (m_lo, m_hi) = clamp_mapped_span(old_lo, old_hi, start, v_end);
                let removed = RoVma {
                    start,
                    end: v_end,
                    seg_page_off: v.seg_page_off + left_pages,
                    permissions: v.permissions,
                    segment: Rc::clone(&v.segment),
                    mapped_lo: m_lo,
                    mapped_hi: m_hi,
                };
                v.end = start;
                v.mapped_lo = l_lo;
                v.mapped_hi = l_hi;
                self.total_pages -= rem_pages;
                on_removed(removed);
                idx += 1;
            } else {
                // Trim left head `[v_start, end)` off `self.vmas[idx]`.
                let v = &mut self.vmas[idx];
                let old_lo = v.mapped_lo;
                let old_hi = v.mapped_hi;
                let rem_pages = (end - v_start) / PAGE_SIZE;
                let (m_lo, m_hi) = clamp_mapped_span(old_lo, old_hi, v_start, end);
                let (r_lo, r_hi) = clamp_mapped_span(old_lo, old_hi, end, v_end);
                let removed = RoVma {
                    start: v_start,
                    end,
                    seg_page_off: v.seg_page_off,
                    permissions: v.permissions,
                    segment: Rc::clone(&v.segment),
                    mapped_lo: m_lo,
                    mapped_hi: m_hi,
                };
                v.start = end;
                v.seg_page_off += rem_pages;
                v.mapped_lo = r_lo;
                v.mapped_hi = r_hi;
                self.total_pages -= rem_pages;
                on_removed(removed);
                break;
            }
        }
    }

    /// Extract only the exact sub-ranges overlapping `[start, end)`, preserving
    /// any non-overlapping prefix/suffix as compact `RoVma` entries.
    pub fn take_subrange(
        &mut self,
        start: usize,
        end: usize,
    ) -> Result<Vec<RoVma<'pool, 'storage>>, UserError> {
        let lo = self.vmas.partition_point(|v| v.end <= start);
        let mut hi = lo;
        while let Some(v) = self.vmas.get(hi) {
            if v.start >= end {
                break;
            }
            hi += 1;
        }
        let count = hi - lo;
        if count == 0 {
            return Ok(Vec::new());
        }
        self.reserve_for_insert(1)?;
        let mut out = Vec::new();
        out.try_reserve_exact(count)
            .map_err(|_| UserError::OutOfMemory)?;
        self.remove_range(start, end, |v| out.push(v));
        Ok(out)
    }

    pub fn take_all(&mut self) -> Vec<RoVma<'pool, 'storage>> {
        self.total_pages = 0;
        core::mem::take(&mut self.vmas)
    }

    /// Clone all read-only ELF VMAs for `fork_cow` with empty hardware-mapped
    /// envelopes (`mapped_lo = usize::MAX, mapped_hi = 0`), returning `(cloned, resident_pages)`.
    pub fn clone_for_fork(&self) -> Result<(Self, usize), UserError> {
        let mut out = Vec::new();
        out.try_reserve_exact(self.vmas.len())
            .map_err(|_| UserError::OutOfMemory)?;
        let mut resident = 0usize;
        for v in &self.vmas {
            resident += v.page_count();
            out.push(RoVma {
                start: v.start,
                end: v.end,
                seg_page_off: v.seg_page_off,
                permissions: v.permissions,
                segment: Rc::clone(&v.segment),
                mapped_lo: usize::MAX,
                mapped_hi: 0,
            });
        }
        Ok((
            Self {
                vmas: out,
                total_pages: self.total_pages,
            },
            resident,
        ))
    }
}

/// Lazily boxed auxiliary compact VMAs (`MAP_SHARED` RAM files + immutable
/// read-only ELF segments) plus a 1-slot recycled empty `PageChunk` vector so
/// empty `Process` table slots pay zero inline bytes while active ELF processes
/// reuse chunk buffers across LIFO `mmap`/`munmap` cycles without heap leaks.
pub(super) struct AuxVmas<'pool, 'storage> {
    pub shared: SharedFileVmas,
    pub ro: RoVmas<'pool, 'storage>,
    pub spare_chunk_vec: Vec<UserPage<'pool, 'storage>>,
}

impl<'pool, 'storage> AuxVmas<'pool, 'storage> {
    pub const fn new() -> Self {
        Self {
            shared: SharedFileVmas::new(),
            ro: RoVmas::new(),
            spare_chunk_vec: Vec::new(),
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.shared.is_empty() && self.ro.is_empty()
    }
}

pub(super) struct PageChunk<'pool, 'storage> {
    pub base: usize,
    pub pages: Vec<UserPage<'pool, 'storage>>,
}

impl<'pool, 'storage> PageChunk<'pool, 'storage> {
    #[inline]
    pub fn find_index(&self, page_va: usize) -> Result<usize, usize> {
        if self.pages.len() == PAGES_PER_CHUNK {
            return Ok((page_va >> 12) & (PAGES_PER_CHUNK - 1));
        }
        // The next forward fault usually follows the last resident page.
        // Preserve the sorted insertion point for holes and replacements.
        if let Some(last) = self.pages.last() {
            if last.address < page_va {
                return Err(self.pages.len());
            }
            if last.address == page_va {
                return Ok(self.pages.len() - 1);
            }
        }
        self.pages.binary_search_by_key(&page_va, |p| p.address)
    }

    #[inline]
    pub fn get(&self, page_va: usize) -> Option<&UserPage<'pool, 'storage>> {
        self.find_index(page_va).ok().map(|i| &self.pages[i])
    }

    #[inline]
    pub fn get_mut(&mut self, page_va: usize) -> Option<&mut UserPage<'pool, 'storage>> {
        self.find_index(page_va).ok().map(|i| &mut self.pages[i])
    }
}

pub(super) struct PageChunks<'pool, 'storage> {
    chunks: Vec<PageChunk<'pool, 'storage>>,
    /// Count of `anonymous == false` pages stored across all chunks.
    non_anon_pages: u32,
    /// Index only. Inserting or removing chunks can shift every position.
    /// Always recheck the current key before using this single-hart hint.
    recent: core::cell::Cell<u32>,
}

impl<'pool, 'storage> PageChunks<'pool, 'storage> {
    pub const fn new() -> Self {
        Self {
            chunks: Vec::new(),
            non_anon_pages: 0,
            recent: core::cell::Cell::new(0),
        }
    }

    #[inline]
    fn take_chunk_vec(
        spare: Option<&mut Vec<UserPage<'pool, 'storage>>>,
        min_cap: usize,
    ) -> Result<Vec<UserPage<'pool, 'storage>>, UserError> {
        let mut pages = spare.map_or_else(Vec::new, core::mem::take);
        if pages.capacity() < min_cap {
            pages
                .try_reserve(min_cap)
                .or_else(|_| pages.try_reserve(1))
                .map_err(|_| UserError::OutOfMemory)?;
        }
        Ok(pages)
    }

    #[inline]
    fn recycle_empty_vec(
        spare: Option<&mut Vec<UserPage<'pool, 'storage>>>,
        mut v: Vec<UserPage<'pool, 'storage>>,
    ) {
        debug_assert!(v.is_empty());
        if let Some(slot) = spare {
            if v.capacity() <= PAGES_PER_CHUNK && v.capacity() > slot.capacity() {
                v.clear();
                *slot = v;
            }
        }
    }

    #[inline]
    pub fn non_anon_pages(&self) -> usize {
        self.non_anon_pages as usize
    }

    #[inline]
    pub fn as_slice(&self) -> &[PageChunk<'pool, 'storage>] {
        &self.chunks
    }

    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [PageChunk<'pool, 'storage>] {
        &mut self.chunks
    }

    #[inline]
    pub fn chunk_index(&self, base: usize) -> Result<usize, usize> {
        let hint = self.recent.get() as usize;
        if self.chunks.get(hint).is_some_and(|c| c.base == base) {
            return Ok(hint);
        }
        let pos = self.chunks.binary_search_by_key(&base, |c| c.base);
        // On a miss the insertion point is a useful hint for the newly
        // materialized chunk. It may be out of bounds until insertion.
        self.recent.set(pos.unwrap_or_else(|i| i) as u32);
        pos
    }

    #[inline]
    pub fn get(&self, page_va: usize) -> Option<&UserPage<'pool, 'storage>> {
        let base = page_va & CHUNK_MASK;
        let ci = self.chunk_index(base).ok()?;
        self.chunks[ci].get(page_va)
    }

    #[inline]
    pub fn get_mut(&mut self, page_va: usize) -> Option<&mut UserPage<'pool, 'storage>> {
        let base = page_va & CHUNK_MASK;
        let ci = self.chunk_index(base).ok()?;
        self.chunks[ci].get_mut(page_va)
    }

    pub fn iter(&self) -> impl Iterator<Item = &UserPage<'pool, 'storage>> {
        self.chunks.iter().flat_map(|c| c.pages.iter())
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut UserPage<'pool, 'storage>> {
        self.chunks.iter_mut().flat_map(|c| c.pages.iter_mut())
    }

    /// Return true iff no chunk contains any page in `[start, end)`.
    pub fn range_free(&self, start: usize, end: usize) -> bool {
        if start >= end || self.chunks.is_empty() {
            return true;
        }
        let first_base = start & CHUNK_MASK;
        let mut ci = self.chunks.partition_point(|c| c.base < first_base);
        while let Some(chunk) = self.chunks.get(ci) {
            if chunk.base >= end {
                break;
            }
            let lo = chunk.pages.partition_point(|p| p.address < start);
            if chunk.pages.get(lo).is_some_and(|p| p.address < end) {
                return false;
            }
            ci += 1;
        }
        true
    }

    /// If any stored page overlaps `[cursor, end)`, return the exclusive end of
    /// the first conflicting run (jumping a full 256 KiB chunk in one step).
    pub fn next_overlap_end(&self, cursor: usize, end: usize) -> Option<usize> {
        if cursor >= end || self.chunks.is_empty() {
            return None;
        }
        let first_base = cursor & CHUNK_MASK;
        let mut ci = self.chunks.partition_point(|c| c.base < first_base);
        while let Some(chunk) = self.chunks.get(ci) {
            if chunk.base >= end {
                break;
            }
            if chunk.pages.len() == PAGES_PER_CHUNK {
                return Some(chunk.base + CHUNK_SIZE);
            }
            let lo = chunk.pages.partition_point(|p| p.address < cursor);
            if let Some(p) = chunk.pages.get(lo) {
                if p.address < end {
                    return Some(p.address + PAGE_SIZE);
                }
            }
            ci += 1;
        }
        None
    }

    /// Count stored pages in `[start, end)`.
    pub fn count_in_range(&self, start: usize, end: usize) -> usize {
        if start >= end || self.chunks.is_empty() {
            return 0;
        }
        let first_base = start & CHUNK_MASK;
        let mut ci = self.chunks.partition_point(|c| c.base < first_base);
        let mut total = 0usize;
        while let Some(chunk) = self.chunks.get(ci) {
            if chunk.base >= end {
                break;
            }
            if start <= chunk.base && end >= chunk.base + CHUNK_SIZE {
                total += chunk.pages.len();
            } else {
                let lo = chunk.pages.partition_point(|p| p.address < start);
                let hi = chunk.pages.partition_point(|p| p.address < end);
                total += hi - lo;
            }
            ci += 1;
        }
        total
    }

    /// Count `anonymous == false` pages in `[start, end)`.
    pub fn count_non_anon_in_range(&self, start: usize, end: usize) -> usize {
        if start >= end || self.non_anon_pages == 0 || self.chunks.is_empty() {
            return 0;
        }
        let first_base = start & CHUNK_MASK;
        let mut ci = self.chunks.partition_point(|c| c.base < first_base);
        let mut total = 0usize;
        while let Some(chunk) = self.chunks.get(ci) {
            if chunk.base >= end {
                break;
            }
            let lo = chunk.pages.partition_point(|p| p.address < start);
            let hi = chunk.pages.partition_point(|p| p.address < end);
            total += chunk.pages[lo..hi].iter().filter(|p| !p.anonymous).count();
            ci += 1;
        }
        total
    }

    pub fn for_each_in_range(
        &self,
        start: usize,
        end: usize,
        mut f: impl FnMut(&UserPage<'pool, 'storage>),
    ) {
        if start >= end || self.chunks.is_empty() {
            return;
        }
        let first_base = start & CHUNK_MASK;
        let mut ci = self.chunks.partition_point(|c| c.base < first_base);
        while let Some(chunk) = self.chunks.get(ci) {
            if chunk.base >= end {
                break;
            }
            let lo = if start <= chunk.base {
                0
            } else {
                chunk.pages.partition_point(|p| p.address < start)
            };
            let hi = if end >= chunk.base + CHUNK_SIZE {
                chunk.pages.len()
            } else {
                chunk.pages.partition_point(|p| p.address < end)
            };
            for p in &chunk.pages[lo..hi] {
                f(p);
            }
            ci += 1;
        }
    }

    pub fn try_for_each_in_range<E>(
        &self,
        start: usize,
        end: usize,
        mut f: impl FnMut(&UserPage<'pool, 'storage>) -> Result<(), E>,
    ) -> Result<(), E> {
        if start >= end || self.chunks.is_empty() {
            return Ok(());
        }
        let first_base = start & CHUNK_MASK;
        let mut ci = self.chunks.partition_point(|c| c.base < first_base);
        while let Some(chunk) = self.chunks.get(ci) {
            if chunk.base >= end {
                break;
            }
            let lo = if start <= chunk.base {
                0
            } else {
                chunk.pages.partition_point(|p| p.address < start)
            };
            let hi = if end >= chunk.base + CHUNK_SIZE {
                chunk.pages.len()
            } else {
                chunk.pages.partition_point(|p| p.address < end)
            };
            for p in &chunk.pages[lo..hi] {
                f(p)?;
            }
            ci += 1;
        }
        Ok(())
    }

    pub fn for_each_in_range_mut(
        &mut self,
        start: usize,
        end: usize,
        mut f: impl FnMut(&mut UserPage<'pool, 'storage>),
    ) {
        if start >= end || self.chunks.is_empty() {
            return;
        }
        let first_base = start & CHUNK_MASK;
        let mut ci = self.chunks.partition_point(|c| c.base < first_base);
        while let Some(chunk) = self.chunks.get_mut(ci) {
            if chunk.base >= end {
                break;
            }
            let lo = if start <= chunk.base {
                0
            } else {
                chunk.pages.partition_point(|p| p.address < start)
            };
            let hi = if end >= chunk.base + CHUNK_SIZE {
                chunk.pages.len()
            } else {
                chunk.pages.partition_point(|p| p.address < end)
            };
            for p in &mut chunk.pages[lo..hi] {
                f(p);
            }
            ci += 1;
        }
    }

    /// Reserve space for inserting `count` contiguous pages starting at `start`
    /// without mutating existing data.
    pub fn reserve_for_span(&mut self, start: usize, count: usize) -> Result<(), UserError> {
        if count == 0 {
            return Ok(());
        }
        let end = start + count * PAGE_SIZE;
        let first_base = start & CHUNK_MASK;
        let last_base = (end - 1) & CHUNK_MASK;
        let num_chunks = ((last_base - first_base) >> CHUNK_SHIFT) + 1;
        self.chunks
            .try_reserve(num_chunks)
            .map_err(|_| UserError::OutOfMemory)?;
        let mut cur = start;
        while cur < end {
            let base = cur & CHUNK_MASK;
            let chunk_end = (base + CHUNK_SIZE).min(end);
            let pages_here = (chunk_end - cur) / PAGE_SIZE;
            if let Ok(ci) = self.chunk_index(base) {
                self.chunks[ci]
                    .pages
                    .try_reserve(pages_here)
                    .map_err(|_| UserError::OutOfMemory)?;
            }
            cur = chunk_end;
        }
        Ok(())
    }

    /// Insert or replace a single materialized page.
    pub fn insert_page(
        &mut self,
        page: UserPage<'pool, 'storage>,
        spare: Option<&mut Vec<UserPage<'pool, 'storage>>>,
    ) -> Result<Option<UserPage<'pool, 'storage>>, UserError> {
        debug_assert!(!matches!(page.frame, UserFrame::Reserved));
        let va = page.address;
        let base = va & CHUNK_MASK;
        match self.chunk_index(base) {
            Ok(ci) => {
                let chunk = &mut self.chunks[ci];
                let idx = chunk.find_index(va).unwrap_or_else(|i| i);
                if chunk.pages.get(idx).is_some_and(|p| p.address == va) {
                    let old_non_anon = !chunk.pages[idx].anonymous;
                    let new_non_anon = !page.anonymous;
                    let old = core::mem::replace(&mut chunk.pages[idx], page);
                    if old_non_anon != new_non_anon {
                        if new_non_anon {
                            self.non_anon_pages += 1;
                        } else {
                            self.non_anon_pages -= 1;
                        }
                    }
                    Ok(Some(old))
                } else {
                    chunk
                        .pages
                        .try_reserve(1)
                        .map_err(|_| UserError::OutOfMemory)?;
                    let non_anon = !page.anonymous;
                    if idx == chunk.pages.len() {
                        chunk.pages.push(page);
                    } else {
                        // Shift from the end by one whole record. Each
                        // nonoverlapping typed copy preserves padding and
                        // pointer provenance; no handle is cloned or dropped.
                        let pages = &mut chunk.pages;
                        let old_len = pages.len();
                        // SAFETY: find_index gave idx < old_len, reserve
                        // above guarantees old_len + 1 slots. All sources
                        // remain live until copied, each old slot is then
                        // overwritten once. No fallible calls during the move.
                        unsafe {
                            let base = pages.as_mut_ptr();
                            for i in (idx..old_len).rev() {
                                core::ptr::copy_nonoverlapping(base.add(i), base.add(i + 1), 1);
                            }
                            base.add(idx).write(page);
                            pages.set_len(old_len + 1);
                        }
                    }
                    if non_anon {
                        self.non_anon_pages += 1;
                    }
                    Ok(None)
                }
            }
            Err(ci) => {
                self.chunks
                    .try_reserve(1)
                    .map_err(|_| UserError::OutOfMemory)?;
                let mut pages = Self::take_chunk_vec(spare, 16)?;
                let non_anon = !page.anonymous;
                pages.push(page);
                self.chunks.insert(ci, PageChunk { base, pages });
                if non_anon {
                    self.non_anon_pages += 1;
                }
                Ok(None)
            }
        }
    }

    /// Splice `count` sorted disjoint `UserPage` values (all sharing `base`,
    /// stored initialized in `src[..count]`) into chunk `base` without any
    /// temporary `Vec` allocation. On `Ok(())`, ownership of `src[..count]` has
    /// transferred into `self`; on `Err`, `src[..count]` remains untouched so
    /// caller can drop them cleanly.
    ///
    /// # Safety
    /// `src[..count]` must be initialized, strictly address-sorted, share
    /// `va & CHUNK_MASK == base`, and not duplicate existing addresses in `self`.
    pub unsafe fn insert_uninit_slice_in_chunk(
        &mut self,
        base: usize,
        src: &mut [core::mem::MaybeUninit<UserPage<'pool, 'storage>>],
        count: usize,
        spare: Option<&mut Vec<UserPage<'pool, 'storage>>>,
    ) -> Result<(), UserError> {
        if count == 0 {
            return Ok(());
        }
        let mut non_anon = 0u32;
        for item in &src[..count] {
            // SAFETY: caller guarantees `src[..count]` is initialized.
            if !unsafe { item.assume_init_ref() }.anonymous {
                non_anon += 1;
            }
        }
        // SAFETY: `count > 0` and `src[0]` is initialized.
        let first_va = unsafe { src[0].assume_init_ref() }.address;
        match self.chunk_index(base) {
            Ok(ci) => {
                let pages = &mut self.chunks[ci].pages;
                pages
                    .try_reserve(count)
                    .map_err(|_| UserError::OutOfMemory)?;
                let lo = pages.partition_point(|p| p.address < first_va);
                let old_len = pages.len();
                let tail = old_len - lo;
                // SAFETY: `pages` has spare capacity >= `count`; moving tail up
                // and copying `count` initialized entries transfers ownership.
                unsafe {
                    let dst = pages.as_mut_ptr();
                    if tail != 0 {
                        core::ptr::copy(dst.add(lo), dst.add(lo + count), tail);
                    }
                    core::ptr::copy_nonoverlapping(src.as_ptr().cast(), dst.add(lo), count);
                    pages.set_len(old_len + count);
                }
            }
            Err(ci) => {
                self.chunks
                    .try_reserve(1)
                    .map_err(|_| UserError::OutOfMemory)?;
                let cap = count.max(16);
                let mut pages = spare.map_or_else(Vec::new, core::mem::take);
                if pages.capacity() < count {
                    pages
                        .try_reserve(cap)
                        .or_else(|_| pages.try_reserve_exact(count))
                        .map_err(|_| UserError::OutOfMemory)?;
                }
                // SAFETY: `pages` has capacity >= `count` and `src[..count]` is initialized.
                unsafe {
                    core::ptr::copy_nonoverlapping(src.as_ptr().cast(), pages.as_mut_ptr(), count);
                    pages.set_len(count);
                }
                self.chunks.insert(ci, PageChunk { base, pages });
            }
        }
        self.non_anon_pages += non_anon;
        Ok(())
    }

    /// Pre-allocate all chunk headers and new chunk vectors required to commit
    /// sorted `fresh` pages infallibly after page-table updates succeed.
    pub fn prepare_insert(
        &mut self,
        fresh: &[UserPage<'pool, 'storage>],
    ) -> Result<Vec<Vec<UserPage<'pool, 'storage>>>, UserError> {
        let len = fresh.len();
        if len == 0 {
            return Ok(Vec::new());
        }
        let mut new_chunks = 0usize;
        let mut i = 0usize;
        while i < len {
            let base = fresh[i].address & CHUNK_MASK;
            let mut j = i + 1;
            while j < len && (fresh[j].address & CHUNK_MASK) == base {
                j += 1;
            }
            if let Ok(ci) = self.chunk_index(base) {
                self.chunks[ci]
                    .pages
                    .try_reserve(j - i)
                    .map_err(|_| UserError::OutOfMemory)?;
            } else {
                new_chunks += 1;
            }
            i = j;
        }
        self.chunks
            .try_reserve(new_chunks)
            .map_err(|_| UserError::OutOfMemory)?;
        let mut prealloc_vecs: Vec<Vec<UserPage<'pool, 'storage>>> = Vec::new();
        prealloc_vecs
            .try_reserve_exact(new_chunks)
            .map_err(|_| UserError::OutOfMemory)?;
        let mut i = 0usize;
        while i < len {
            let base = fresh[i].address & CHUNK_MASK;
            let mut j = i + 1;
            while j < len && (fresh[j].address & CHUNK_MASK) == base {
                j += 1;
            }
            if self.chunk_index(base).is_err() {
                let mut v = Vec::new();
                v.try_reserve_exact(j - i)
                    .map_err(|_| UserError::OutOfMemory)?;
                prealloc_vecs.push(v);
            }
            i = j;
        }
        Ok(prealloc_vecs)
    }

    /// Infallibly commit sorted disjoint `fresh` pages using vectors prepared
    /// by [`Self::prepare_insert`]. Also handles the case where a chunk was
    /// emptied and dropped between `prepare_insert` and `commit_prepared`
    /// (on `replace`) by allocating lazily only if needed.
    pub fn commit_prepared(
        &mut self,
        mut fresh: Vec<UserPage<'pool, 'storage>>,
        prealloc_vecs: Vec<Vec<UserPage<'pool, 'storage>>>,
    ) {
        let len = fresh.len();
        if len == 0 {
            return;
        }
        let mut new_iter = prealloc_vecs.into_iter();
        let src_base = fresh.as_ptr();
        let mut i = 0usize;
        while i < len {
            let base = fresh[i].address & CHUNK_MASK;
            let mut j = i + 1;
            while j < len && (fresh[j].address & CHUNK_MASK) == base {
                j += 1;
            }
            let count = j - i;
            let non_anon = fresh[i..j].iter().filter(|p| !p.anonymous).count();
            let first_va = fresh[i].address;
            match self.chunk_index(base) {
                Ok(ci) => {
                    let pages = &mut self.chunks[ci].pages;
                    let lo = pages.partition_point(|p| p.address < first_va);
                    let old_len = pages.len();
                    let tail = old_len - lo;
                    // SAFETY: pre-reserved in `prepare_insert`; moving `fresh[i..j]` once.
                    unsafe {
                        let dst = pages.as_mut_ptr();
                        if tail != 0 {
                            core::ptr::copy(dst.add(lo), dst.add(lo + count), tail);
                        }
                        core::ptr::copy_nonoverlapping(src_base.add(i), dst.add(lo), count);
                        pages.set_len(old_len + count);
                    }
                }
                Err(ci) => {
                    let mut pages = new_iter.next().unwrap_or_else(|| {
                        let mut v = Vec::new();
                        v.reserve_exact(count);
                        v
                    });
                    if pages.capacity() < count {
                        pages.reserve_exact(count - pages.len());
                    }
                    // SAFETY: `pages` has capacity >= `count`.
                    unsafe {
                        core::ptr::copy_nonoverlapping(src_base.add(i), pages.as_mut_ptr(), count);
                        pages.set_len(count);
                    }
                    self.chunks.insert(ci, PageChunk { base, pages });
                }
            }
            self.non_anon_pages += non_anon as u32;
            i = j;
        }
        // SAFETY: all `len` elements of `fresh` were moved into `self.chunks`.
        unsafe { fresh.set_len(0) };
    }

    /// Insert sorted disjoint `fresh` pages across one or more 256 KiB chunks.
    pub fn insert_sorted_pages(
        &mut self,
        fresh: Vec<UserPage<'pool, 'storage>>,
    ) -> Result<(), UserError> {
        let prep = self.prepare_insert(&fresh)?;
        self.commit_prepared(fresh, prep);
        Ok(())
    }

    /// Remove a pre-located range `lo..hi` inside a single chunk `ci`,
    /// recycling the chunk's `Vec` into `spare` if emptied.
    pub fn remove_chunk_slice(
        &mut self,
        ci: usize,
        lo: usize,
        hi: usize,
        spare: Option<&mut Vec<UserPage<'pool, 'storage>>>,
        mut on_removed: impl FnMut(UserPage<'pool, 'storage>),
    ) {
        let removed = hi - lo;
        if removed == 0 {
            return;
        }
        let pages = &mut self.chunks[ci].pages;
        let old_len = pages.len();
        if lo == 0 && hi == old_len {
            let mut empty_vec = core::mem::take(pages);
            for p in empty_vec.drain(..) {
                if !p.anonymous {
                    self.non_anon_pages -= 1;
                }
                on_removed(p);
            }
            self.chunks.remove(ci);
            Self::recycle_empty_vec(spare, empty_vec);
            return;
        }
        let tail_elems = old_len - hi;
        // SAFETY: `lo < hi <= old_len`; every element in `lo..hi` is read out
        // once, tail `hi..old_len` is shifted down to `lo`, and `set_len`
        // commits the shorter length before dropping anything.
        unsafe {
            let base_ptr = pages.as_mut_ptr();
            for i in lo..hi {
                let page = core::ptr::read(base_ptr.add(i));
                if !page.anonymous {
                    self.non_anon_pages -= 1;
                }
                on_removed(page);
            }
            if tail_elems != 0 {
                let elem_size = core::mem::size_of::<UserPage<'pool, 'storage>>();
                let gap_bytes = removed * elem_size;
                let dst = base_ptr.add(lo).cast::<u8>();
                let src = base_ptr.add(hi).cast::<u8>();
                let bytes = tail_elems * elem_size;
                if elem_size >= 32
                    && elem_size.is_multiple_of(8)
                    && gap_bytes >= 32
                    && (dst as usize).is_multiple_of(8)
                {
                    phys::fast_shift_left_aligned(dst, src, bytes);
                } else {
                    core::ptr::copy(base_ptr.add(hi), base_ptr.add(lo), tail_elems);
                }
            }
            pages.set_len(old_len - removed);
        }
    }

    /// Remove all stored pages in `[start, end)`, dropping whole 256 KiB chunks
    /// in O(1) and shifting at most 64 entries on partial chunk edges.
    pub fn remove_range(
        &mut self,
        start: usize,
        end: usize,
        mut spare: Option<&mut Vec<UserPage<'pool, 'storage>>>,
        mut on_removed: impl FnMut(UserPage<'pool, 'storage>),
    ) {
        if start >= end || self.chunks.is_empty() {
            return;
        }
        let first_base = start & CHUNK_MASK;
        let mut ci = self.chunks.partition_point(|c| c.base < first_base);
        let mut drop_lo: Option<usize> = None;
        let mut drop_hi = 0usize;
        while ci < self.chunks.len() {
            let chunk_base = self.chunks[ci].base;
            if chunk_base >= end {
                break;
            }
            if start <= chunk_base && end >= chunk_base + CHUNK_SIZE {
                // Whole 256 KiB chunk removal: zero `UserPage` memmove!
                let mut pages = core::mem::take(&mut self.chunks[ci].pages);
                for p in pages.drain(..) {
                    if !p.anonymous {
                        self.non_anon_pages -= 1;
                    }
                    on_removed(p);
                }
                Self::recycle_empty_vec(spare.as_deref_mut(), pages);
                if drop_lo.is_none() {
                    drop_lo = Some(ci);
                }
                drop_hi = ci + 1;
                ci += 1;
                continue;
            }
            let pages = &mut self.chunks[ci].pages;
            let lo = pages.partition_point(|p| p.address < start);
            let hi = pages.partition_point(|p| p.address < end);
            let removed = hi - lo;
            if removed != 0 {
                let old_len = pages.len();
                let tail_elems = old_len - hi;
                // SAFETY: `lo < hi <= old_len`; every element in `lo..hi` is read
                // out once, tail `hi..old_len` is moved to `lo`, and `set_len`
                // commits the shorter length before dropping anything.
                unsafe {
                    let base_ptr = pages.as_mut_ptr();
                    for i in lo..hi {
                        let page = core::ptr::read(base_ptr.add(i));
                        if !page.anonymous {
                            self.non_anon_pages -= 1;
                        }
                        on_removed(page);
                    }
                    if tail_elems != 0 {
                        let elem_size = core::mem::size_of::<UserPage<'pool, 'storage>>();
                        let gap_bytes = removed * elem_size;
                        let dst = base_ptr.add(lo).cast::<u8>();
                        let src = base_ptr.add(hi).cast::<u8>();
                        let bytes = tail_elems * elem_size;
                        if elem_size >= 32
                            && elem_size.is_multiple_of(8)
                            && gap_bytes >= 32
                            && (dst as usize).is_multiple_of(8)
                        {
                            phys::fast_shift_left_aligned(dst, src, bytes);
                        } else {
                            core::ptr::copy(base_ptr.add(hi), base_ptr.add(lo), tail_elems);
                        }
                    }
                    pages.set_len(old_len - removed);
                }
                if pages.is_empty() {
                    let empty_vec = core::mem::take(pages);
                    Self::recycle_empty_vec(spare.as_deref_mut(), empty_vec);
                    // Remove empty partial chunk immediately if outside contiguous drop span.
                    if drop_lo.is_none() {
                        drop_lo = Some(ci);
                        drop_hi = ci + 1;
                    } else if drop_hi == ci {
                        drop_hi = ci + 1;
                    } else {
                        self.chunks.remove(ci);
                        continue;
                    }
                }
            }
            ci += 1;
        }
        if let Some(dlo) = drop_lo {
            self.chunks.drain(dlo..drop_hi);
        }
    }

    /// Remove stored pages in `[start, end)` matching `pred`, invoking
    /// `on_removed` for each removed page and pruning emptied chunks.
    pub fn remove_matching_in_range(
        &mut self,
        start: usize,
        end: usize,
        mut spare: Option<&mut Vec<UserPage<'pool, 'storage>>>,
        mut pred: impl FnMut(&UserPage<'pool, 'storage>) -> bool,
        mut on_removed: impl FnMut(UserPage<'pool, 'storage>),
    ) {
        if start >= end || self.chunks.is_empty() {
            return;
        }
        let first_base = start & CHUNK_MASK;
        let mut ci = self.chunks.partition_point(|c| c.base < first_base);
        while ci < self.chunks.len() {
            let chunk_base = self.chunks[ci].base;
            if chunk_base >= end {
                break;
            }
            let pages = &mut self.chunks[ci].pages;
            let lo = if start <= chunk_base {
                0
            } else {
                pages.partition_point(|p| p.address < start)
            };
            let hi = if end >= chunk_base + CHUNK_SIZE {
                pages.len()
            } else {
                pages.partition_point(|p| p.address < end)
            };
            if lo < hi {
                let old_len = pages.len();
                let mut write = lo;
                let mut removed = 0usize;
                // SAFETY: `lo..hi <= old_len`. Matching elements are read out once
                // and passed to `on_removed`; surviving elements are compacted
                // left in order, followed by the untouched tail `hi..old_len`.
                unsafe {
                    let ptr = pages.as_mut_ptr();
                    for read in lo..hi {
                        if pred(&*ptr.add(read)) {
                            let page = core::ptr::read(ptr.add(read));
                            if !page.anonymous {
                                self.non_anon_pages -= 1;
                            }
                            on_removed(page);
                            removed += 1;
                        } else {
                            if write != read {
                                core::ptr::copy_nonoverlapping(ptr.add(read), ptr.add(write), 1);
                            }
                            write += 1;
                        }
                    }
                    if removed != 0 {
                        let tail = old_len - hi;
                        if tail != 0 {
                            core::ptr::copy(ptr.add(hi), ptr.add(write), tail);
                        }
                        pages.set_len(old_len - removed);
                    }
                }
            }
            if self.chunks[ci].pages.is_empty() {
                let removed_chunk = self.chunks.remove(ci);
                Self::recycle_empty_vec(spare.as_deref_mut(), removed_chunk.pages);
            } else {
                ci += 1;
            }
        }
    }

    pub fn push_chunk(
        &mut self,
        base: usize,
        pages: Vec<UserPage<'pool, 'storage>>,
    ) -> Result<(), UserError> {
        if pages.is_empty() {
            return Ok(());
        }
        self.chunks
            .try_reserve(1)
            .map_err(|_| UserError::OutOfMemory)?;
        let non_anon = pages.iter().filter(|p| !p.anonymous).count();
        self.non_anon_pages += non_anon as u32;
        self.chunks.push(PageChunk { base, pages });
        Ok(())
    }

    pub fn reserve_chunks_exact(&mut self, count: usize) -> Result<(), UserError> {
        self.chunks
            .try_reserve_exact(count)
            .map_err(|_| UserError::OutOfMemory)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_hint_rechecks_shifted_and_removed_entries() {
        let mut index = PageChunks::new();
        for base in [0, CHUNK_SIZE, 2 * CHUNK_SIZE] {
            index.chunks.push(PageChunk {
                base,
                pages: Vec::new(),
            });
        }
        assert_eq!(index.chunk_index(CHUNK_SIZE), Ok(1));
        index.chunks.remove(0);
        assert_eq!(index.chunk_index(CHUNK_SIZE), Ok(0));
        assert_eq!(index.chunk_index(2 * CHUNK_SIZE), Ok(1));
        index.chunks.pop();
        assert_eq!(index.chunk_index(2 * CHUNK_SIZE), Err(1));
        assert_eq!(index.chunk_index(0), Err(0));
        assert_eq!(index.chunk_index(CHUNK_SIZE), Ok(0));
    }

    fn rw() -> Permissions {
        Permissions {
            user: true,
            ..Permissions::RW
        }
    }

    fn ro() -> Permissions {
        Permissions {
            user: true,
            write: false,
            ..Permissions::RW
        }
    }

    #[test]
    fn anon_vmas_coalesce_split_update_and_remove() {
        let mut vmas = AnonVmas::new();
        let base = 0x3000_0000usize;
        vmas.insert_disjoint(AnonVma {
            start: base,
            end: base + 16 * PAGE_SIZE,
            permissions: rw(),
            locked: false,
            lock_onfault: false,
        })
        .unwrap();
        // Adjacent right coalesces.
        vmas.insert_disjoint(AnonVma {
            start: base + 16 * PAGE_SIZE,
            end: base + 32 * PAGE_SIZE,
            permissions: rw(),
            locked: false,
            lock_onfault: false,
        })
        .unwrap();
        assert_eq!(vmas.as_slice().len(), 1);
        assert_eq!(vmas.total_pages(), 32);

        // Interior mprotect splits into 3 VMAs.
        vmas.update_range(base + 4 * PAGE_SIZE, base + 12 * PAGE_SIZE, |v| {
            v.permissions = ro();
        })
        .unwrap();
        assert_eq!(vmas.as_slice().len(), 3);
        assert_eq!(vmas.find(base + 4 * PAGE_SIZE).unwrap().permissions, ro());
        assert_eq!(vmas.total_pages(), 32);

        // Restoring RW coalesces back into 1 VMA.
        vmas.update_range(base + 4 * PAGE_SIZE, base + 12 * PAGE_SIZE, |v| {
            v.permissions = rw();
        })
        .unwrap();
        assert_eq!(vmas.as_slice().len(), 1);

        // Interior hole punch splits into 2 VMAs.
        let removed = vmas
            .remove_range(base + 8 * PAGE_SIZE, base + 16 * PAGE_SIZE)
            .unwrap();
        assert_eq!(removed, 8);
        assert_eq!(vmas.as_slice().len(), 2);
        assert_eq!(vmas.total_pages(), 24);
        assert!(vmas.range_free(base + 8 * PAGE_SIZE, base + 16 * PAGE_SIZE));
        assert_eq!(
            vmas.next_overlap_end(base, base + 32 * PAGE_SIZE),
            Some(base + 8 * PAGE_SIZE)
        );
    }
}
