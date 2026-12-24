//! Bounded in-memory nodes for an eventual writable mount adapter.
//!
//! File-byte behavior is adapted from ArceOS axfs_ramfs 0.1.2 file.rs,
//! axfs_crates 2841e2dd7ef131cc98d465863f7b3badeb72907e, authored by
//! Yuekai Jia. We use its Apache-2.0 license option (docs/licenses).
//! Gensokyo changes: checked offsets, fallible allocation, explicit quota
//! ownership, stable inode metadata and typed unlink operations. The original
//! package is retained unchanged in vendor for provenance and comparison.
//!
//! Rc/Cell/RefCell deliberately make these objects !Send/!Sync. The kernel
//! caller owns the mount on the sole hart with SIE=0 and no live user borrow.
//! Spin locks alone would not make the global heap IRQ-safe. No unsafe user
//! reference, disk IO, persistence or Linux mount syscall is provided here.

use super::metadata::{Metadata, Timestamp};
use crate::mm::{
    owned::OwnedFrames,
    phys,
    shared::{PageSource, PageView, SharedPage},
    FRAME_SIZE,
};
use alloc::{
    rc::{Rc, Weak},
    vec::Vec,
};
use core::{
    cell::{Cell, RefCell},
    ptr::NonNull,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    NameTooLong,
    NotFound,
    NotDirectory,
    IsDirectory,
    Exists,
    NotEmpty,
    NoMemory,
    NoSpace,
    TooLarge,
    ForeignNode,
    Busy,
    Overflow,
    Permission,
}
pub type Result<T> = core::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    Symlink,
    Fifo,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Includes unlinked nodes kept alive by handles, and the root.
    pub nodes: usize,
    /// Allocated payload frame bytes, rounded up independently per file.
    /// Metadata/alignment overhead is additionally checked by final heap audit.
    pub data_capacity: usize,
    pub file_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            nodes: 64,
            data_capacity: 512 * 1024,
            file_bytes: 128 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    pub nodes: usize,
    pub data_capacity: usize,
}

struct Quota {
    limits: Limits,
    nodes: Cell<usize>,
    bytes: Cell<usize>,
    next_inode: Cell<u64>,
    now: Cell<Timestamp>,
    /// Anonymous device ID published by the owning `MemoryVolume` (`0` = unset).
    device: Cell<u64>,
    source: PageSource,
}

enum FilePageBacking {
    /// Direct-mapped exclusive physical frame (zero `Rc` heap allocation).
    Exclusive(OwnedFrames<'static, 'static>),
    /// Refcounted physical frame shared read-only with user `read()` COW buffers.
    /// Any write, zero-clear, or `MAP_SHARED` promotion breaks COW first.
    Cow(Rc<OwnedFrames<'static, 'static>>),
    /// Lazily promoted shared page backing (used for `mmap` leases or `PageSource::Heap`).
    Shared(Rc<SharedPage>),
    /// Transient sentinel used only inside in-place backing transitions.
    Empty,
}

fn allocate_page_unzeroed(source: PageSource) -> Option<(NonNull<u8>, FilePageBacking)> {
    if matches!(source, PageSource::Frames(..)) {
        let (ptr, frame) = source.allocate_exclusive_unzeroed()?;
        Some((ptr, FilePageBacking::Exclusive(frame)))
    } else {
        let shared = source.allocate()?;
        Some((shared.raw_ptr(), FilePageBacking::Shared(shared)))
    }
}

/// Ensure a single backing page is uniquely owned (never `Cow`). If `strong_count == 1`,
/// unwraps back to `Exclusive` with zero copy; if shared (`strong_count > 1`), allocates
/// a fresh frame and copies all `FRAME_SIZE` bytes so active user COW readers remain
/// strictly isolated.
fn break_cow_page(
    source: PageSource,
    ptr: &mut NonNull<u8>,
    backing: &mut FilePageBacking,
) -> Result<()> {
    let FilePageBacking::Cow(rc) = backing else {
        return Ok(());
    };
    if Rc::strong_count(rc) == 1 {
        let old = core::mem::replace(backing, FilePageBacking::Empty);
        let FilePageBacking::Cow(rc) = old else {
            unreachable!("checked Cow");
        };
        let frame = Rc::into_inner(rc).expect("unique cow rc");
        *backing = FilePageBacking::Exclusive(frame);
        return Ok(());
    }
    let (new_ptr, new_backing) = allocate_page_unzeroed(source).ok_or(Error::NoMemory)?;
    // SAFETY: old `ptr` is live via `rc`, `new_ptr` is a distinct newly allocated
    // exclusive `FRAME_SIZE` RAM page on the sole hart with SIE=0.
    unsafe { phys::fast_copy_nonoverlapping(ptr.as_ptr(), new_ptr.as_ptr(), FRAME_SIZE) };
    *ptr = new_ptr;
    *backing = new_backing;
    Ok(())
}

fn promote_backing_shared(
    source: PageSource,
    ptr: &mut NonNull<u8>,
    backing: &mut FilePageBacking,
) -> Result<Rc<SharedPage>> {
    if matches!(backing, FilePageBacking::Cow(_)) {
        break_cow_page(source, ptr, backing)?;
    }
    if let FilePageBacking::Shared(rc) = backing {
        return Ok(Rc::clone(rc));
    }
    let mut slot = Rc::<SharedPage>::try_new_uninit().map_err(|_| Error::NoMemory)?;
    let old = core::mem::replace(backing, FilePageBacking::Empty);
    let FilePageBacking::Exclusive(frame) = old else {
        unreachable!("checked Exclusive backing");
    };
    Rc::get_mut(&mut slot)
        .expect("unique uninit rc")
        .write(SharedPage::from_frame(*ptr, frame));
    // SAFETY: `slot` was just initialized with `SharedPage::from_frame`.
    let rc = unsafe { slot.assume_init() };
    *backing = FilePageBacking::Shared(Rc::clone(&rc));
    Ok(rc)
}

enum Contents {
    File(FileData),
    Directory(DirContents),
    Symlink(Vec<u8>),
    Fifo,
}
/// Backing page storage for a regular RAM file.
///
/// Small files (`<= 4 KiB`: `Empty` or `Inline1`) store their page pointer and
/// ownership backing inline with zero `Vec` heap allocation/deallocation
/// (eliminating 2 allocs + 2 deallocs per `lat_fs 1k/4k` file), while larger
/// files promote to split `ptrs`/`backing` `Vec`s (`idx << 3` dense L1 layout
/// directly readable from the express trap-entry assembly fast path).
#[derive(Default)]
enum FilePages {
    #[default]
    Empty,
    Inline1 {
        ptr: NonNull<u8>,
        backing: FilePageBacking,
    },
    Multi {
        ptrs: Vec<NonNull<u8>>,
        backing: Vec<FilePageBacking>,
    },
}

const _: () = assert!(core::mem::size_of::<FilePages>() <= 56);

/// Invariant: every byte in `[0, length)` is initialized (written or zeroed),
/// and `length <= capacity()`.
#[derive(Default)]
struct FileData {
    pages: FilePages,
    length: usize,
    /// Conservative flag set whenever any page in `pages` is `FilePageBacking::Cow`.
    /// Gates COW-break checks on mutating paths and forces pure-asm writes to fall
    /// back to Rust `express_write_at`.
    has_cow_pages: bool,
}
impl FileData {
    #[inline(always)]
    fn len(&self) -> usize {
        self.length
    }
    #[inline(always)]
    fn page_count(&self) -> usize {
        match &self.pages {
            FilePages::Empty => 0,
            FilePages::Inline1 { .. } => 1,
            FilePages::Multi { ptrs, .. } => ptrs.len(),
        }
    }
    #[inline(always)]
    fn capacity(&self) -> usize {
        self.page_count() * FRAME_SIZE
    }
    #[inline(always)]
    fn ptrs_slice(&self) -> &[NonNull<u8>] {
        match &self.pages {
            FilePages::Empty => &[],
            FilePages::Inline1 { ptr, .. } => core::slice::from_ref(ptr),
            FilePages::Multi { ptrs, .. } => ptrs.as_slice(),
        }
    }
    #[inline(always)]
    fn backing_slice(&self) -> &[FilePageBacking] {
        match &self.pages {
            FilePages::Empty => &[],
            FilePages::Inline1 { backing, .. } => core::slice::from_ref(backing),
            FilePages::Multi { backing, .. } => backing.as_slice(),
        }
    }
    #[inline(always)]
    fn ptr_at(&self, index: usize) -> NonNull<u8> {
        match &self.pages {
            FilePages::Inline1 { ptr, .. } => {
                assert_eq!(index, 0);
                *ptr
            }
            FilePages::Multi { ptrs, .. } => ptrs[index],
            FilePages::Empty => panic!("page index out of bounds on empty file"),
        }
    }
    /// # Safety
    /// Caller must ensure `index < self.page_count()`.
    #[inline(always)]
    unsafe fn ptr_at_unchecked(&self, index: usize) -> NonNull<u8> {
        match &self.pages {
            FilePages::Inline1 { ptr, .. } => *ptr,
            FilePages::Multi { ptrs, .. } => unsafe { *ptrs.get_unchecked(index) },
            FilePages::Empty => unsafe { core::hint::unreachable_unchecked() },
        }
    }
    /// Ensure `self.pages` is `Multi` with room for at least `additional` new
    /// pages, leaving existing contents untouched on allocation failure.
    fn ensure_multi_for(
        &mut self,
        additional: usize,
    ) -> Result<(&mut Vec<NonNull<u8>>, &mut Vec<FilePageBacking>)> {
        if !matches!(self.pages, FilePages::Multi { .. }) {
            let cur = self.page_count();
            let want = cur.checked_add(additional).ok_or(Error::Overflow)?;
            let mut ptrs = Vec::new();
            let mut backing = Vec::new();
            ptrs.try_reserve(want).map_err(|_| Error::NoMemory)?;
            backing.try_reserve(want).map_err(|_| Error::NoMemory)?;
            let old = core::mem::replace(&mut self.pages, FilePages::Empty);
            if let FilePages::Inline1 { ptr, backing: b } = old {
                ptrs.push(ptr);
                backing.push(b);
            }
            self.pages = FilePages::Multi { ptrs, backing };
        }
        let FilePages::Multi { ptrs, backing } = &mut self.pages else {
            unreachable!("just promoted to Multi");
        };
        Ok((ptrs, backing))
    }
    fn break_cow_range(&mut self, source: PageSource, start: usize, end: usize) -> Result<()> {
        if !self.has_cow_pages || start >= end {
            return Ok(());
        }
        let n_pages = self.page_count();
        let hi = end.min(n_pages);
        if start >= hi {
            return Ok(());
        }
        match &mut self.pages {
            FilePages::Empty => {}
            FilePages::Inline1 { ptr, backing } => {
                break_cow_page(source, ptr, backing)?;
                self.has_cow_pages = false;
            }
            FilePages::Multi { ptrs, backing } => {
                for idx in start..hi {
                    if matches!(backing[idx], FilePageBacking::Cow(_)) {
                        break_cow_page(source, &mut ptrs[idx], &mut backing[idx])?;
                    }
                }
                if start == 0 && hi == n_pages {
                    self.has_cow_pages = false;
                }
            }
        }
        Ok(())
    }
    fn promote_shared_range(&mut self, source: PageSource, start: usize, end: usize) -> Result<()> {
        if start >= end {
            return Ok(());
        }
        match &mut self.pages {
            FilePages::Empty => Ok(()),
            FilePages::Inline1 { ptr, backing } => {
                debug_assert!(start == 0 && end == 1);
                promote_backing_shared(source, ptr, backing)?;
                self.has_cow_pages = false;
                Ok(())
            }
            FilePages::Multi { ptrs, backing } => {
                for idx in start..end {
                    promote_backing_shared(source, &mut ptrs[idx], &mut backing[idx])?;
                }
                Ok(())
            }
        }
    }
    fn truncate_pages(&mut self, pages: usize) {
        match &mut self.pages {
            FilePages::Empty => {}
            FilePages::Inline1 { .. } => {
                if pages == 0 {
                    self.pages = FilePages::Empty;
                    self.has_cow_pages = false;
                }
            }
            FilePages::Multi { ptrs, backing } => {
                ptrs.truncate(pages);
                backing.truncate(pages);
                if pages == 0 {
                    self.pages = FilePages::Empty;
                    self.has_cow_pages = false;
                }
            }
        }
    }
    #[inline(always)]
    fn page_view(&self, index: usize) -> PageView {
        // SAFETY: `ptr_at(index)` is a live, sole-hart-owned `FRAME_SIZE` page.
        unsafe { PageView::new(self.ptr_at(index)) }
    }
    #[inline(always)]
    fn read_page(&self, index: usize, offset: usize, out: &mut [u8]) {
        assert!(offset <= FRAME_SIZE && out.len() <= FRAME_SIZE - offset);
        let ptr = self.ptr_at(index).as_ptr();
        // SAFETY: live page backing, checked bounds, disjoint output slice.
        unsafe { phys::fast_copy_nonoverlapping(ptr.add(offset), out.as_mut_ptr(), out.len()) };
    }
    #[inline(always)]
    fn write_page(&self, index: usize, offset: usize, input: &[u8]) {
        assert!(offset <= FRAME_SIZE && input.len() <= FRAME_SIZE - offset);
        let ptr = self.ptr_at(index).as_ptr();
        // SAFETY: live page backing, checked bounds, disjoint input slice.
        unsafe { phys::fast_copy_nonoverlapping(input.as_ptr(), ptr.add(offset), input.len()) };
    }
    #[inline(always)]
    fn zero_page(&self, index: usize, offset: usize, len: usize) {
        assert!(offset <= FRAME_SIZE && len <= FRAME_SIZE - offset);
        let ptr = self.ptr_at(index).as_ptr();
        // SAFETY: live page backing, checked bounds, exclusive sole-hart access.
        unsafe { phys::fast_zero_bytes(ptr.add(offset), len) };
    }
    fn read(&self, start: usize, out: &mut [u8]) {
        let mut done = 0;
        while done < out.len() {
            let at = start + done;
            let n = (FRAME_SIZE - at % FRAME_SIZE).min(out.len() - done);
            self.read_page(at / FRAME_SIZE, at % FRAME_SIZE, &mut out[done..done + n]);
            done += n;
        }
    }
    fn write(&self, start: usize, input: &[u8]) {
        let mut done = 0;
        while done < input.len() {
            let at = start + done;
            let n = (FRAME_SIZE - at % FRAME_SIZE).min(input.len() - done);
            self.write_page(at / FRAME_SIZE, at % FRAME_SIZE, &input[done..done + n]);
            done += n;
        }
    }
    fn clear(&self, mut start: usize, end: usize) {
        while start < end {
            let offset = start % FRAME_SIZE;
            let n = (FRAME_SIZE - offset).min(end - start);
            self.zero_page(start / FRAME_SIZE, offset, n);
            start += n;
        }
    }
}

// One guard per mmap operation, cloned without allocation for pages/fork.
// Keeping the inode alive also keeps its quota and canonical data charged.
struct MappingLease(Handle);
impl Drop for MappingLease {
    fn drop(&mut self) {
        self.0 .0.mappings.set(
            self.0
                 .0
                .mappings
                .get()
                .checked_sub(1)
                .expect("mapping lease"),
        );
    }
}
#[derive(Clone)]
pub struct SharedFilePage {
    page: Option<Rc<SharedPage>>,
    _lease: Rc<MappingLease>,
    pub writable: bool,
}
impl SharedFilePage {
    pub fn beyond_eof(&self) -> bool {
        self.page.is_none()
    }
    /// # Safety
    /// Keep the mapping lease alive and invalidate old hardware leaves before dropping it.
    /// EOF reservations have no leaf and return zero only as an unused marker.
    pub unsafe fn identity_address(&self) -> crate::mm::PhysAddr {
        self.page
            .as_ref()
            .map_or(crate::mm::PhysAddr(0), |p| unsafe { p.identity_address() })
    }
}

/// Compact O(1) lease backing a contiguous `MAP_SHARED` RAM-file mapping.
///
/// Holding `lease` keeps `Node::mappings >= 1` for the entire lifetime of the
/// mapping, so `FileData::length` and the backing page table `[..visible_pages]`
/// stay strictly frozen (all resize/truncate/capacity changes return `EBUSY`).
/// Per-page `SharedPage` promotion is deferred until a cold path (`page_at` or
/// `slice_pages`) requests individual `SharedFilePage` handles.
#[derive(Clone)]
pub struct SharedFileMapping {
    lease: Rc<MappingLease>,
    first_page: usize,
    visible_pages: usize,
    pub writable: bool,
}

impl SharedFileMapping {
    /// Count how many pages in a `mapped_pages`-page mapping lie within EOF.
    #[inline]
    pub fn in_eof_pages(&self, mapped_pages: usize) -> usize {
        self.visible_pages
            .saturating_sub(self.first_page)
            .min(mapped_pages)
    }

    /// Return true iff relative page index `rel_page` lies wholly past EOF.
    #[inline]
    pub fn is_beyond_eof(&self, rel_page: usize) -> bool {
        self.first_page
            .checked_add(rel_page)
            .is_none_or(|idx| idx >= self.visible_pages)
    }

    /// Translate relative page index `rel_page` to its canonical physical RAM
    /// address without promoting or cloning any `Rc<SharedPage>`.
    ///
    /// # Safety
    /// Caller must keep `self` alive while any hardware PTE references the
    /// returned address and invalidate TLB entries before dropping `self`.
    #[inline]
    pub unsafe fn page_identity_address(&self, rel_page: usize) -> Option<crate::mm::PhysAddr> {
        let idx = self.first_page.checked_add(rel_page)?;
        if idx >= self.visible_pages {
            return None;
        }
        let contents = self.lease.0 .0.contents.borrow();
        let Contents::File(data) = &*contents else {
            return None;
        };
        let ptr = data.ptrs_slice().get(idx)?;
        Some(phys::virt_to_phys(ptr.as_ptr() as usize))
    }

    /// Fill `out` with canonical physical RAM addresses for contiguous in-EOF
    /// pages starting at `rel_start` in a single `RefCell` borrow, returning
    /// the number of addresses written (`<= out.len()`).
    ///
    /// # Safety
    /// Same lifetime / TLB-invalidation contract as [`Self::page_identity_address`].
    #[inline]
    pub unsafe fn fill_identity_addresses(
        &self,
        rel_start: usize,
        out: &mut [crate::mm::PhysAddr],
    ) -> usize {
        let Some(start) = self.first_page.checked_add(rel_start) else {
            return 0;
        };
        if start >= self.visible_pages || out.is_empty() {
            return 0;
        }
        let count = (self.visible_pages - start).min(out.len());
        let contents = self.lease.0 .0.contents.borrow();
        let Contents::File(data) = &*contents else {
            return 0;
        };
        let ptrs = data.ptrs_slice();
        let count = count.min(ptrs.len().saturating_sub(start));
        for (dst, ptr) in out[..count].iter_mut().zip(&ptrs[start..start + count]) {
            *dst = phys::virt_to_phys(ptr.as_ptr() as usize);
        }
        count
    }

    /// Borrow the canonical direct-mapped page pointers for up to `max_count`
    /// contiguous in-EOF pages starting at `rel_start` in a single `RefCell`
    /// borrow and pass them to `f`, returning the number of pages yielded.
    ///
    /// # Safety
    /// Same lifetime / TLB-invalidation contract as [`Self::page_identity_address`].
    #[inline]
    pub unsafe fn with_in_eof_ptrs(
        &self,
        rel_start: usize,
        max_count: usize,
        f: impl FnOnce(&[NonNull<u8>]),
    ) -> usize {
        let Some(start) = self.first_page.checked_add(rel_start) else {
            return 0;
        };
        if start >= self.visible_pages || max_count == 0 {
            return 0;
        }
        let count = (self.visible_pages - start).min(max_count);
        let contents = self.lease.0 .0.contents.borrow();
        let Contents::File(data) = &*contents else {
            return 0;
        };
        let ptrs = data.ptrs_slice();
        let count = count.min(ptrs.len().saturating_sub(start));
        f(&ptrs[start..start + count]);
        count
    }

    /// Promote (if needed) and return a standalone [`SharedFilePage`] for one
    /// relative page index (e.g. shared futex backing lease).
    pub fn page_at(&self, rel_page: usize) -> Option<SharedFilePage> {
        let idx = self.first_page.checked_add(rel_page)?;
        if idx >= self.visible_pages {
            return Some(SharedFilePage {
                page: None,
                _lease: self.lease.clone(),
                writable: self.writable,
            });
        }
        let mut contents = self.lease.0 .0.contents.try_borrow_mut().ok()?;
        let Contents::File(data) = &mut *contents else {
            return None;
        };
        data.promote_shared_range(self.lease.0 .0.quota.source, idx, idx + 1)
            .ok()?;
        let page = match data.backing_slice().get(idx)? {
            FilePageBacking::Shared(rc) => Some(Rc::clone(rc)),
            _ => return None,
        };
        Some(SharedFilePage {
            page,
            _lease: self.lease.clone(),
            writable: self.writable,
        })
    }

    /// Expand `[rel_start, rel_start + count)` into per-page [`SharedFilePage`]
    /// handles for cold materialization paths (`mprotect`/`mlock`/partial `munmap`).
    pub fn slice_pages(&self, rel_start: usize, count: usize) -> Result<Vec<SharedFilePage>> {
        let mut out = Vec::new();
        out.try_reserve_exact(count).map_err(|_| Error::NoMemory)?;
        let start = self
            .first_page
            .checked_add(rel_start)
            .ok_or(Error::Overflow)?;
        let mut contents = self
            .lease
            .0
             .0
            .contents
            .try_borrow_mut()
            .map_err(|_| Error::Busy)?;
        let Contents::File(data) = &mut *contents else {
            return Err(Error::IsDirectory);
        };
        let promote_lo = start.min(self.visible_pages);
        let promote_hi = self.visible_pages.min(start.saturating_add(count));
        data.promote_shared_range(self.lease.0 .0.quota.source, promote_lo, promote_hi)?;
        let visible = &data.backing_slice()[..self.visible_pages];
        for i in 0..count {
            let page = visible.get(start + i).map(|b| match b {
                FilePageBacking::Shared(rc) => Rc::clone(rc),
                _ => unreachable!("promoted visible range to Shared"),
            });
            out.push(SharedFilePage {
                page,
                _lease: self.lease.clone(),
                writable: self.writable,
            });
        }
        Ok(out)
    }
}

/// Compact filename storage: names `<= 15` bytes live inline with zero heap
/// allocation and zero enum size growth (`size_of::<EntryName>() == 24`).
enum EntryName {
    Inline { buf: [u8; 15], len: u8 },
    Heap(Vec<u8>),
}

const _: () = assert!(core::mem::size_of::<EntryName>() == core::mem::size_of::<Vec<u8>>());

impl EntryName {
    fn from_slice(name: &[u8]) -> Result<Self> {
        if name.len() <= 15 {
            let mut buf = [0u8; 15];
            buf[..name.len()].copy_from_slice(name);
            Ok(Self::Inline {
                buf,
                len: name.len() as u8,
            })
        } else {
            Ok(Self::Heap(copy_name(name)?))
        }
    }

    #[inline]
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Inline { buf, len } => &buf[..usize::from(*len)],
            Self::Heap(v) => v.as_slice(),
        }
    }
}

struct Entry {
    name: EntryName,
    node: Handle,
}

const DIR_HASH_THRESHOLD: usize = 16;

#[inline]
fn hash_dir_name(name: &[u8]) -> usize {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in name {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h as usize
}

/// Directory entries with O(1) swap-remove and a lazily constructed open-addressed
/// hash index (`buckets[slot] = entry_idx + 1`, `0` = empty) engaged once a
/// directory grows beyond `DIR_HASH_THRESHOLD` entries.
#[derive(Default)]
struct DirContents {
    entries: Vec<Entry>,
    buckets: Vec<u32>,
}

impl DirContents {
    #[inline]
    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    fn find(&self, name: &[u8]) -> Option<usize> {
        self.find_with_slot(name).map(|(idx, _)| idx)
    }

    #[inline]
    fn find_with_slot(&self, name: &[u8]) -> Option<(usize, usize)> {
        if self.buckets.is_empty() {
            return self
                .entries
                .iter()
                .position(|e| e.name.as_slice() == name)
                .map(|idx| (idx, 0));
        }
        let mask = self.buckets.len() - 1;
        let mut slot = hash_dir_name(name) & mask;
        loop {
            let raw = self.buckets[slot];
            if raw == 0 {
                return None;
            }
            let idx = (raw - 1) as usize;
            if self.entries[idx].name.as_slice() == name {
                return Some((idx, slot));
            }
            slot = (slot + 1) & mask;
        }
    }

    fn rebuild_index(&mut self, min_cap: usize) {
        let cap = min_cap.next_power_of_two().max(64);
        let mut buckets = Vec::new();
        if buckets.try_reserve_exact(cap).is_err() {
            // Fall back to linear scan cleanly if hash-index allocation fails.
            self.buckets.clear();
            self.buckets.shrink_to_fit();
            return;
        }
        buckets.resize(cap, 0u32);
        let mask = cap - 1;
        for (idx, entry) in self.entries.iter().enumerate() {
            let mut slot = hash_dir_name(entry.name.as_slice()) & mask;
            while buckets[slot] != 0 {
                slot = (slot + 1) & mask;
            }
            buckets[slot] = (idx + 1) as u32;
        }
        self.buckets = buckets;
    }

    fn reserve_entry(&mut self) -> Result<()> {
        self.entries.try_reserve(1).map_err(|_| Error::NoMemory)
    }

    fn push_reserved(&mut self, entry: Entry) {
        let idx = self.entries.len();
        self.entries.push(entry);
        if !self.buckets.is_empty() {
            if self.entries.len() * 2 >= self.buckets.len() {
                self.rebuild_index(self.entries.len() * 4);
            } else {
                let mask = self.buckets.len() - 1;
                let mut slot = hash_dir_name(self.entries[idx].name.as_slice()) & mask;
                while self.buckets[slot] != 0 {
                    slot = (slot + 1) & mask;
                }
                self.buckets[slot] = (idx + 1) as u32;
            }
        } else if self.entries.len() > DIR_HASH_THRESHOLD {
            self.rebuild_index(self.entries.len() * 4);
        }
    }

    fn remove_at(&mut self, index: usize) -> Entry {
        if self.buckets.is_empty() {
            return self.entries.swap_remove(index);
        }
        let mask = self.buckets.len() - 1;
        let removed_hash = hash_dir_name(self.entries[index].name.as_slice());
        let mut pos = removed_hash & mask;
        let target = (index + 1) as u32;
        while self.buckets[pos] != target {
            pos = (pos + 1) & mask;
        }
        self.remove_at_slot(index, pos)
    }

    /// Remove `entries[index]` whose hash bucket slot `pos` was already located
    /// by `find_with_slot`, avoiding a second hash+probe on every `unlink`.
    fn remove_at_slot(&mut self, index: usize, pos: usize) -> Entry {
        if self.buckets.is_empty() {
            return self.entries.swap_remove(index);
        }
        let mask = self.buckets.len() - 1;
        let target = (index + 1) as u32;
        debug_assert_eq!(self.buckets[pos], target);
        let removed = self.entries.swap_remove(index);
        let old_last = self.entries.len();
        if index < old_last {
            let moved_hash = hash_dir_name(self.entries[index].name.as_slice());
            let mut mpos = moved_hash & mask;
            let moved_old = (old_last + 1) as u32;
            while self.buckets[mpos] != moved_old {
                mpos = (mpos + 1) & mask;
            }
            self.buckets[mpos] = target;
        }
        // Backward-shift deletion (Knuth Algorithm R) preserves zero-tombstone O(1) lookup.
        let mut empty = pos;
        let mut scan = (empty + 1) & mask;
        while self.buckets[scan] != 0 {
            let eidx = (self.buckets[scan] - 1) as usize;
            let home = hash_dir_name(self.entries[eidx].name.as_slice()) & mask;
            if (empty.wrapping_sub(home) & mask) < (scan.wrapping_sub(home) & mask) {
                self.buckets[empty] = self.buckets[scan];
                empty = scan;
            }
            scan = (scan + 1) & mask;
        }
        self.buckets[empty] = 0;
        if self.entries.is_empty() {
            self.buckets.clear();
            self.buckets.shrink_to_fit();
        }
        removed
    }
}

struct Node {
    quota: Rc<Quota>,
    inode: u64,
    kind: Kind,
    mode: Cell<u32>,
    uid: Cell<u32>,
    gid: Cell<u32>,
    link_count: Cell<u32>,
    parent: RefCell<Option<Weak<Node>>>,
    parent_inode: Cell<u64>,
    atime: Cell<Timestamp>,
    mtime: Cell<Timestamp>,
    ctime: Cell<Timestamp>,
    mappings: Cell<usize>,
    // Explicit KEEP_SIZE reservation. File size and mapping visibility are
    // determined by FileData::len, while quota follows allocated capacity.
    reserved_end: Cell<usize>,
    contents: RefCell<Contents>,
}
impl Drop for Node {
    fn drop(&mut self) {
        let capacity = match self.contents.get_mut() {
            Contents::File(v) => v.capacity(),
            Contents::Directory(_) | Contents::Symlink(_) | Contents::Fifo => 0,
        };
        self.quota.bytes.set(
            self.quota
                .bytes
                .get()
                .checked_sub(capacity)
                .expect("owned RAM bytes"),
        );
        self.quota.nodes.set(
            self.quota
                .nodes
                .get()
                .checked_sub(1)
                .expect("owned RAM node"),
        );
    }
}

/// Opaque direct handle to an open regular `ramfs::Node` for single-hart
/// express I/O syscalls (`read`/`write`/`pread64`/`pwrite64`/`lseek`/`readv`/
/// `writev`) bypassing `RefCell` borrow guards and `dyn FileSystem` vtables.
#[repr(transparent)]
pub struct RawFileNode(Node);

impl RawFileNode {
    /// Snapshot the direct page-pointer table, mutable length pointer,
    /// unmapped capacity, and whether `mtime` already equals `quota.now`.
    ///
    /// # Safety
    /// `node` must point to a live regular-file `RawFileNode` on the sole hart
    /// with SIE=0 and no live `RefCell` borrow on `node.0.contents`.
    #[inline(always)]
    pub unsafe fn express_meta(node: *const Self) -> (*const *mut u8, *mut usize, usize, bool) {
        // SAFETY: sole hart, SIE=0, no active borrow on `contents`.
        let raw_node = unsafe { &(*node).0 };
        let contents = unsafe { &mut *raw_node.contents.as_ptr() };
        let Contents::File(data) = contents else {
            return (core::ptr::null(), core::ptr::null_mut(), 0, false);
        };
        let ptrs_slice = data.ptrs_slice();
        let ptrs = ptrs_slice.as_ptr().cast::<*mut u8>();
        let cap = if raw_node.mappings.get() == 0 {
            ptrs_slice.len() * FRAME_SIZE
        } else {
            0
        };
        let len_ptr = &mut data.length as *mut usize;
        let now = raw_node.quota.now.get();
        let synced =
            !data.has_cow_pages && raw_node.mtime.get() == now && raw_node.ctime.get() == now;
        (ptrs, len_ptr, cap, synced)
    }

    /// Promote and borrow `count` contiguous full in-EOF 4 KiB pages starting at
    /// `page_start` as refcounted read-only COW frames for zero-copy `read()`.
    ///
    /// Returns `false` without leaking or partially filling `out` if the file has
    /// active `MAP_SHARED` leases, is not backed by `PageSource::Frames`, has any
    /// `Shared` page in range, or is out of bounds / OOM.
    ///
    /// # Safety
    /// `node` must point to a live regular-file `RawFileNode` on the sole hart
    /// with SIE=0 and no active `RefCell` borrow on `node.0.contents`. Returned
    /// `Rc<OwnedFrames<'static, 'static>>` handles must drop before the backing
    /// `FramePool` drops.
    pub unsafe fn try_borrow_cow_pages(
        node: *const Self,
        page_start: usize,
        count: usize,
        out: &mut [Option<Rc<OwnedFrames<'static, 'static>>>],
    ) -> bool {
        if count == 0 || count > out.len() {
            return false;
        }
        // SAFETY: sole hart, SIE=0, no active borrow on `contents`.
        let raw_node = unsafe { &(*node).0 };
        if raw_node.mappings.get() != 0 || !matches!(raw_node.quota.source, PageSource::Frames(..))
        {
            return false;
        }
        let contents = unsafe { &mut *raw_node.contents.as_ptr() };
        let Contents::File(data) = contents else {
            return false;
        };
        let Some(page_end) = page_start.checked_add(count) else {
            return false;
        };
        if page_end > data.length / FRAME_SIZE || page_end > data.page_count() {
            return false;
        }
        let FilePages::Multi { backing, .. } = &mut data.pages else {
            return false;
        };
        for b in &backing[page_start..page_end] {
            if !matches!(b, FilePageBacking::Exclusive(_) | FilePageBacking::Cow(_)) {
                return false;
            }
        }
        for i in 0..count {
            let slot_b = &mut backing[page_start + i];
            let rc = match slot_b {
                FilePageBacking::Cow(rc) => Rc::clone(rc),
                FilePageBacking::Exclusive(_) => {
                    let Ok(mut uninit) = Rc::<OwnedFrames<'static, 'static>>::try_new_uninit()
                    else {
                        for item in &mut out[..i] {
                            *item = None;
                        }
                        return false;
                    };
                    let FilePageBacking::Exclusive(frame) =
                        core::mem::replace(slot_b, FilePageBacking::Empty)
                    else {
                        unreachable!("checked Exclusive");
                    };
                    Rc::get_mut(&mut uninit)
                        .expect("unique uninit rc")
                        .write(frame);
                    // SAFETY: `uninit` was just initialized with `frame`.
                    let rc = unsafe { uninit.assume_init() };
                    *slot_b = FilePageBacking::Cow(Rc::clone(&rc));
                    data.has_cow_pages = true;
                    rc
                }
                _ => unreachable!("pre-checked Exclusive/Cow"),
            };
            out[i] = Some(rc);
        }
        true
    }

    /// Current file byte length.
    ///
    /// # Safety
    /// `node` must point to a live regular-file `RawFileNode` on the sole hart
    /// with SIE=0 and no live `RefCell` borrow on `node.0.contents`.
    #[inline(always)]
    pub unsafe fn express_len(node: *const Self) -> usize {
        // SAFETY: caller guarantees sole-hart SIE=0 exclusive access with no active borrow.
        let contents = unsafe { &*(*node).0.contents.as_ptr() };
        let Contents::File(data) = contents else {
            return 0;
        };
        data.length
    }

    /// Direct express read from a regular RAM file into a validated direct-map
    /// destination buffer `dst[..count]`.
    ///
    /// # Safety
    /// `node` must point to a live regular-file `RawFileNode` on the sole hart
    /// with SIE=0 and no active `RefCell` borrow on `node.0.contents`.
    /// `dst` must be valid for writes of `count` bytes and disjoint from all
    /// RAMFS backing pages (never a `MAP_SHARED` file page).
    #[inline(always)]
    pub unsafe fn express_read_at(
        node: *const Self,
        offset: u64,
        dst: *mut u8,
        count: usize,
    ) -> Option<usize> {
        let start = usize::try_from(offset).ok()?;
        // SAFETY: sole hart, SIE=0, no active borrow on `contents`.
        let contents = unsafe { &*(*node).0.contents.as_ptr() };
        let Contents::File(data) = contents else {
            return None;
        };
        if start >= data.length || count == 0 {
            return Some(0);
        }
        let n = count.min(data.length - start);
        let page_off = start & (FRAME_SIZE - 1);
        if page_off + n <= FRAME_SIZE {
            // SAFETY: `start + n <= data.length <= data.capacity()`.
            let src = unsafe { data.ptr_at_unchecked(start >> 12).as_ptr().add(page_off) };
            // SAFETY: disjoint validated buffers of length `n`.
            unsafe { phys::fast_copy_nonoverlapping(src, dst, n) };
            return Some(n);
        }
        // SAFETY: same preconditions for multi-page read helper.
        Some(unsafe { Self::express_read_multi(data, start, dst, n) })
    }

    #[inline(never)]
    unsafe fn express_read_multi(
        data: &FileData,
        start: usize,
        dst: *mut u8,
        total: usize,
    ) -> usize {
        let mut done = 0usize;
        while done < total {
            let at = start + done;
            let page_off = at & (FRAME_SIZE - 1);
            let step = (FRAME_SIZE - page_off).min(total - done);
            // SAFETY: `at + step <= start + total <= data.length <= capacity`.
            let src = unsafe { data.ptr_at_unchecked(at >> 12).as_ptr().add(page_off) };
            // SAFETY: disjoint validated buffers of length `step`.
            unsafe { phys::fast_copy_nonoverlapping(src, dst.add(done), step) };
            done += step;
        }
        total
    }

    /// Direct express write into a regular RAM file from a validated direct-map
    /// source buffer `src[..count]`. Supports in-place overwrites and sequential
    /// appends (including unzeroed frame growth up to 16 pages when unmapped).
    /// Returns `None` if fallback is required (holes, mmap leases, or quota exhaustion).
    ///
    /// # Safety
    /// `node` must point to a live regular-file `RawFileNode` on the sole hart
    /// with SIE=0 and no active `RefCell` borrow on `node.0.contents`.
    /// `src` must be valid for reads of `count` bytes and disjoint from all
    /// RAMFS backing pages.
    #[inline(always)]
    pub unsafe fn express_write_at(
        node: *const Self,
        offset: u64,
        src: *const u8,
        count: usize,
    ) -> Option<usize> {
        if count == 0 {
            return Some(0);
        }
        let start = usize::try_from(offset).ok()?;
        let end = start.checked_add(count)?;
        // SAFETY: sole hart, SIE=0, no active borrow on `contents`.
        let raw_node = unsafe { &(*node).0 };
        let contents = unsafe { &mut *raw_node.contents.as_ptr() };
        let Contents::File(data) = contents else {
            return None;
        };
        let old_len = data.length;
        if end > old_len {
            if raw_node.mappings.get() != 0 || start > old_len {
                return None;
            }
            if end > data.capacity() {
                Self::express_grow_pages(raw_node, data, end)?;
            }
            data.length = end;
        }
        if data.has_cow_pages {
            data.break_cow_range(raw_node.quota.source, start >> 12, ((end - 1) >> 12) + 1)
                .ok()?;
        }
        let page_off = start & (FRAME_SIZE - 1);
        if page_off + count <= FRAME_SIZE {
            // SAFETY: `end <= data.capacity()`, so `start >> 12 < data.page_count()`.
            let dst = unsafe { data.ptr_at_unchecked(start >> 12).as_ptr().add(page_off) };
            // SAFETY: disjoint validated buffers of length `count`.
            unsafe { phys::fast_copy_nonoverlapping(src, dst, count) };
        } else {
            // SAFETY: `end <= data.capacity()`, disjoint validated buffers.
            unsafe { Self::express_write_multi(data, start, src, count) };
        }
        let now = raw_node.quota.now.get();
        if raw_node.mtime.get() != now || raw_node.ctime.get() != now {
            raw_node.mtime.set(now);
            raw_node.ctime.set(now);
        }
        Some(count)
    }

    #[inline(never)]
    fn express_grow_pages(raw_node: &Node, data: &mut FileData, end: usize) -> Option<()> {
        const SPECULATIVE_MIN_PAGES: usize = 16;
        const SPECULATIVE_BATCH: usize = 16;
        const SPECULATIVE_HEADROOM: usize = 8 * 1024 * 1024;
        if end > raw_node.quota.limits.file_bytes {
            return None;
        }
        let needed_pages = end.div_ceil(FRAME_SIZE);
        let old_len = data.page_count();
        let min_growth = needed_pages.checked_sub(old_len)?;
        if min_growth == 0 || min_growth > 16 {
            return None;
        }
        let existing = raw_node.quota.bytes.get() - data.capacity();
        let available_quota = raw_node.quota.limits.data_capacity.checked_sub(existing)?;
        let min_charge = needed_pages * FRAME_SIZE;
        if min_charge > available_quota {
            return None;
        }
        // Zero-Vec fast path for single-page files (`lat_fs 1k/4k`).
        if old_len == 0 && needed_pages == 1 {
            let (ptr, backing) = allocate_page_unzeroed(raw_node.quota.source)?;
            data.pages = FilePages::Inline1 { ptr, backing };
            raw_node.quota.bytes.set(existing + FRAME_SIZE);
            return Some(());
        }
        if matches!(raw_node.quota.source, PageSource::Frames(..)) {
            let target_growth = if old_len >= SPECULATIVE_MIN_PAGES
                && available_quota - min_charge >= SPECULATIVE_HEADROOM
            {
                let max_file_pages = raw_node.quota.limits.file_bytes / FRAME_SIZE;
                let max_quota_pages = available_quota / FRAME_SIZE;
                let target_pages = (old_len + SPECULATIVE_BATCH)
                    .max(needed_pages)
                    .min(max_file_pages)
                    .min(max_quota_pages);
                target_pages - old_len
            } else {
                min_growth
            };
            let (reserve, ptrs, backing) =
                if let Ok((ptrs, backing)) = data.ensure_multi_for(target_growth) {
                    if ptrs.try_reserve(target_growth).is_ok()
                        && backing.try_reserve(target_growth).is_ok()
                    {
                        (target_growth, ptrs, backing)
                    } else {
                        ptrs.try_reserve(min_growth).ok()?;
                        backing.try_reserve(min_growth).ok()?;
                        (min_growth, ptrs, backing)
                    }
                } else {
                    let (ptrs, backing) = data.ensure_multi_for(min_growth).ok()?;
                    ptrs.try_reserve(min_growth).ok()?;
                    backing.try_reserve(min_growth).ok()?;
                    (min_growth, ptrs, backing)
                };
            let got =
                raw_node
                    .quota
                    .source
                    .allocate_exclusive_batch_unzeroed(reserve, |ptr, frame| {
                        ptrs.push(ptr);
                        backing.push(FilePageBacking::Exclusive(frame));
                    });
            if got < min_growth {
                ptrs.truncate(old_len);
                backing.truncate(old_len);
                return None;
            }
            let new_pages = ptrs.len();
            raw_node.quota.bytes.set(existing + new_pages * FRAME_SIZE);
            return Some(());
        }
        let (ptrs, backing) = data.ensure_multi_for(min_growth).ok()?;
        ptrs.try_reserve(min_growth).ok()?;
        backing.try_reserve(min_growth).ok()?;
        for _ in 0..min_growth {
            let Some((ptr, b)) = allocate_page_unzeroed(raw_node.quota.source) else {
                ptrs.truncate(old_len);
                backing.truncate(old_len);
                return None;
            };
            ptrs.push(ptr);
            backing.push(b);
        }
        let new_pages = ptrs.len();
        raw_node.quota.bytes.set(existing + new_pages * FRAME_SIZE);
        Some(())
    }

    #[inline(never)]
    unsafe fn express_write_multi(data: &FileData, start: usize, src: *const u8, total: usize) {
        let mut done = 0usize;
        while done < total {
            let at = start + done;
            let page_off = at & (FRAME_SIZE - 1);
            let step = (FRAME_SIZE - page_off).min(total - done);
            // SAFETY: `start + total <= data.capacity()`.
            let dst = unsafe { data.ptr_at_unchecked(at >> 12).as_ptr().add(page_off) };
            // SAFETY: disjoint validated buffers of length `step`.
            unsafe { phys::fast_copy_nonoverlapping(src.add(done), dst, step) };
            done += step;
        }
    }
}

/// Cloning a handle never copies bytes or allocates. An unlinked open file
/// remains alive and charged until its last handle is dropped.
#[derive(Clone)]
pub struct Handle(Rc<Node>);

impl Handle {
    /// Return a direct raw pointer to this handle's regular-file node for
    /// express I/O caching while the owning open description remains alive.
    #[inline]
    pub fn raw_file_node(&self) -> Option<*const RawFileNode> {
        if self.0.kind == Kind::File {
            Some(Rc::as_ptr(&self.0).cast::<RawFileNode>())
        } else {
            None
        }
    }
    /// Direct RAM-file read bypassing multi-layer `dyn FileSystem` vtables.
    /// Returns `None` if the node is not a regular file or is currently borrowed.
    #[inline]
    pub fn fast_read_at(&self, offset: u64, out: &mut [u8]) -> Option<usize> {
        let contents = self.0.contents.try_borrow().ok()?;
        let Contents::File(data) = &*contents else {
            return None;
        };
        let start = usize::try_from(offset).ok()?;
        if start >= data.len() || out.is_empty() {
            return Some(0);
        }
        let count = out.len().min(data.len() - start);
        let page_off = start & (FRAME_SIZE - 1);
        if page_off + count <= FRAME_SIZE {
            data.read_page(start / FRAME_SIZE, page_off, &mut out[..count]);
        } else {
            data.read(start, &mut out[..count]);
        }
        Some(count)
    }

    /// Direct RAM-file write bypassing multi-layer `dyn FileSystem` vtables
    /// for in-place overwrites and sequential appends (including single-page
    /// backing growth when no holes or shared mmap leases exist).
    #[inline]
    pub fn fast_write_at(&self, offset: u64, input: &[u8]) -> Option<usize> {
        let mut contents = self.0.contents.try_borrow_mut().ok()?;
        let Contents::File(data) = &mut *contents else {
            return None;
        };
        if input.is_empty() {
            return Some(0);
        }
        let start = usize::try_from(offset).ok()?;
        let end = start.checked_add(input.len())?;
        let old_len = data.len();
        if end > old_len {
            if self.0.mappings.get() != 0 || start > old_len {
                return None;
            }
            if end > data.capacity() {
                if end > self.0.quota.limits.file_bytes {
                    return None;
                }
                let old_pages = data.page_count();
                let new_pages = end.div_ceil(FRAME_SIZE);
                if new_pages != old_pages + 1 {
                    return None;
                }
                let existing = self.0.quota.bytes.get() - data.capacity();
                let charge = new_pages * FRAME_SIZE;
                if charge > self.0.quota.limits.data_capacity - existing {
                    return None;
                }
                if old_pages == 0 {
                    let (ptr, backing) = allocate_page_unzeroed(self.0.quota.source)?;
                    data.pages = FilePages::Inline1 { ptr, backing };
                } else {
                    let (ptrs, backing) = data.ensure_multi_for(1).ok()?;
                    ptrs.try_reserve(1).ok()?;
                    backing.try_reserve(1).ok()?;
                    let (ptr, b) = allocate_page_unzeroed(self.0.quota.source)?;
                    ptrs.push(ptr);
                    backing.push(b);
                }
                self.0.quota.bytes.set(existing + charge);
            }
            data.length = end;
        }
        if data.has_cow_pages {
            data.break_cow_range(self.0.quota.source, start >> 12, ((end - 1) >> 12) + 1)
                .ok()?;
        }
        let page_off = start & (FRAME_SIZE - 1);
        if page_off + input.len() <= FRAME_SIZE {
            data.write_page(start / FRAME_SIZE, page_off, input);
        } else {
            data.write(start, input);
        }
        let now = self.0.quota.now.get();
        self.0.mtime.set(now);
        self.0.ctime.set(now);
        Some(input.len())
    }

    /// Canonical RAM-file pages. Changing EOF is explicitly EBUSY while any
    /// lease survives (including PROT_NONE/fork/whole-EOF reservations), since
    /// this stage has no reverse-mapping invalidation. Unlink remains legal.
    /// Mappings borrow the same pages used by descriptor IO; no conversion.
    pub fn shared_pages(
        &self,
        offset: u64,
        length: usize,
        writable: bool,
    ) -> Result<Vec<SharedFilePage>> {
        if offset % FRAME_SIZE as u64 != 0 || length == 0 || length > crate::mm::user::MAX_MAP_BYTES
        {
            return Err(Error::Invalid);
        }
        let start = usize::try_from(offset).map_err(|_| Error::Overflow)?;
        start.checked_add(length).ok_or(Error::Overflow)?;
        let mut contents = self.0.contents.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &mut *contents else {
            return Err(Error::IsDirectory);
        };
        let count = length.div_ceil(FRAME_SIZE);
        let mut out = Vec::new();
        out.try_reserve_exact(count).map_err(|_| Error::NoMemory)?;
        // Zero any uninitialized tail bytes past EOF in the last visible page
        // before exposing that page through a shared user mapping.
        let tail_off = data.length % FRAME_SIZE;
        if tail_off != 0 {
            let last_idx = data.length / FRAME_SIZE;
            if data.has_cow_pages {
                data.break_cow_range(self.0.quota.source, last_idx, last_idx + 1)?;
            }
            data.zero_page(last_idx, tail_off, FRAME_SIZE - tail_off);
        }
        let visible_pages = data.length.div_ceil(FRAME_SIZE);
        let first_page = start / FRAME_SIZE;
        let promote_end = visible_pages.min(first_page.saturating_add(count));
        data.promote_shared_range(
            self.0.quota.source,
            first_page.min(visible_pages),
            promote_end,
        )?;
        // Rc::try_new drops its value on failure; precharge for balanced Drop.
        self.0.mappings.set(
            self.0
                .mappings
                .get()
                .checked_add(1)
                .ok_or(Error::Overflow)?,
        );
        let lease = Rc::try_new(MappingLease(self.clone())).map_err(|_| Error::NoMemory)?;
        // A reserved page wholly past EOF still faults on access.
        let visible = &data.backing_slice()[..visible_pages];
        for index in 0..count {
            let page = visible.get(first_page + index).map(|b| match b {
                FilePageBacking::Shared(rc) => Rc::clone(rc),
                _ => unreachable!("promoted visible range to Shared"),
            });
            out.push(SharedFilePage {
                page,
                _lease: lease.clone(),
                writable,
            });
        }
        Ok(out)
    }

    /// Acquire a compact O(1) shared mapping lease covering `[offset, offset + length)`
    /// without per-page `Vec` or `Rc<SharedPage>` allocation.
    pub fn shared_mapping(
        &self,
        offset: u64,
        length: usize,
        writable: bool,
    ) -> Result<SharedFileMapping> {
        if offset % FRAME_SIZE as u64 != 0 || length == 0 || length > crate::mm::user::MAX_MAP_BYTES
        {
            return Err(Error::Invalid);
        }
        let start = usize::try_from(offset).map_err(|_| Error::Overflow)?;
        start.checked_add(length).ok_or(Error::Overflow)?;
        let mut contents = self.0.contents.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &mut *contents else {
            return Err(Error::IsDirectory);
        };
        if data.has_cow_pages {
            let n = data.page_count();
            data.break_cow_range(self.0.quota.source, 0, n)?;
        }
        let tail_off = data.length % FRAME_SIZE;
        if tail_off != 0 {
            let last_idx = data.length / FRAME_SIZE;
            data.zero_page(last_idx, tail_off, FRAME_SIZE - tail_off);
        }
        let visible_pages = data.length.div_ceil(FRAME_SIZE);
        let first_page = start / FRAME_SIZE;
        // Rc::try_new drops its value on failure; precharge for balanced Drop.
        self.0.mappings.set(
            self.0
                .mappings
                .get()
                .checked_add(1)
                .ok_or(Error::Overflow)?,
        );
        let lease = Rc::try_new(MappingLease(self.clone())).map_err(|_| Error::NoMemory)?;
        Ok(SharedFileMapping {
            lease,
            first_page,
            visible_pages,
            writable,
        })
    }
    pub fn kind(&self) -> Kind {
        self.0.kind
    }
    pub fn mode(&self) -> u32 {
        self.0.mode.get()
    }

    /// Encode a regular RAM file's `struct stat` directly into `dst` (128 B),
    /// bypassing multi-layer `dyn FileSystem` vtables and `Metadata` copies.
    /// Returns `None` if the node is not a regular file, lacks a published
    /// mount device, or its contents are currently mutably borrowed.
    ///
    /// # Safety
    /// `dst` must be valid for writes of `STAT_SIZE` (128) bytes on the sole hart.
    #[inline(always)]
    pub unsafe fn write_stat_direct(&self, dst: *mut u8) -> Option<bool> {
        if self.0.kind != Kind::File {
            return None;
        }
        let device = self.0.quota.device.get();
        if device == 0 {
            return None;
        }
        let contents = self.0.contents.try_borrow().ok()?;
        let Contents::File(data) = &*contents else {
            return None;
        };
        let logical_cap = data
            .len()
            .max(self.0.reserved_end.get())
            .div_ceil(FRAME_SIZE)
            * FRAME_SIZE;
        let meta = Metadata {
            inode: self.0.inode,
            mode: self.0.mode.get() | 0o100000,
            rdev: 0,
            links: self.0.link_count.get(),
            uid: self.0.uid.get(),
            gid: self.0.gid.get(),
            size: data.len() as u64,
            block_size: 4096,
            blocks_512: (logical_cap / 512) as u64,
            atime: self.0.atime.get(),
            mtime: self.0.mtime.get(),
            ctime: self.0.ctime.get(),
        };
        // SAFETY: caller guarantees `dst` is valid for writes of 128 bytes.
        Some(unsafe { super::metadata::write_stat_to_ptr(&meta, device, dst) })
    }

    /// Encode a regular RAM file's `struct statx` directly into `dst` (256 B),
    /// bypassing multi-layer `dyn FileSystem` vtables and `Metadata` copies.
    ///
    /// # Safety
    /// `dst` must be valid for writes of `STATX_SIZE` (256) bytes on the sole hart.
    #[inline(always)]
    pub unsafe fn write_statx_direct(&self, dst: *mut u8) -> Option<bool> {
        if self.0.kind != Kind::File {
            return None;
        }
        let device = self.0.quota.device.get();
        if device == 0 {
            return None;
        }
        let contents = self.0.contents.try_borrow().ok()?;
        let Contents::File(data) = &*contents else {
            return None;
        };
        let logical_cap = data
            .len()
            .max(self.0.reserved_end.get())
            .div_ceil(FRAME_SIZE)
            * FRAME_SIZE;
        let meta = Metadata {
            inode: self.0.inode,
            mode: self.0.mode.get() | 0o100000,
            rdev: 0,
            links: self.0.link_count.get(),
            uid: self.0.uid.get(),
            gid: self.0.gid.get(),
            size: data.len() as u64,
            block_size: 4096,
            blocks_512: (logical_cap / 512) as u64,
            atime: self.0.atime.get(),
            mtime: self.0.mtime.get(),
            ctime: self.0.ctime.get(),
        };
        // SAFETY: caller guarantees `dst` is valid for writes of 256 bytes.
        Some(unsafe { super::metadata::write_statx_to_ptr(&meta, device, dst) })
    }
}

pub struct DirectoryEntry {
    pub inode: u64,
    pub kind: Kind,
    pub name: Vec<u8>,
}

pub struct RamFs {
    quota: Rc<Quota>,
    root: Handle,
}

fn name_valid(name: &[u8], special: bool) -> Result<()> {
    if name.len() > 255 {
        return Err(Error::NameTooLong);
    }
    if name.is_empty()
        || name.contains(&0)
        || name.contains(&b'/')
        || (!special && (name == b"." || name == b".."))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
fn copy_name(name: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(name.len())
        .map_err(|_| Error::NoMemory)?;
    out.extend_from_slice(name);
    Ok(out)
}

impl RamFs {
    pub fn owns(&self, node: &Handle) -> bool {
        Rc::ptr_eq(&self.quota, &node.0.quota)
    }
    pub fn new(limits: Limits, now: Timestamp) -> Result<Self> {
        Self::with_backing(limits, now, PageSource::Heap)
    }

    pub fn with_backing(limits: Limits, now: Timestamp, source: PageSource) -> Result<Self> {
        let (max_nodes, max_bytes) = if matches!(source, PageSource::Frames(..)) {
            (65536, 384 * 1024 * 1024)
        } else {
            (256, 16 * 1024 * 1024)
        };
        if limits.nodes == 0
            || limits.nodes > max_nodes
            || limits.data_capacity > max_bytes
            || limits.file_bytes > max_bytes
            || now.nanoseconds >= 1_000_000_000
        {
            return Err(Error::Invalid);
        }
        let quota = Rc::try_new(Quota {
            limits,
            nodes: Cell::new(0),
            bytes: Cell::new(0),
            next_inode: Cell::new(1),
            now: Cell::new(now),
            device: Cell::new(0),
            source,
        })
        .map_err(|_| Error::NoMemory)?;
        let root = Self::allocate(&quota, None, 1, Kind::Directory, 0o755)?;
        Ok(Self { quota, root })
    }
    fn allocate(
        quota: &Rc<Quota>,
        parent: Option<Weak<Node>>,
        parent_inode: u64,
        kind: Kind,
        mode: u32,
    ) -> Result<Handle> {
        if quota.nodes.get() >= quota.limits.nodes {
            return Err(Error::NoSpace);
        }
        let inode = quota.next_inode.get();
        let next = inode.checked_add(1).ok_or(Error::Overflow)?;
        quota.next_inode.set(next);
        // Charge before constructing the value: Rc::try_new drops it on an
        // allocation failure, so Node::drop rolls back this same charge.
        quota.nodes.set(quota.nodes.get() + 1);
        let now = quota.now.get();
        Rc::try_new(Node {
            quota: quota.clone(),
            inode,
            kind,
            mode: Cell::new(mode & 0o7777),
            uid: Cell::new(0),
            gid: Cell::new(0),
            link_count: Cell::new(1),
            parent: RefCell::new(parent),
            parent_inode: Cell::new(parent_inode),
            atime: Cell::new(now),
            mtime: Cell::new(now),
            ctime: Cell::new(now),
            mappings: Cell::new(0),
            reserved_end: Cell::new(0),
            contents: RefCell::new(match kind {
                Kind::File => Contents::File(FileData::default()),
                Kind::Directory => Contents::Directory(DirContents::default()),
                Kind::Symlink => Contents::Symlink(Vec::new()),
                Kind::Fifo => Contents::Fifo,
            }),
        })
        .map(Handle)
        .map_err(|_| Error::NoMemory)
    }
    fn validate(&self, node: &Handle) -> Result<()> {
        if Rc::ptr_eq(&self.quota, &node.0.quota) {
            Ok(())
        } else {
            Err(Error::ForeignNode)
        }
    }
    pub fn root(&self) -> Handle {
        self.root.clone()
    }
    pub(super) fn limits(&self) -> Limits {
        self.quota.limits
    }
    pub(super) fn retained_frames(&self) -> usize {
        match self.quota.source {
            PageSource::Frames(..) => self.quota.bytes.get() / FRAME_SIZE,
            PageSource::Heap => 0,
        }
    }
    pub fn usage(&self) -> Usage {
        Usage {
            nodes: self.quota.nodes.get(),
            data_capacity: self.quota.bytes.get(),
        }
    }
    pub fn set_device(&self, device: u64) {
        self.quota.device.set(device);
    }
    /// Caller supplies the actual filesystem clock; no host wall clock is read.
    pub fn set_time(&mut self, now: Timestamp) -> Result<()> {
        if now.nanoseconds >= 1_000_000_000 {
            return Err(Error::Invalid);
        }
        self.quota.now.set(now);
        Ok(())
    }
    pub fn lookup(&self, directory: &Handle, name: &[u8]) -> Result<Handle> {
        self.validate(directory)?;
        name_valid(name, true)?;
        let contents = directory.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let Contents::Directory(dir) = &*contents else {
            return Err(Error::NotDirectory);
        };
        if name == b"." {
            return Ok(directory.clone());
        }
        if name == b".." {
            return match &*directory.0.parent.borrow() {
                Some(parent) => parent.upgrade().map(Handle).ok_or(Error::NotFound),
                None => Ok(self.root.clone()),
            };
        }
        dir.find(name)
            .map(|idx| dir.entries[idx].node.clone())
            .ok_or(Error::NotFound)
    }
    pub fn create(
        &mut self,
        parent: &Handle,
        name: &[u8],
        kind: Kind,
        mode: u32,
    ) -> Result<Handle> {
        self.validate(parent)?;
        name_valid(name, false)?;
        let mut contents = parent
            .0
            .contents
            .try_borrow_mut()
            .map_err(|_| Error::Busy)?;
        let Contents::Directory(dir) = &mut *contents else {
            return Err(Error::NotDirectory);
        };
        if parent.0.link_count.get() == 0 {
            return Err(Error::NotFound);
        }
        if dir.find(name).is_some() {
            return Err(Error::Exists);
        }
        let name = EntryName::from_slice(name)?;
        dir.reserve_entry()?;
        let node = Self::allocate(
            &self.quota,
            Some(Rc::downgrade(&parent.0)),
            parent.0.inode,
            kind,
            mode,
        )?;
        dir.push_reserved(Entry {
            name,
            node: node.clone(),
        });
        let now = self.quota.now.get();
        parent.0.mtime.set(now);
        parent.0.ctime.set(now);
        Ok(node)
    }

    /// Single-pass O(1) open-or-create of a regular file inside a validated
    /// RAMFS parent directory (`lat_fs` / `O_CREAT` hot path).
    pub fn open_or_create_file(
        &mut self,
        parent: &Handle,
        name: &[u8],
        create: bool,
        excl: bool,
        trunc: bool,
        mode: u32,
    ) -> Result<(Handle, bool)> {
        self.validate(parent)?;
        name_valid(name, false)?;
        let existing = {
            let mut contents = parent
                .0
                .contents
                .try_borrow_mut()
                .map_err(|_| Error::Busy)?;
            let Contents::Directory(dir) = &mut *contents else {
                return Err(Error::NotDirectory);
            };
            if let Some(idx) = dir.find(name) {
                if create && excl {
                    return Err(Error::Exists);
                }
                let node = dir.entries[idx].node.clone();
                if node.0.kind != Kind::File {
                    return Err(Error::IsDirectory);
                }
                Some(node)
            } else {
                if !create || parent.0.link_count.get() == 0 {
                    return Err(Error::NotFound);
                }
                let name = EntryName::from_slice(name)?;
                dir.reserve_entry()?;
                let node = Self::allocate(
                    &self.quota,
                    Some(Rc::downgrade(&parent.0)),
                    parent.0.inode,
                    Kind::File,
                    mode,
                )?;
                dir.push_reserved(Entry {
                    name,
                    node: node.clone(),
                });
                let now = self.quota.now.get();
                parent.0.mtime.set(now);
                parent.0.ctime.set(now);
                return Ok((node, true));
            }
        };
        let node = existing.expect("checked existing");
        if trunc {
            self.truncate(&node, 0)?;
        }
        Ok((node, false))
    }

    pub fn create_symlink(
        &mut self,
        parent: &Handle,
        name: &[u8],
        target: &[u8],
    ) -> Result<Handle> {
        self.validate(parent)?;
        name_valid(name, false)?;
        if target.is_empty() || target.len() > 4095 || target.contains(&0) {
            return Err(if target.len() > 4095 {
                Error::NameTooLong
            } else {
                Error::Invalid
            });
        }
        let mut contents = parent
            .0
            .contents
            .try_borrow_mut()
            .map_err(|_| Error::Busy)?;
        let Contents::Directory(dir) = &mut *contents else {
            return Err(Error::NotDirectory);
        };
        if parent.0.link_count.get() == 0 {
            return Err(Error::NotFound);
        }
        if dir.find(name).is_some() {
            return Err(Error::Exists);
        }
        let name = EntryName::from_slice(name)?;
        let mut target_vec = Vec::new();
        target_vec
            .try_reserve_exact(target.len())
            .map_err(|_| Error::NoMemory)?;
        target_vec.extend_from_slice(target);
        dir.reserve_entry()?;
        let node = Self::allocate(
            &self.quota,
            Some(Rc::downgrade(&parent.0)),
            parent.0.inode,
            Kind::Symlink,
            0o777,
        )?;
        *node.0.contents.borrow_mut() = Contents::Symlink(target_vec);
        dir.push_reserved(Entry {
            name,
            node: node.clone(),
        });
        let now = self.quota.now.get();
        parent.0.mtime.set(now);
        parent.0.ctime.set(now);
        Ok(node)
    }

    pub fn read_link(&self, node: &Handle) -> Result<Vec<u8>> {
        self.validate(node)?;
        let contents = node.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let Contents::Symlink(target) = &*contents else {
            return Err(Error::Invalid);
        };
        let mut out = Vec::new();
        out.try_reserve_exact(target.len())
            .map_err(|_| Error::NoMemory)?;
        out.extend_from_slice(target);
        Ok(out)
    }

    pub fn link(&mut self, parent: &Handle, name: &[u8], target: &Handle) -> Result<()> {
        self.validate(parent)?;
        self.validate(target)?;
        name_valid(name, false)?;
        if target.0.kind == Kind::Directory {
            return Err(Error::Permission);
        }
        let mut contents = parent
            .0
            .contents
            .try_borrow_mut()
            .map_err(|_| Error::Busy)?;
        let Contents::Directory(dir) = &mut *contents else {
            return Err(Error::NotDirectory);
        };
        if parent.0.link_count.get() == 0 {
            return Err(Error::NotFound);
        }
        if dir.find(name).is_some() {
            return Err(Error::Exists);
        }
        let new_links = target
            .0
            .link_count
            .get()
            .checked_add(1)
            .ok_or(Error::Overflow)?;
        let name = EntryName::from_slice(name)?;
        dir.reserve_entry()?;
        dir.push_reserved(Entry {
            name,
            node: target.clone(),
        });
        target.0.link_count.set(new_links);
        let now = self.quota.now.get();
        target.0.ctime.set(now);
        parent.0.mtime.set(now);
        parent.0.ctime.set(now);
        Ok(())
    }

    pub fn remove(&mut self, parent: &Handle, name: &[u8], expected: Kind) -> Result<()> {
        self.validate(parent)?;
        name_valid(name, false)?;
        let mut contents = parent
            .0
            .contents
            .try_borrow_mut()
            .map_err(|_| Error::Busy)?;
        let Contents::Directory(dir) = &mut *contents else {
            return Err(Error::NotDirectory);
        };
        let (index, slot) = dir.find_with_slot(name).ok_or(Error::NotFound)?;
        let node = &dir.entries[index].node.0;
        Self::check_removal(node, expected)?;
        node.link_count.set(node.link_count.get().saturating_sub(1));
        let now = self.quota.now.get();
        node.ctime.set(now);
        dir.remove_at_slot(index, slot);
        parent.0.mtime.set(now);
        parent.0.ctime.set(now);
        Ok(())
    }

    fn check_removal(node: &Node, expected: Kind) -> Result<()> {
        if expected == Kind::Directory {
            if node.kind != Kind::Directory {
                return Err(Error::NotDirectory);
            }
            let data = node.contents.try_borrow().map_err(|_| Error::Busy)?;
            if matches!(&*data, Contents::Directory(children) if !children.is_empty()) {
                return Err(Error::NotEmpty);
            }
        } else if node.kind == Kind::Directory {
            return Err(Error::IsDirectory);
        }
        Ok(())
    }

    /// Move a linked entry within this volume without replacing its inode.
    /// Prepare allocatable names/slots before unpublishing either entry.
    pub fn rename(
        &mut self,
        (old_parent, old_name): (&Handle, &[u8]),
        (new_parent, new_name): (&Handle, &[u8]),
        no_replace: bool,
    ) -> Result<()> {
        name_valid(old_name, false)?;
        name_valid(new_name, false)?;
        let source = self.lookup(old_parent, old_name)?;
        if new_parent.0.link_count.get() == 0 {
            return Err(Error::NotFound);
        }
        let target = match self.lookup(new_parent, new_name) {
            Ok(_) if no_replace => return Err(Error::Exists),
            Ok(node) if Rc::ptr_eq(&source.0, &node.0) => return Ok(()),
            Ok(node) => {
                Self::check_removal(&node.0, source.kind())?;
                Some(node)
            }
            Err(Error::NotFound) => None,
            Err(error) => return Err(error),
        };
        if source.kind() == Kind::Directory {
            let mut ancestor = Some(new_parent.0.clone());
            while let Some(node) = ancestor {
                if Rc::ptr_eq(&source.0, &node) {
                    return Err(Error::Invalid);
                }
                ancestor = node.parent.borrow().as_ref().and_then(Weak::upgrade);
            }
        }
        let name = EntryName::from_slice(new_name)?;
        let mut old_contents = old_parent
            .0
            .contents
            .try_borrow_mut()
            .map_err(|_| Error::Busy)?;
        let Contents::Directory(old_dir) = &mut *old_contents else {
            return Err(Error::NotDirectory);
        };
        let old_index = old_dir.find(old_name).expect("looked up source");
        if Rc::ptr_eq(&old_parent.0, &new_parent.0) {
            let mut entry = old_dir.remove_at(old_index);
            if let Some(existing_idx) = old_dir.find(new_name) {
                old_dir.remove_at(existing_idx);
            }
            entry.name = name;
            old_dir.push_reserved(entry);
        } else {
            let mut new_contents = new_parent
                .0
                .contents
                .try_borrow_mut()
                .map_err(|_| Error::Busy)?;
            let Contents::Directory(new_dir) = &mut *new_contents else {
                return Err(Error::NotDirectory);
            };
            let new_index = new_dir.find(new_name);
            if new_index.is_none() {
                new_dir.reserve_entry()?;
            }
            let mut entry = old_dir.remove_at(old_index);
            entry.name = name;
            if let Some(index) = new_index {
                new_dir.remove_at(index);
            }
            new_dir.push_reserved(entry);
            *source.0.parent.borrow_mut() = Some(Rc::downgrade(&new_parent.0));
            source.0.parent_inode.set(new_parent.0.inode);
        }
        let now = self.quota.now.get();
        if let Some(target) = target {
            target
                .0
                .link_count
                .set(target.0.link_count.get().saturating_sub(1));
            target.0.ctime.set(now);
        }
        source.0.ctime.set(now);
        for parent in [old_parent, new_parent] {
            parent.0.mtime.set(now);
            parent.0.ctime.set(now);
        }
        Ok(())
    }

    pub fn read_at(&self, node: &Handle, offset: u64, out: &mut [u8]) -> Result<usize> {
        self.validate(node)?;
        let contents = node.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &*contents else {
            return Err(Error::IsDirectory);
        };
        // Compare before narrowing or adding: even u64::MAX is a legal EOF
        // read and cannot wrap an offset+length or create a backwards slice.
        if offset >= data.len() as u64 || out.is_empty() {
            return Ok(0);
        }
        let start = offset as usize;
        let count = out.len().min(data.len() - start);
        data.read(start, &mut out[..count]);
        node.0.atime.set(self.quota.now.get());
        Ok(count)
    }

    /// Batched page-level read: validates and borrows the file once, then
    /// invokes `visit(page, page_offset, chunk_len)` across contiguous backing
    /// pages so large multi-page reads avoid per-4KiB VFS/borrow/atime overhead.
    pub fn read_at_pages(
        &self,
        node: &Handle,
        offset: u64,
        count: usize,
        visit: &mut dyn FnMut(PageView, usize, usize) -> core::result::Result<usize, ()>,
    ) -> Result<usize> {
        self.validate(node)?;
        let contents = node.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &*contents else {
            return Err(Error::IsDirectory);
        };
        if offset >= data.len() as u64 || count == 0 {
            return Ok(0);
        }
        let start = offset as usize;
        let total = count.min(data.len() - start);
        let mut done = 0usize;
        while done < total {
            let at = start + done;
            let page_off = at % FRAME_SIZE;
            let chunk = (FRAME_SIZE - page_off).min(total - done);
            match visit(data.page_view(at / FRAME_SIZE), page_off, chunk) {
                Ok(n) if n <= chunk => {
                    done += n;
                    if n < chunk {
                        break;
                    }
                }
                _ => break,
            }
        }
        node.0.atime.set(self.quota.now.get());
        Ok(done)
    }
    fn resize(&self, data: &mut FileData, length: usize, node: &Node) -> Result<()> {
        if length > self.quota.limits.file_bytes {
            return Err(Error::TooLarge);
        }
        if length == data.len() {
            return Ok(());
        }
        if node.mappings.get() != 0 {
            return Err(Error::Busy);
        }
        let old = data.len();
        let capacity = if length < old {
            length
        } else {
            length.max(node.reserved_end.get())
        };
        self.set_capacity(data, capacity)?;
        // User mappings of the last page can have written beyond the old EOF.
        // Clear that tail on growth, and the retained partial page on shrink.
        if length < old {
            let cap = data.capacity();
            if data.has_cow_pages && length < cap {
                data.break_cow_range(self.quota.source, length >> 12, ((cap - 1) >> 12) + 1)?;
            }
            data.clear(length, cap);
        } else {
            if data.has_cow_pages && old < length {
                data.break_cow_range(self.quota.source, old >> 12, ((length - 1) >> 12) + 1)?;
            }
            data.clear(old, length);
        }
        data.length = length;
        Ok(())
    }

    fn resize_for_write(
        &self,
        data: &mut FileData,
        write_start: usize,
        length: usize,
        node: &Node,
    ) -> Result<()> {
        if length > self.quota.limits.file_bytes {
            return Err(Error::TooLarge);
        }
        if length == data.len() {
            return Ok(());
        }
        if node.mappings.get() != 0 {
            return Err(Error::Busy);
        }
        let old = data.len();
        let capacity = length.max(node.reserved_end.get());
        self.set_capacity(data, capacity)?;
        // Only zero any gap strictly between old EOF and write_start; bytes in
        // [write_start, length) are about to be completely overwritten by the
        // caller.
        if write_start > old {
            if data.has_cow_pages {
                data.break_cow_range(self.quota.source, old >> 12, ((write_start - 1) >> 12) + 1)?;
            }
            data.clear(old, write_start);
        }
        data.length = length;
        Ok(())
    }

    /// Charge physical capacity only on success. A partial allocation drops
    /// the new leases without publishing pages or changing the old EOF.
    fn set_capacity(&self, data: &mut FileData, capacity: usize) -> Result<()> {
        let pages = capacity.div_ceil(FRAME_SIZE);
        let existing = self.quota.bytes.get() - data.capacity();
        let charge = pages * FRAME_SIZE;
        if charge > self.quota.limits.data_capacity - existing {
            return Err(Error::NoSpace);
        }
        let old_len = data.page_count();
        if pages > old_len {
            let growth = pages - old_len;
            if old_len == 0 && growth == 1 {
                let (ptr, backing) =
                    allocate_page_unzeroed(self.quota.source).ok_or(Error::NoMemory)?;
                data.pages = FilePages::Inline1 { ptr, backing };
            } else if growth == 1 {
                let (ptrs, backing) = data.ensure_multi_for(1)?;
                ptrs.try_reserve(1).map_err(|_| Error::NoMemory)?;
                backing.try_reserve(1).map_err(|_| Error::NoMemory)?;
                let (ptr, b) = allocate_page_unzeroed(self.quota.source).ok_or(Error::NoMemory)?;
                ptrs.push(ptr);
                backing.push(b);
            } else if matches!(self.quota.source, PageSource::Frames(..)) {
                let (ptrs, backing) = data.ensure_multi_for(growth)?;
                ptrs.try_reserve(growth).map_err(|_| Error::NoMemory)?;
                backing.try_reserve(growth).map_err(|_| Error::NoMemory)?;
                let got =
                    self.quota
                        .source
                        .allocate_exclusive_batch_unzeroed(growth, |ptr, frame| {
                            ptrs.push(ptr);
                            backing.push(FilePageBacking::Exclusive(frame));
                        });
                if got < growth {
                    ptrs.truncate(old_len);
                    backing.truncate(old_len);
                    return Err(Error::NoMemory);
                }
            } else {
                let (ptrs, backing) = data.ensure_multi_for(growth)?;
                ptrs.try_reserve(growth).map_err(|_| Error::NoMemory)?;
                backing.try_reserve(growth).map_err(|_| Error::NoMemory)?;
                for _ in 0..growth {
                    let Some((ptr, b)) = allocate_page_unzeroed(self.quota.source) else {
                        ptrs.truncate(old_len);
                        backing.truncate(old_len);
                        return Err(Error::NoMemory);
                    };
                    ptrs.push(ptr);
                    backing.push(b);
                }
            }
        } else {
            data.truncate_pages(pages);
        }
        self.quota.bytes.set(existing + charge);
        Ok(())
    }
    pub fn write_at(&mut self, node: &Handle, offset: u64, input: &[u8]) -> Result<usize> {
        self.validate(node)?;
        let mut contents = node.0.contents.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &mut *contents else {
            return Err(Error::IsDirectory);
        };
        if input.is_empty() {
            return Ok(0);
        }
        let start = usize::try_from(offset).map_err(|_| Error::TooLarge)?;
        let end = start.checked_add(input.len()).ok_or(Error::TooLarge)?;
        if end > data.len() {
            self.resize_for_write(data, start, end, &node.0)?;
        }
        if data.has_cow_pages {
            data.break_cow_range(self.quota.source, start >> 12, ((end - 1) >> 12) + 1)?;
        }
        data.write(start, input);
        node.0.mtime.set(self.quota.now.get());
        node.0.ctime.set(self.quota.now.get());
        Ok(input.len())
    }

    /// Batched page-level write: validates, borrows, and grows backing capacity
    /// once for the full range, then invokes `visit(page, page_offset, chunk_len)`
    /// per backing page. If `visit` stops early (e.g. unmapped user page), EOF
    /// is trimmed back to `old_len.max(start + done)`.
    pub fn write_at_pages(
        &mut self,
        node: &Handle,
        offset: u64,
        count: usize,
        visit: &mut dyn FnMut(PageView, usize, usize) -> core::result::Result<usize, ()>,
    ) -> Result<usize> {
        self.validate(node)?;
        let mut contents = node.0.contents.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &mut *contents else {
            return Err(Error::IsDirectory);
        };
        if count == 0 {
            return Ok(0);
        }
        let start = usize::try_from(offset).map_err(|_| Error::TooLarge)?;
        let end = start.checked_add(count).ok_or(Error::TooLarge)?;
        let old_len = data.len();
        if end > old_len {
            self.resize_for_write(data, start, end, &node.0)?;
        }
        if data.has_cow_pages {
            data.break_cow_range(self.quota.source, start >> 12, ((end - 1) >> 12) + 1)?;
        }
        let mut done = 0usize;
        while done < count {
            let at = start + done;
            let page_off = at % FRAME_SIZE;
            let chunk = (FRAME_SIZE - page_off).min(count - done);
            match visit(data.page_view(at / FRAME_SIZE), page_off, chunk) {
                Ok(n) if n <= chunk => {
                    done += n;
                    if n < chunk {
                        break;
                    }
                }
                _ => break,
            }
        }
        if done < count {
            let committed_len = old_len.max(start + done);
            if committed_len < data.length {
                data.length = committed_len;
            }
        }
        if done > 0 {
            node.0.mtime.set(self.quota.now.get());
            node.0.ctime.set(self.quota.now.get());
        }
        Ok(done)
    }
    pub fn truncate(&mut self, node: &Handle, length: u64) -> Result<()> {
        self.validate(node)?;
        let Ok(mut contents) = node.0.contents.try_borrow_mut() else {
            // A same-size truncate does not reallocate or drop mapped pages.
            if let Ok(ro) = node.0.contents.try_borrow() {
                if let Contents::File(data) = &*ro {
                    if data.len() as u64 == length {
                        return Ok(());
                    }
                }
            }
            return Err(Error::Busy);
        };
        let Contents::File(data) = &mut *contents else {
            return Err(Error::IsDirectory);
        };
        let length = usize::try_from(length).map_err(|_| Error::TooLarge)?;
        let shrinking = length < data.len();
        self.resize(data, length, &node.0)?;
        if shrinking {
            node.0
                .reserved_end
                .set(node.0.reserved_end.get().min(length));
        }
        node.0.mtime.set(self.quota.now.get());
        node.0.ctime.set(self.quota.now.get());
        Ok(())
    }
    /// Back the dense prefix through `end`, independently of logical EOF
    /// for KEEP_SIZE. The last inode reference owns and releases the charge.
    pub fn allocate_to(&mut self, node: &Handle, end: u64, keep_size: bool) -> Result<()> {
        self.validate(node)?;
        let end = usize::try_from(end).map_err(|_| Error::TooLarge)?;
        if end > self.quota.limits.file_bytes {
            return Err(Error::TooLarge);
        }
        let mut contents = node.0.contents.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &mut *contents else {
            return Err(Error::IsDirectory);
        };
        if end <= data.len() {
            return Ok(());
        }
        if !keep_size {
            self.resize(data, end, &node.0)?;
            node.0.mtime.set(self.quota.now.get());
        } else {
            if end > data.capacity() {
                if node.0.mappings.get() != 0 {
                    return Err(Error::Busy);
                }
                self.set_capacity(data, end)?;
            }
            node.0.reserved_end.set(node.0.reserved_end.get().max(end));
        }
        node.0.ctime.set(self.quota.now.get());
        Ok(())
    }
    /// Called only after root-credential permission checks at the VFS caller.
    /// IDs of u32::MAX retain that field. No allocation, name replacement or
    /// data mutation occurs; old open handles observe the same updated inode.
    pub fn chown(&mut self, node: &Handle, uid: u32, gid: u32) -> Result<()> {
        self.validate(node)?;
        if uid != u32::MAX {
            node.0.uid.set(uid);
        }
        if gid != u32::MAX {
            node.0.gid.set(gid);
        }
        if node.0.kind == Kind::File {
            let mut mode = node.0.mode.get() & !0o4000;
            // Non-group-executable SGID has mandatory-locking meaning in the
            // Linux ABI; it is not the executable setgid privilege bit.
            if mode & 0o010 != 0 {
                mode &= !0o2000;
            }
            node.0.mode.set(mode);
        }
        node.0.ctime.set(self.quota.now.get());
        Ok(())
    }
    /// Root-only frontend policy; change permission bits, not kind or owner.
    pub fn chmod(&mut self, node: &Handle, mode: u32) -> Result<()> {
        self.validate(node)?;
        node.0.mode.set(mode & 0o7777);
        node.0.ctime.set(self.quota.now.get());
        Ok(())
    }
    pub fn set_times(
        &mut self,
        node: &Handle,
        times: [Option<Timestamp>; 2],
        now: Timestamp,
    ) -> Result<()> {
        self.validate(node)?;
        if now.nanoseconds >= 1_000_000_000
            || times
                .iter()
                .flatten()
                .any(|ts| ts.nanoseconds >= 1_000_000_000)
        {
            return Err(Error::Invalid);
        }
        if let [None, None] = times {
            return Ok(());
        }
        if let Some(atime) = times[0] {
            node.0.atime.set(atime);
        }
        if let Some(mtime) = times[1] {
            node.0.mtime.set(mtime);
        }
        node.0.ctime.set(now);
        Ok(())
    }
    pub fn metadata(&self, node: &Handle) -> Result<Metadata> {
        self.validate(node)?;
        let contents = node.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let (size, links, blocks_512) = match &*contents {
            Contents::File(data) => {
                // Report logical + explicitly fallocate-reserved block count so
                // speculative sequential preallocation stays invisible to stat/fallocate.
                let logical_cap = data
                    .len()
                    .max(node.0.reserved_end.get())
                    .div_ceil(FRAME_SIZE)
                    * FRAME_SIZE;
                (
                    data.len() as u64,
                    node.0.link_count.get(),
                    (logical_cap / 512) as u64,
                )
            }
            Contents::Symlink(target) => (target.len() as u64, node.0.link_count.get(), 0),
            Contents::Fifo => (0, node.0.link_count.get(), 0),
            Contents::Directory(dir) => (
                0,
                if node.0.link_count.get() > 0 {
                    2 + dir
                        .entries
                        .iter()
                        .filter(|entry| entry.node.0.kind == Kind::Directory)
                        .count() as u32
                } else {
                    0
                },
                0,
            ),
        };
        Ok(Metadata {
            inode: node.0.inode,
            mode: node.0.mode.get()
                | match node.0.kind {
                    Kind::File => 0o100000,
                    Kind::Directory => 0o040000,
                    Kind::Symlink => 0o120000,
                    Kind::Fifo => 0o010000,
                },
            rdev: 0,
            links,
            uid: node.0.uid.get(),
            gid: node.0.gid.get(),
            size,
            block_size: 4096,
            // Report actual payload capacity in the stat ABI's 512-byte units.
            blocks_512,
            atime: node.0.atime.get(),
            mtime: node.0.mtime.get(),
            ctime: node.0.ctime.get(),
        })
    }
    pub fn read_dir(&self, node: &Handle) -> Result<Vec<DirectoryEntry>> {
        self.validate(node)?;
        let contents = node.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let Contents::Directory(dir) = &*contents else {
            return Err(Error::NotDirectory);
        };
        let mut out = Vec::new();
        out.try_reserve_exact(dir.len() + 2)
            .map_err(|_| Error::NoMemory)?;
        out.push(DirectoryEntry {
            inode: node.0.inode,
            kind: Kind::Directory,
            name: copy_name(b".")?,
        });
        out.push(DirectoryEntry {
            inode: node.0.parent_inode.get(),
            kind: Kind::Directory,
            name: copy_name(b"..")?,
        });
        for entry in &dir.entries {
            out.push(DirectoryEntry {
                inode: entry.node.0.inode,
                kind: entry.node.0.kind,
                name: copy_name(entry.name.as_slice())?,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fs() -> RamFs {
        RamFs::new(Limits::default(), Timestamp::default()).unwrap()
    }
    #[test]
    fn rename_preserves_identity_reparents_and_keeps_replaced_handles() {
        let mut fs = fs();
        let root = fs.root();
        let dir = fs.create(&root, b"dir", Kind::Directory, 0o755).unwrap();
        let child = fs.create(&dir, b"child", Kind::Directory, 0o755).unwrap();
        assert_eq!(
            fs.rename((&root, b"dir"), (&child, b"loop"), false),
            Err(Error::Invalid)
        );
        let to = fs.create(&root, b"to", Kind::Directory, 0o755).unwrap();
        fs.rename((&dir, b"child"), (&to, b"moved"), false).unwrap();
        assert!(matches!(fs.lookup(&dir, b"child"), Err(Error::NotFound)));
        assert!(Rc::ptr_eq(&fs.lookup(&child, b"..").unwrap().0, &to.0));
        assert_eq!(
            fs.read_dir(&child).unwrap()[1].inode,
            fs.metadata(&to).unwrap().inode
        );
        let a = fs.create(&root, b"a", Kind::File, 0o600).unwrap();
        let b = fs.create(&root, b"b", Kind::File, 0o600).unwrap();
        fs.write_at(&b, 0, b"old").unwrap();
        assert_eq!(
            fs.rename((&root, b"a"), (&root, b"b"), true),
            Err(Error::Exists)
        );
        fs.rename((&root, b"a"), (&root, b"b"), false).unwrap();
        assert!(Rc::ptr_eq(&fs.lookup(&root, b"b").unwrap().0, &a.0));
        assert_eq!(fs.metadata(&b).unwrap().links, 0);
        let mut bytes = [0; 3];
        assert_eq!(fs.read_at(&b, 0, &mut bytes), Ok(3));
        assert_eq!(&bytes, b"old");
    }

    #[test]
    fn set_times_is_atomic_and_preserves_omitted_fields() {
        let mut fs = fs();
        let file = fs.create(&fs.root(), b"file", Kind::File, 0o600).unwrap();
        let now = Timestamp {
            seconds: 9,
            nanoseconds: 8,
        };
        let explicit = Timestamp {
            seconds: -4,
            nanoseconds: 5,
        };
        fs.set_times(&file, [None, Some(explicit)], now).unwrap();
        let after = fs.metadata(&file).unwrap();
        assert_eq!(
            (after.atime, after.mtime, after.ctime),
            (Timestamp::default(), explicit, now)
        );
        let invalid = Timestamp {
            seconds: 0,
            nanoseconds: 1_000_000_000,
        };
        assert_eq!(
            fs.set_times(&file, [Some(explicit), Some(invalid)], now),
            Err(Error::Invalid)
        );
        fs.set_times(&file, [None, None], Timestamp::default())
            .unwrap();
        assert_eq!(fs.metadata(&file).unwrap(), after);
    }

    #[test]
    fn canonical_shared_pages_fd_io_eof_and_last_lease() {
        let mut fs = fs();
        let root = fs.root();
        let f = fs.create(&root, b"shared", Kind::File, 0o600).unwrap();
        fs.write_at(&f, 4095, b"ab").unwrap();
        let pages = f.shared_pages(0, 12288, true).unwrap();
        assert!(!pages[0].beyond_eof() && !pages[1].beyond_eof() && pages[2].beyond_eof());
        let aliases = f.shared_pages(4096, 4096, false).unwrap();
        assert!(Rc::ptr_eq(
            pages[1].page.as_ref().unwrap(),
            aliases[0].page.as_ref().unwrap()
        ));
        pages[0].page.as_ref().unwrap().write(4095, b"X");
        let mut out = [0; 2];
        fs.read_at(&f, 4095, &mut out).unwrap();
        assert_eq!(&out, b"Xb");
        fs.write_at(&f, 4096, b"Y").unwrap();
        aliases[0].page.as_ref().unwrap().read(0, &mut out);
        assert_eq!(&out, b"Y\0");
        assert_eq!(fs.truncate(&f, 0), Err(Error::Busy));
        assert_eq!(fs.write_at(&f, 4097, b"z"), Err(Error::Busy));
        assert_eq!(fs.metadata(&f).unwrap().size, 4097);
        fs.remove(&root, b"shared", Kind::File).unwrap();
        let charge = fs.usage();
        drop(f);
        drop(pages);
        assert_eq!(fs.usage(), charge);
        drop(aliases);
        assert_eq!(
            fs.usage(),
            Usage {
                nodes: 1,
                data_capacity: 0
            }
        );
    }
    #[test]
    fn allocation_charges_quota_and_survives_canonical_mapping_without_exposing_eof() {
        let mut fs = RamFs::new(
            Limits {
                nodes: 4,
                data_capacity: 8192,
                file_bytes: 16384,
            },
            Timestamp::default(),
        )
        .unwrap();
        let root = fs.root();
        let file = fs.create(&root, b"file", Kind::File, 0o600).unwrap();
        fs.write_at(&file, 0, b"abc").unwrap();
        fs.allocate_to(&file, 4097, true).unwrap();
        let reserved = fs.usage();
        assert!(reserved.data_capacity >= 4097);
        assert_eq!(fs.metadata(&file).unwrap().size, 3);
        assert_eq!(fs.allocate_to(&file, 8193, true), Err(Error::NoSpace));
        assert_eq!(fs.usage(), reserved);

        let pages = file.shared_pages(0, 8192, true).unwrap();
        assert!(!pages[0].beyond_eof());
        assert!(pages[1].beyond_eof());
        let charged = fs.usage();
        assert_eq!(charged.data_capacity, 8192);
        assert_eq!(fs.allocate_to(&file, 4097, false), Err(Error::Busy));
        pages[0].page.as_ref().unwrap().write(4095, b"x");
        drop(pages);

        fs.write_at(&file, 4096, b"z").unwrap();
        assert_eq!(fs.usage(), charged);
        let mut end = [0xff; 2];
        assert_eq!(fs.read_at(&file, 4095, &mut end).unwrap(), 2);
        assert_eq!(&end, b"\0z");
        fs.remove(&root, b"file", Kind::File).unwrap();
        assert_eq!(fs.usage(), charged);
        drop(file);
        assert_eq!(fs.usage().data_capacity, 0);
    }

    #[test]
    fn subpage_quota_rejects_writes_and_eof_guard_clones() {
        let mut fs = RamFs::new(
            Limits {
                nodes: 4,
                data_capacity: 8,
                file_bytes: 16,
            },
            Timestamp::default(),
        )
        .unwrap();
        let root = fs.root();
        let f = fs.create(&root, b"x", Kind::File, 0o600).unwrap();
        let before = fs.usage();
        assert_eq!(fs.write_at(&f, 0, b"abc"), Err(Error::NoSpace));
        assert_eq!(fs.usage(), before);
        let eof = f.shared_pages(4096, 4096, true).unwrap();
        let inherited = eof[0].clone();
        drop(eof);
        assert_eq!(fs.truncate(&f, 1), Err(Error::Busy));
        drop(inherited);
        assert_eq!(fs.truncate(&f, 1), Err(Error::NoSpace));
    }
    #[test]
    fn shared_unmapped_length_change_zeroes_the_retained_page() {
        let mut fs = fs();
        let root = fs.root();
        let f = fs.create(&root, b"x", Kind::File, 0o600).unwrap();
        fs.write_at(&f, 0, b"abcd").unwrap();
        let p = f.shared_pages(0, 4096, true).unwrap();
        assert_eq!(unsafe { p[0].identity_address() }.0 % 4096, 0);
        assert_eq!(fs.truncate(&f, 4), Ok(()));
        drop(p);
        fs.truncate(&f, 2).unwrap();
        fs.truncate(&f, 4).unwrap();
        let mut b = [0; 4];
        fs.read_at(&f, 0, &mut b).unwrap();
        assert_eq!(&b, b"ab\0\0");
    }
    #[test]
    fn real_bytes_sparse_gap_truncate_and_overflow() {
        let mut fs = fs();
        let root = fs.root();
        let file = fs.create(&root, b"file", Kind::File, 0o640).unwrap();
        fs.write_at(&file, 4, b"abcd").unwrap();
        let mut b = [0xaa; 16];
        assert_eq!(fs.read_at(&file, 0, &mut b), Ok(8));
        assert_eq!(&b[..8], b"\0\0\0\0abcd");
        assert_eq!(b[8], 0xaa);
        fs.truncate(&file, 5).unwrap();
        fs.truncate(&file, 8).unwrap();
        fs.read_at(&file, 0, &mut b).unwrap();
        assert_eq!(&b[4..8], b"a\0\0\0");
        assert_eq!(fs.read_at(&file, u64::MAX, &mut b), Ok(0));
        assert_eq!(fs.write_at(&file, u64::MAX, b"x"), Err(Error::TooLarge));
        assert_eq!(fs.write_at(&file, u64::MAX, b""), Ok(0));
        assert_eq!(fs.metadata(&file).unwrap().mode, 0o100640);
    }
    #[test]
    fn quota_failure_preserves_pages_and_truncate_releases_them() {
        let mut fs = RamFs::new(
            Limits {
                nodes: 3,
                data_capacity: FRAME_SIZE,
                file_bytes: FRAME_SIZE * 2,
            },
            Timestamp::default(),
        )
        .unwrap();
        let root = fs.root();
        let file = fs.create(&root, b"file", Kind::File, 0o600).unwrap();
        fs.write_at(&file, 0, b"12345678").unwrap();
        let before = fs.usage();
        assert_eq!(
            fs.write_at(&file, FRAME_SIZE as u64, b"x"),
            Err(Error::NoSpace)
        );
        assert_eq!(fs.usage(), before);
        assert_eq!(fs.metadata(&file).unwrap().size, 8);
        fs.truncate(&file, 0).unwrap();
        assert_eq!(fs.usage().data_capacity, 0);
        fs.remove(&root, b"file", Kind::File).unwrap();
        assert_eq!(fs.usage().nodes, before.nodes);
        drop(file);
        assert_eq!(
            fs.usage(),
            Usage {
                nodes: 1,
                data_capacity: 0
            }
        );
    }
    #[test]
    fn open_unlink_and_same_name_recreation_have_distinct_identities() {
        let mut fs = fs();
        let root = fs.root();
        let old = fs.create(&root, b"x", Kind::File, 0o600).unwrap();
        fs.write_at(&old, 0, b"old").unwrap();
        let old_inode = fs.metadata(&old).unwrap().inode;
        fs.remove(&root, b"x", Kind::File).unwrap();
        assert_eq!(fs.metadata(&old).unwrap().links, 0);
        let new = fs.create(&root, b"x", Kind::File, 0o644).unwrap();
        assert_ne!(fs.metadata(&new).unwrap().inode, old_inode);
        fs.write_at(&old, 0, b"yes").unwrap();
        assert_eq!(fs.metadata(&new).unwrap().size, 0);
        let mut b = [0; 3];
        fs.read_at(&old, 0, &mut b).unwrap();
        assert_eq!(&b, b"yes");
    }
    #[test]
    fn node_budget_counts_unlinked_open_handles() {
        let mut fs = RamFs::new(
            Limits {
                nodes: 2,
                ..Limits::default()
            },
            Timestamp::default(),
        )
        .unwrap();
        let root = fs.root();
        let file = fs.create(&root, b"x", Kind::File, 0o600).unwrap();
        fs.remove(&root, b"x", Kind::File).unwrap();
        assert_eq!(
            fs.create(&root, b"y", Kind::File, 0o600).err(),
            Some(Error::NoSpace)
        );
        drop(file);
        assert!(fs.create(&root, b"y", Kind::File, 0o600).is_ok());
    }
    #[test]
    fn foreign_handles_and_name_errors_preserve_state() {
        let mut first = fs();
        let second = fs();
        let root = first.root();
        let other = second.root();
        assert_eq!(
            first.create(&other, b"x", Kind::File, 0o600).err(),
            Some(Error::ForeignNode)
        );
        assert_eq!(first.lookup(&root, b"/").err(), Some(Error::Invalid));
        assert_eq!(
            first.create(&root, b"..", Kind::File, 0o600).err(),
            Some(Error::Invalid)
        );
        assert_eq!(
            first.create(&root, &[b'a'; 256], Kind::File, 0o600).err(),
            Some(Error::NameTooLong)
        );
        assert_eq!(first.usage().nodes, 1);
    }
    #[test]
    fn typed_directory_removal_root_parent_and_stable_entries() {
        let mut fs = fs();
        let root = fs.root();
        assert!(Rc::ptr_eq(&fs.lookup(&root, b"..").unwrap().0, &root.0));
        let dir = fs.create(&root, b"d", Kind::Directory, 0o750).unwrap();
        let file = fs.create(&dir, b"f", Kind::File, 0o600).unwrap();
        assert_eq!(fs.remove(&root, b"d", Kind::File), Err(Error::IsDirectory));
        assert_eq!(
            fs.remove(&root, b"d", Kind::Directory),
            Err(Error::NotEmpty)
        );
        assert_eq!(fs.lookup(&file, b".").err(), Some(Error::NotDirectory));
        let entries = fs.read_dir(&dir).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[2].inode, fs.metadata(&file).unwrap().inode);
        assert_eq!(entries[2].name, b"f");
        assert_eq!(fs.metadata(&root).unwrap().links, 3);
        fs.remove(&dir, b"f", Kind::File).unwrap();
        fs.remove(&root, b"d", Kind::Directory).unwrap();
        assert_eq!(
            fs.create(&dir, b"x", Kind::File, 0o600).err(),
            Some(Error::NotFound)
        );
        assert_eq!(fs.metadata(&root).unwrap().links, 2);
    }
    #[test]
    fn explicit_clock_is_validated_and_written_to_real_node_metadata() {
        let mut fs = fs();
        let root = fs.root();
        let now = Timestamp {
            seconds: 42,
            nanoseconds: 7,
        };
        fs.set_time(now).unwrap();
        let file = fs.create(&root, b"x", Kind::File, 0o600).unwrap();
        assert_eq!(fs.metadata(&file).unwrap().ctime, now);
        assert_eq!(
            fs.set_time(Timestamp {
                seconds: 0,
                nanoseconds: 1_000_000_000
            }),
            Err(Error::Invalid)
        );
        fs.write_at(&file, 0, b"a").unwrap();
        assert_eq!(fs.metadata(&file).unwrap().mtime, now);
    }
    #[test]
    fn symlink_hard_link_and_fifo_semantics() {
        let mut fs = fs();
        let root = fs.root();
        let file = fs.create(&root, b"orig", Kind::File, 0o644).unwrap();
        assert_eq!(fs.metadata(&file).unwrap().links, 1);
        fs.link(&root, b"hard", &file).unwrap();
        assert_eq!(fs.metadata(&file).unwrap().links, 2);
        assert_eq!(fs.link(&root, b"dirlink", &root), Err(Error::Permission));
        fs.remove(&root, b"orig", Kind::File).unwrap();
        assert_eq!(fs.metadata(&file).unwrap().links, 1);
        fs.remove(&root, b"hard", Kind::File).unwrap();
        assert_eq!(fs.metadata(&file).unwrap().links, 0);

        let link = fs.create_symlink(&root, b"sym", b"target/path").unwrap();
        assert_eq!(fs.read_link(&link).unwrap(), b"target/path");
        assert_eq!(fs.metadata(&link).unwrap().mode & 0o170000, 0o120000);
        assert_eq!(fs.metadata(&link).unwrap().size, 11);
        fs.remove(&root, b"sym", Kind::File).unwrap();
        assert_eq!(fs.metadata(&link).unwrap().links, 0);

        let fifo = fs.create(&root, b"pipe", Kind::Fifo, 0o600).unwrap();
        assert_eq!(fs.metadata(&fifo).unwrap().mode & 0o170000, 0o010000);
        fs.remove(&root, b"pipe", Kind::File).unwrap();
    }

    #[test]
    fn unzeroed_exclusive_frame_pages_never_leak_stale_bytes() {
        use crate::boot::{Region, Regions};
        use crate::mm::{owned::FramePool, phys::IdentityRam, FrameAllocator};

        #[repr(align(4096))]
        struct Backing([u8; FRAME_SIZE * 4]);
        let backing =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(Backing([0xDE; FRAME_SIZE * 4])));
        let base = backing.0.as_ptr() as usize;
        let mut regions = Regions::default();
        regions
            .push(Region {
                start: base,
                end: base + backing.0.len(),
            })
            .unwrap();
        let bitmap = alloc::boxed::Box::leak(alloc::boxed::Box::new([0u64; 1]));
        let pool: &'static FramePool<'static> = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            FramePool::new(FrameAllocator::new(regions, bitmap).unwrap()),
        ));
        // SAFETY: host test backing array is 4 KiB-aligned exclusive RAM.
        let ram = unsafe { IdentityRam::new() };
        let mut fs = RamFs::with_backing(
            Limits {
                nodes: 16,
                data_capacity: FRAME_SIZE * 4,
                file_bytes: FRAME_SIZE * 4,
            },
            Timestamp::default(),
            PageSource::Frames(pool, ram),
        )
        .unwrap();
        let root = fs.root();
        let file = fs.create(&root, b"f", Kind::File, 0o600).unwrap();
        let raw = file.raw_file_node().unwrap();

        // Sequential express append allocates an unzeroed Exclusive frame;
        // only [0..1024) is written while [1024..4096) retains 0xDE poison.
        let payload = [0x42u8; 1024];
        // SAFETY: host single-threaded test; no active RefCell borrows.
        assert_eq!(
            unsafe { RawFileNode::express_write_at(raw, 0, payload.as_ptr(), payload.len()) },
            Some(1024)
        );
        // Hole write at offset 2048 must zero [1024..2048).
        fs.write_at(&file, 2048, b"XY").unwrap();
        let mut out = [0xAAu8; 2050];
        // SAFETY: host single-threaded test; disjoint output buffer.
        assert_eq!(
            unsafe { RawFileNode::express_read_at(raw, 0, out.as_mut_ptr(), out.len()) },
            Some(2050)
        );
        assert!(out[..1024].iter().all(|&b| b == 0x42));
        assert!(out[1024..2048].iter().all(|&b| b == 0));
        assert_eq!(&out[2048..2050], b"XY");

        // `shared_pages` must promote Exclusive -> Shared and zero tail [2050..4096).
        let shared = file.shared_pages(0, FRAME_SIZE, true).unwrap();
        let mut tail = [0xFFu8; FRAME_SIZE];
        shared[0].page.as_ref().unwrap().read(0, &mut tail);
        assert!(tail[2050..].iter().all(|&b| b == 0));
        drop(shared);

        // Truncate growth across a freshly allocated unzeroed page must read zero.
        fs.truncate(&file, (FRAME_SIZE + 512) as u64).unwrap();
        let mut grown = [0xBBu8; 512];
        assert_eq!(
            fs.read_at(&file, FRAME_SIZE as u64, &mut grown).unwrap(),
            512
        );
        assert!(grown.iter().all(|&b| b == 0));

        // Unlinking and dropping the handle must return all frames cleanly.
        fs.remove(&root, b"f", Kind::File).unwrap();
        drop(file);
        assert_eq!(pool.free_frames(), 4);
    }

    #[test]
    fn speculative_batch_growth_preserves_zero_invariant_blocks_and_reclaim() {
        use crate::boot::{Region, Regions};
        use crate::mm::{owned::FramePool, phys::IdentityRam, FrameAllocator};

        #[repr(align(4096))]
        struct AlignedFrames([u8; FRAME_SIZE * 40]);

        let backing = alloc::boxed::Box::leak(alloc::boxed::Box::new(AlignedFrames(
            [0xA5; FRAME_SIZE * 40],
        )));
        let base = backing.0.as_ptr() as usize;
        let mut regions = Regions::default();
        regions
            .push(Region {
                start: base,
                end: base + FRAME_SIZE * 40,
            })
            .unwrap();
        let bitmap = alloc::boxed::Box::leak(alloc::boxed::Box::new([0u64; 1]));
        let pool: &'static FramePool<'static> = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            FramePool::new(FrameAllocator::new(regions, bitmap).unwrap()),
        ));
        // SAFETY: host test backing array is 4 KiB-aligned exclusive RAM.
        let ram = unsafe { IdentityRam::new() };
        let mut fs = RamFs::with_backing(
            Limits {
                nodes: 16,
                data_capacity: 16 * 1024 * 1024,
                file_bytes: 16 * 1024 * 1024,
            },
            Timestamp::default(),
            PageSource::Frames(pool, ram),
        )
        .unwrap();
        let root = fs.root();
        let file = fs.create(&root, b"big", Kind::File, 0o600).unwrap();
        let raw = file.raw_file_node().unwrap();

        // Grow sequentially past 16 pages (64 KiB) to trigger 16-page batch growth.
        let chunk = [0x3Cu8; FRAME_SIZE];
        for i in 0..17 {
            // SAFETY: host single-threaded test; no active RefCell borrows.
            assert_eq!(
                unsafe {
                    RawFileNode::express_write_at(
                        raw,
                        (i * FRAME_SIZE) as u64,
                        chunk.as_ptr(),
                        chunk.len(),
                    )
                },
                Some(FRAME_SIZE)
            );
        }
        // Speculative growth pre-allocated 16 pages at page 17 -> 32 pages total.
        assert_eq!(pool.free_frames(), 8);
        // `stat.blocks_512` still reports exact logical 17-page size (not 32).
        let meta = fs.metadata(&file).unwrap();
        assert_eq!(meta.size, (17 * FRAME_SIZE) as u64);
        assert_eq!(meta.blocks_512, (17 * FRAME_SIZE / 512) as u64);

        // Seeking past EOF into speculative pages must zero the hole cleanly.
        fs.write_at(&file, (18 * FRAME_SIZE) as u64, b"Z").unwrap();
        let mut hole = [0xFFu8; FRAME_SIZE];
        assert_eq!(
            fs.read_at(&file, (17 * FRAME_SIZE) as u64, &mut hole)
                .unwrap(),
            FRAME_SIZE
        );
        assert!(hole.iter().all(|&b| b == 0));

        // Truncating down releases speculative pages and refunds quota/frames.
        fs.truncate(&file, FRAME_SIZE as u64).unwrap();
        assert_eq!(pool.free_frames(), 39);

        fs.remove(&root, b"big", Kind::File).unwrap();
        drop(file);
        assert_eq!(pool.free_frames(), 40);
    }

    #[test]
    fn frame_backed_ramfs_supports_more_than_256_nodes_while_heap_stays_bounded() {
        use crate::boot::{Region, Regions};
        use crate::mm::{owned::FramePool, phys::IdentityRam, FrameAllocator};
        use alloc::boxed::Box;
        use alloc::format;

        assert_eq!(
            RamFs::new(
                Limits {
                    nodes: 257,
                    ..Limits::default()
                },
                Timestamp::default(),
            )
            .err(),
            Some(Error::Invalid)
        );

        #[repr(align(4096))]
        struct AlignedFrames([u8; FRAME_SIZE * 4]);
        let backing = Box::leak(Box::new(AlignedFrames([0; FRAME_SIZE * 4])));
        let base = backing.0.as_ptr() as usize;
        let mut regions = Regions::default();
        regions
            .push(Region {
                start: base,
                end: base + FRAME_SIZE * 4,
            })
            .unwrap();
        let bitmap = Box::leak(Box::new([0u64; 1]));
        let pool: &'static FramePool<'static> = Box::leak(Box::new(FramePool::new(
            FrameAllocator::new(regions, bitmap).unwrap(),
        )));
        // SAFETY: host test backing array is 4 KiB-aligned exclusive RAM.
        let ram = unsafe { IdentityRam::new() };
        assert_eq!(
            RamFs::with_backing(
                Limits {
                    nodes: 65537,
                    ..Limits::default()
                },
                Timestamp::default(),
                PageSource::Frames(pool, ram),
            )
            .err(),
            Some(Error::Invalid)
        );
        let mut fs = RamFs::with_backing(
            Limits {
                nodes: 65536,
                data_capacity: 256 * 1024 * 1024 + 12288,
                file_bytes: 128 * 1024 * 1024,
            },
            Timestamp::default(),
            PageSource::Frames(pool, ram),
        )
        .unwrap();
        let root = fs.root();
        for i in 0..320 {
            let name = format!("f{i}");
            let h = fs
                .create(&root, name.as_bytes(), Kind::File, 0o644)
                .unwrap();
            drop(h);
        }
        assert_eq!(fs.usage().nodes, 321);
        for i in 0..320 {
            let name = format!("f{i}");
            fs.remove(&root, name.as_bytes(), Kind::File).unwrap();
        }
        assert_eq!(fs.usage().nodes, 1);
    }

    #[test]
    fn dir_hash_index_handles_growth_deletions_renames_and_open_create() {
        use alloc::format;
        let mut fs = RamFs::new(
            Limits {
                nodes: 256,
                data_capacity: 2 * 1024 * 1024,
                ..Limits::default()
            },
            Timestamp::default(),
        )
        .unwrap();
        let root = fs.root();
        // Mix short inline names (<=24B) and long heap names (>24B) past HASH_THRESHOLD.
        for i in 0..180usize {
            let name = if i % 7 == 0 {
                format!("very_long_directory_entry_name_for_hash_test_{i:04}")
            } else {
                format!("{i:04}")
            };
            let (h, created) = fs
                .open_or_create_file(&root, name.as_bytes(), true, true, false, 0o644)
                .unwrap();
            assert!(created);
            fs.write_at(&h, 0, name.as_bytes()).unwrap();
            assert_eq!(
                fs.open_or_create_file(&root, name.as_bytes(), true, true, false, 0o644)
                    .err(),
                Some(Error::Exists)
            );
        }
        // Delete every odd entry (stresses backward-shift deletion + swap_remove).
        for i in (1..180usize).step_by(2) {
            let name = if i % 7 == 0 {
                format!("very_long_directory_entry_name_for_hash_test_{i:04}")
            } else {
                format!("{i:04}")
            };
            fs.remove(&root, name.as_bytes(), Kind::File).unwrap();
            assert_eq!(
                fs.lookup(&root, name.as_bytes()).err(),
                Some(Error::NotFound)
            );
        }
        // Verify all remaining even entries still resolve with intact contents and support O_TRUNC.
        for i in (0..180usize).step_by(2) {
            let name = if i % 7 == 0 {
                format!("very_long_directory_entry_name_for_hash_test_{i:04}")
            } else {
                format!("{i:04}")
            };
            let (h, created) = fs
                .open_or_create_file(&root, name.as_bytes(), true, false, i % 4 == 0, 0o644)
                .unwrap();
            assert!(!created);
            let mut buf = [0u8; 64];
            let n = fs.read_at(&h, 0, &mut buf).unwrap();
            if i % 4 == 0 {
                assert_eq!(n, 0);
            } else {
                assert_eq!(&buf[..n], name.as_bytes());
            }
        }
        // Rename within the hashed directory (both fresh target and overwriting an existing entry).
        fs.rename((&root, b"0002"), (&root, b"renamed_0002"), false)
            .unwrap();
        assert_eq!(fs.lookup(&root, b"0002").err(), Some(Error::NotFound));
        assert!(fs.lookup(&root, b"renamed_0002").is_ok());
        fs.rename((&root, b"renamed_0002"), (&root, b"0004"), false)
            .unwrap();
        assert_eq!(
            fs.lookup(&root, b"renamed_0002").err(),
            Some(Error::NotFound)
        );
        assert!(fs.lookup(&root, b"0004").is_ok());
        // Clean up all remaining entries and verify node count returns to 1.
        let remaining = fs.read_dir(&root).unwrap();
        for entry in remaining {
            if entry.name != b"." && entry.name != b".." {
                fs.remove(&root, &entry.name, Kind::File).unwrap();
            }
        }
        assert_eq!(fs.usage().nodes, 1);
    }

    #[test]
    fn inline_single_page_file_promotes_to_multi_and_supports_express_and_shared() {
        let mut fs = RamFs::new(
            Limits {
                nodes: 16,
                data_capacity: 64 * 1024,
                file_bytes: 32 * 1024,
            },
            Timestamp::default(),
        )
        .unwrap();
        let root = fs.root();
        let h = fs.create(&root, b"small", Kind::File, 0o644).unwrap();
        let raw = h.raw_file_node().unwrap();
        // Empty -> Inline1 via express_write_at (1 KiB).
        let payload = [0x5au8; 1024];
        let written = unsafe { RawFileNode::express_write_at(raw, 0, payload.as_ptr(), 1024) };
        assert_eq!(written, Some(1024));
        assert_eq!(fs.usage().data_capacity, FRAME_SIZE);
        let (ptrs, len_ptr, cap, _) = unsafe { RawFileNode::express_meta(raw) };
        assert!(!ptrs.is_null());
        assert_eq!(unsafe { *len_ptr }, 1024);
        assert_eq!(cap, FRAME_SIZE);
        let mut out = [0u8; 1024];
        assert_eq!(
            unsafe { RawFileNode::express_read_at(raw, 0, out.as_mut_ptr(), 1024) },
            Some(1024)
        );
        assert_eq!(out, payload);
        // Shared mapping directly on Inline1 promotes the inline backing in place.
        let shared = h.shared_pages(0, FRAME_SIZE, false).unwrap();
        assert_eq!(shared.len(), 1);
        assert!(!shared[0].beyond_eof());
        drop(shared);
        // Grow from Inline1 -> Multi past 4 KiB via express_write_at.
        let second = [0xa5u8; 4096];
        assert_eq!(
            unsafe { RawFileNode::express_write_at(raw, 1024, second.as_ptr(), 4096) },
            Some(4096)
        );
        assert_eq!(fs.usage().data_capacity, 2 * FRAME_SIZE);
        let mut verify = [0u8; 5120];
        assert_eq!(fs.read_at(&h, 0, &mut verify).unwrap(), 5120);
        assert_eq!(&verify[..1024], &payload);
        assert_eq!(&verify[1024..], &second);
        // Truncate back to 0 releases all backing pages and quota.
        fs.truncate(&h, 0).unwrap();
        assert_eq!(fs.usage().data_capacity, 0);
        // Re-grow to Inline1 via fast_write_at and drop cleanly.
        assert_eq!(h.fast_write_at(0, b"ok"), Some(2));
        assert_eq!(fs.usage().data_capacity, FRAME_SIZE);
        drop(h);
        fs.remove(&root, b"small", Kind::File).unwrap();
        assert_eq!(fs.usage().data_capacity, 0);
        assert_eq!(fs.usage().nodes, 1);
    }

    #[test]
    fn cow_borrow_read_isolates_writes_and_shared_mappings_and_balances_frames() {
        use crate::boot::{Region, Regions};
        use crate::mm::{owned::FramePool, phys::IdentityRam, FrameAllocator};
        use alloc::vec;

        #[repr(C, align(4096))]
        #[derive(Clone, Copy)]
        struct AlignedPage([u8; FRAME_SIZE]);

        let backing = vec![AlignedPage([0; FRAME_SIZE]); 32];
        let start = backing.as_ptr() as usize;
        let end = start + 32 * FRAME_SIZE;
        let mut regions = Regions::default();
        regions.push(Region { start, end }).unwrap();
        let mut bitmap = [0u64; 1];
        let alloc = FrameAllocator::new(regions, &mut bitmap).unwrap();
        let pool = FramePool::new(alloc);
        let baseline = pool.free_frames();
        // SAFETY: `pool` and `backing` outlive `fs` and all borrowed `Rc`s inside the inner block.
        let pool_static: &'static FramePool<'static> =
            unsafe { &*core::ptr::from_ref(&pool).cast() };
        let ram = unsafe { IdentityRam::new() };
        let source = PageSource::Frames(pool_static, ram);
        {
            let mut fs = RamFs::with_backing(
                Limits {
                    nodes: 16,
                    data_capacity: 64 * 1024,
                    file_bytes: 32 * 1024,
                },
                Timestamp::default(),
                source,
            )
            .unwrap();
            let root = fs.root();
            let h = fs.create(&root, b"cowfile", Kind::File, 0o644).unwrap();
            let mut init = vec![0u8; 4 * FRAME_SIZE];
            for p in 0..4usize {
                init[p * FRAME_SIZE..(p + 1) * FRAME_SIZE].fill(0x20 + p as u8);
            }
            assert_eq!(fs.write_at(&h, 0, &init).unwrap(), init.len());
            let raw = h.raw_file_node().unwrap();

            // Borrow all 4 pages as COW frames.
            let mut borrowed: [Option<Rc<OwnedFrames<'static, 'static>>>; 4] = [const { None }; 4];
            assert!(unsafe { RawFileNode::try_borrow_cow_pages(raw, 0, 4, &mut borrowed) });
            assert!(borrowed.iter().all(Option::is_some));
            // `express_meta` must clear `mtime_synced` while any page is COW so pure-asm
            // writes always route to Rust COW-break.
            let (_, _, _, synced) = unsafe { RawFileNode::express_meta(raw) };
            assert!(!synced);

            // 1. Overwrite page 1 via `express_write_at` -> breaks COW.
            let patch1 = [0xaa; 64];
            assert_eq!(
                unsafe {
                    RawFileNode::express_write_at(raw, FRAME_SIZE as u64, patch1.as_ptr(), 64)
                },
                Some(64)
            );
            // 2. Overwrite page 2 via `write_at` -> breaks COW.
            assert_eq!(
                fs.write_at(&h, (2 * FRAME_SIZE) as u64, &[0xbb; 64])
                    .unwrap(),
                64
            );
            // 3. Acquire a compact `SharedFileMapping` -> breaks remaining COW pages (0 and 3).
            let shm = h.shared_mapping(0, 4 * FRAME_SIZE, true).unwrap();
            assert_eq!(shm.in_eof_pages(4), 4);
            assert!(!shm.is_beyond_eof(3));
            assert!(shm.is_beyond_eof(4));
            // Mutate page 3 via the live file (simulating shared write).
            let mut got3 = [0u8; 64];
            assert_eq!(
                fs.read_at(&h, (3 * FRAME_SIZE) as u64, &mut got3).unwrap(),
                64
            );
            assert!(got3.iter().all(|&b| b == 0x23));
            // Every previously borrowed COW `Rc` frame must still hold original bytes intact.
            for (p, slot) in borrowed.iter().enumerate() {
                let rc = slot.as_ref().unwrap();
                let slice =
                    unsafe { core::slice::from_raw_parts(rc.address().0 as *const u8, FRAME_SIZE) };
                assert!(slice.iter().all(|&b| b == 0x20 + p as u8));
            }
            drop(shm);
            drop(borrowed);
            drop(h);
            fs.remove(&root, b"cowfile", Kind::File).unwrap();
        }
        assert_eq!(pool.free_frames(), baseline);
    }
}
