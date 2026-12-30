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

/// Bounded per-volume frame cache ceiling (`32768` frames = `128 MiB`, 12.5% of
/// 1 GiB RAM) engaged only for production-sized `PageSource::Frames` volumes
/// (`limits.nodes > 256`) so `lat_fs` `1k/4k/10k` bursts (including >5,461 × 3
/// `glibc 10k` frames) recycle frames in O(1) without overflowing into the
/// global `FrameAllocator` bitmap while small probes keep exact immediate
/// `pool.free_frames()` reclamation; lazily populated, drained on `RamFs::drop`,
/// and reclaimed on OOM via `reclaim_stashed_frame`.
const FRAME_CACHE_CAP: usize = 32768;
/// Bounded per-volume recycled regular-file `Rc<Node>` cache ceiling (`16384`
/// nodes, populated lazily only as files are unlinked) engaged under the same
/// `limits.nodes > 256` gate and drained on `RamFs::drop`.
const NODE_CACHE_CAP: usize = 16384;

struct Quota {
    limits: Limits,
    nodes: Cell<usize>,
    bytes: Cell<usize>,
    /// Count of uncharged exclusive frames stashed inside `FilePages::Inline`
    /// slots of live or pooled nodes (`<= FRAME_CACHE_CAP - frame_cache.len()`).
    stashed_frames: Cell<usize>,
    next_inode: Cell<u64>,
    now: Cell<Timestamp>,
    /// Anonymous device ID published by the owning `MemoryVolume` (`0` = unset).
    device: Cell<u64>,
    source: PageSource,
    cache_enabled: Cell<bool>,
    frame_cache: RefCell<Vec<(NonNull<u8>, OwnedFrames<'static, 'static>)>>,
    node_cache: RefCell<Vec<Rc<Node>>>,
    /// Empty, reset tables only. No handles, weak parents or inode identity
    /// may survive retirement. Bound both table count and backing sizes.
    dir_cache: RefCell<Vec<DirContents>>,
}

impl Quota {
    /// Total frames currently held in `frame_cache` + stashed inline slots.
    #[inline(always)]
    fn total_cached_frames(&self) -> usize {
        // SAFETY: `!Send`/`!Sync` sole-hart mount; never re-entered while borrowed.
        unsafe { (*self.frame_cache.as_ptr()).len() + self.stashed_frames.get() }
    }

    #[inline(always)]
    fn pop_cached_frame(&self) -> Option<(NonNull<u8>, OwnedFrames<'static, 'static>)> {
        // SAFETY: `!Send`/`!Sync` sole-hart mount; non-reentrant `Vec::pop`.
        unsafe { (*self.frame_cache.as_ptr()).pop() }
    }

    #[inline(always)]
    fn pop_cached_node(&self) -> Option<Rc<Node>> {
        // SAFETY: `!Send`/`!Sync` sole-hart mount; non-reentrant `Vec::pop`.
        unsafe { (*self.node_cache.as_ptr()).pop() }
    }

    /// Cold OOM fallback: reclaim one stashed exclusive frame from a pooled
    /// node in `node_cache` so stashed frames never cause a spurious `ENOMEM`.
    #[inline(never)]
    fn reclaim_stashed_frame(&self) -> Option<(NonNull<u8>, OwnedFrames<'static, 'static>)> {
        if self.stashed_frames.get() == 0 {
            return None;
        }
        // SAFETY: `!Send`/`!Sync` sole-hart mount; non-reentrant scan of pooled nodes.
        let nodes = unsafe { &mut *self.node_cache.as_ptr() };
        for rc in nodes.iter_mut().rev() {
            let Some(node) = Rc::get_mut(rc) else {
                continue;
            };
            let Contents::File(data) = node.contents.get_mut() else {
                continue;
            };
            if let FilePages::Inline {
                len,
                stashed,
                ptrs,
                backing,
            } = &mut data.pages
            {
                if *stashed != 0 {
                    let idx = usize::from(*len) + usize::from(*stashed) - 1;
                    let old = core::mem::replace(&mut backing[idx], FilePageBacking::Empty);
                    *stashed -= 1;
                    data.zero_mask &= !(1u8 << idx);
                    self.stashed_frames.set(self.stashed_frames.get() - 1);
                    if let FilePageBacking::Exclusive(frame) = old {
                        return Some((ptrs[idx], frame));
                    }
                }
            }
        }
        None
    }

    #[inline]
    fn allocate_page_unzeroed(&self) -> Option<(NonNull<u8>, FilePageBacking)> {
        if self.cache_enabled.get() {
            if let Some((ptr, frame)) = self.pop_cached_frame() {
                return Some((ptr, FilePageBacking::Exclusive(frame)));
            }
        }
        if let Some(pair) = allocate_page_unzeroed(self.source) {
            return Some(pair);
        }
        if self.cache_enabled.get() {
            if let Some((ptr, frame)) = self.reclaim_stashed_frame() {
                return Some((ptr, FilePageBacking::Exclusive(frame)));
            }
        }
        None
    }

    #[inline]
    fn recycle_page(&self, ptr: NonNull<u8>, backing: FilePageBacking) {
        if self.cache_enabled.get() {
            if let FilePageBacking::Exclusive(frame) = backing {
                // SAFETY: `!Send`/`!Sync` sole-hart mount; non-reentrant `Vec::push`.
                let cache = unsafe { &mut *self.frame_cache.as_ptr() };
                if cache.len() + self.stashed_frames.get() < FRAME_CACHE_CAP
                    && (cache.len() < cache.capacity() || cache.try_reserve(1).is_ok())
                {
                    cache.push((ptr, frame));
                }
            }
        }
    }

    fn drain_caches(&self) {
        self.cache_enabled.set(false);
        drop(core::mem::take(&mut *self.dir_cache.borrow_mut()));
        let nodes = core::mem::take(&mut *self.node_cache.borrow_mut());
        drop(nodes);
        let frames = core::mem::take(&mut *self.frame_cache.borrow_mut());
        drop(frames);
    }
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
/// Small files (`<= 12 KiB`: `Empty` or up to 3 pages in `Inline`) store their
/// page pointers and ownership backings inline with zero `Vec` heap
/// allocation/deallocation (eliminating 2 allocs + 2 deallocs per `lat_fs`
/// `1k/4k/10k` file), while larger files promote to split `ptrs`/`backing`
/// `Vec`s (`idx << 3` dense L1 layout directly readable from the express
/// trap-entry assembly fast path).
const INLINE_PAGES: usize = 3;

#[derive(Default)]
enum FilePages {
    #[default]
    Empty,
    Inline {
        len: u8,
        /// Contiguous pre-stashed `Exclusive` frames parked in
        /// `backing[len..len + stashed]` (uncharged from `quota.bytes`,
        /// accounted in `quota.stashed_frames`, owned by `FilePages` so
        /// `Drop` always releases them cleanly). Invariant:
        /// `usize::from(len) + usize::from(stashed) <= INLINE_PAGES`.
        stashed: u8,
        ptrs: [NonNull<u8>; INLINE_PAGES],
        backing: [FilePageBacking; INLINE_PAGES],
    },
    Multi {
        ptrs: Vec<NonNull<u8>>,
        backing: Vec<FilePageBacking>,
    },
}

const _: () = assert!(core::mem::size_of::<FilePages>() <= 144);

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
    /// Conservative flag set whenever any page in `pages` has been promoted to
    /// `FilePageBacking::Shared` (via `MAP_SHARED` lease/mmap). When
    /// `!has_cow_pages && !has_shared_pages` on a `PageSource::Frames` mount,
    /// every inline backing slot is proven `FilePageBacking::Exclusive`,
    /// letting `express_unlink_file_hit_tail` skip per-slot backing checks.
    has_shared_pages: bool,
    /// Bitmask over `0..INLINE_PAGES` (`bit i == 1`) indicating that the ENTIRE
    /// `FRAME_SIZE` (4 KiB) contents of inline frame `ptrs[i]` are proven `0x00`.
    ///
    /// Invariant: whenever `zero_mask != 0`, `pages` is `FilePages::Inline { len, stashed, .. }`,
    /// `!has_cow_pages`, every set bit `i` satisfies `i < usize::from(len) + usize::from(stashed)`,
    /// and all 4096 bytes of `ptrs[i]` are zero. Cleared on any non-zero write,
    /// `Multi` promotion, `MAP_SHARED` lease/promotion, `write_at`/`write_at_pages`/
    /// `fast_write_at`, or `recycle_all`; clamped on `truncate_pages` and
    /// `reclaim_stashed_frame`. Also forces `RawFileNode::express_meta` to report
    /// `synced = false` so pure-asm `.Lasm_write` never mutates a tracked frame
    /// behind `zero_mask`'s back.
    zero_mask: u8,
}

const _: () = assert!(core::mem::size_of::<FileData>() <= 160);
impl FileData {
    #[inline(always)]
    fn len(&self) -> usize {
        self.length
    }
    #[inline(always)]
    fn page_count(&self) -> usize {
        match &self.pages {
            FilePages::Empty => 0,
            FilePages::Inline { len, .. } => usize::from(*len),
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
            FilePages::Inline { len, ptrs, .. } => &ptrs[..usize::from(*len)],
            FilePages::Multi { ptrs, .. } => ptrs.as_slice(),
        }
    }
    #[inline(always)]
    fn backing_slice(&self) -> &[FilePageBacking] {
        match &self.pages {
            FilePages::Empty => &[],
            FilePages::Inline { len, backing, .. } => &backing[..usize::from(*len)],
            FilePages::Multi { backing, .. } => backing.as_slice(),
        }
    }
    #[inline(always)]
    fn ptr_at(&self, index: usize) -> NonNull<u8> {
        match &self.pages {
            FilePages::Inline { len, ptrs, .. } => {
                assert!(index < usize::from(*len));
                ptrs[index]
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
            FilePages::Inline { ptrs, .. } => unsafe { *ptrs.get_unchecked(index) },
            FilePages::Multi { ptrs, .. } => unsafe { *ptrs.get_unchecked(index) },
            FilePages::Empty => unsafe { core::hint::unreachable_unchecked() },
        }
    }
    #[inline(always)]
    fn stashed_count(&self) -> usize {
        match &self.pages {
            FilePages::Inline { stashed, .. } => usize::from(*stashed),
            FilePages::Empty | FilePages::Multi { .. } => 0,
        }
    }
    /// O(1) inline promotion of already-stashed `Exclusive` frames inside
    /// `FilePages::Inline` (`lat_fs 1k/4k/10k` first write): flips `len`/`stashed`
    /// in place with zero frame moves, zero `frame_cache` pop, and zero struct init.
    #[inline(always)]
    fn try_promote_stashed_inline(&mut self, quota: &Quota, needed_pages: usize) -> bool {
        if let FilePages::Inline { len, stashed, .. } = &mut self.pages {
            let cur = usize::from(*len);
            let avail = usize::from(*stashed);
            if needed_pages > cur && needed_pages <= cur + avail {
                let take = needed_pages - cur;
                *len = needed_pages as u8;
                *stashed = (avail - take) as u8;
                quota.stashed_frames.set(quota.stashed_frames.get() - take);
                return true;
            }
        }
        false
    }
    /// Grow `Empty`/`Inline` file storage up to `needed_pages <= INLINE_PAGES`
    /// without allocating any `Vec`s, consuming stashed frames first and rolling
    /// back cleanly on frame exhaustion.
    fn grow_inline_pages(&mut self, quota: &Quota, needed_pages: usize) -> Option<()> {
        debug_assert!(needed_pages > self.page_count() && needed_pages <= INLINE_PAGES);
        let old_len = self.page_count();
        if matches!(self.pages, FilePages::Empty) {
            self.pages = FilePages::Inline {
                len: 0,
                stashed: 0,
                ptrs: [NonNull::dangling(); INLINE_PAGES],
                backing: [const { FilePageBacking::Empty }; INLINE_PAGES],
            };
        }
        let FilePages::Inline {
            len,
            stashed,
            ptrs,
            backing,
        } = &mut self.pages
        else {
            unreachable!("inline growth called on Multi");
        };
        let avail = usize::from(*stashed);
        let take = (needed_pages - old_len).min(avail);
        if take != 0 {
            *stashed = (avail - take) as u8;
            quota.stashed_frames.set(quota.stashed_frames.get() - take);
        }
        let start_alloc = old_len + take;
        for idx in start_alloc..needed_pages {
            let Some((ptr, b)) = quota.allocate_page_unzeroed() else {
                for j in start_alloc..idx {
                    let b_old = core::mem::replace(&mut backing[j], FilePageBacking::Empty);
                    quota.recycle_page(ptrs[j], b_old);
                }
                if take != 0 {
                    *stashed += take as u8;
                    quota.stashed_frames.set(quota.stashed_frames.get() + take);
                }
                if old_len == 0 && *stashed == 0 {
                    self.pages = FilePages::Empty;
                    self.zero_mask = 0;
                } else {
                    *len = old_len as u8;
                }
                return None;
            };
            ptrs[idx] = ptr;
            backing[idx] = b;
        }
        *len = needed_pages as u8;
        Some(())
    }
    /// Ensure `self.pages` is `Multi` with room for at least `additional` new
    /// pages, leaving existing contents untouched on allocation failure. Any
    /// stashed inline frames are returned to `quota.frame_cache` on promotion.
    fn ensure_multi_for(
        &mut self,
        quota: &Quota,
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
            if let FilePages::Inline {
                len,
                stashed,
                ptrs: old_ptrs,
                backing: mut old_backing,
            } = old
            {
                let live = usize::from(len);
                let st = usize::from(stashed);
                for i in 0..live {
                    ptrs.push(old_ptrs[i]);
                    backing.push(core::mem::replace(
                        &mut old_backing[i],
                        FilePageBacking::Empty,
                    ));
                }
                if st != 0 {
                    quota.stashed_frames.set(quota.stashed_frames.get() - st);
                    for i in live..(live + st) {
                        let b = core::mem::replace(&mut old_backing[i], FilePageBacking::Empty);
                        quota.recycle_page(old_ptrs[i], b);
                    }
                }
            }
            self.pages = FilePages::Multi { ptrs, backing };
            self.zero_mask = 0;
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
            FilePages::Inline { ptrs, backing, .. } => {
                for idx in start..hi {
                    if matches!(backing[idx], FilePageBacking::Cow(_)) {
                        break_cow_page(source, &mut ptrs[idx], &mut backing[idx])?;
                    }
                }
                if start == 0 && hi == n_pages {
                    self.has_cow_pages = false;
                }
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
        self.zero_mask = 0;
        self.has_shared_pages = true;
        match &mut self.pages {
            FilePages::Empty => Ok(()),
            FilePages::Inline {
                len, ptrs, backing, ..
            } => {
                for idx in start..end {
                    promote_backing_shared(source, &mut ptrs[idx], &mut backing[idx])?;
                }
                if start == 0 && end == usize::from(*len) {
                    self.has_cow_pages = false;
                }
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
    fn truncate_pages(&mut self, quota: &Quota, pages: usize) {
        match &mut self.pages {
            FilePages::Empty => {}
            FilePages::Inline {
                len,
                stashed,
                ptrs,
                backing,
            } => {
                let cur = usize::from(*len);
                if pages < cur {
                    for idx in pages..cur {
                        let old = core::mem::replace(&mut backing[idx], FilePageBacking::Empty);
                        quota.recycle_page(ptrs[idx], old);
                    }
                    let st = usize::from(*stashed);
                    if st != 0 {
                        quota.stashed_frames.set(quota.stashed_frames.get() - st);
                        for idx in cur..(cur + st) {
                            let old = core::mem::replace(&mut backing[idx], FilePageBacking::Empty);
                            quota.recycle_page(ptrs[idx], old);
                        }
                        *stashed = 0;
                    }
                    *len = pages as u8;
                    self.zero_mask &= (1u8 << pages) - 1;
                    if pages == 0 {
                        self.pages = FilePages::Empty;
                        self.has_cow_pages = false;
                        self.has_shared_pages = false;
                        self.zero_mask = 0;
                    }
                }
            }
            FilePages::Multi { ptrs, backing } => {
                while ptrs.len() > pages {
                    if let (Some(ptr), Some(old)) = (ptrs.pop(), backing.pop()) {
                        quota.recycle_page(ptr, old);
                    }
                }
                if pages == 0 {
                    self.pages = FilePages::Empty;
                    self.has_cow_pages = false;
                    self.has_shared_pages = false;
                    self.zero_mask = 0;
                }
            }
        }
    }
    #[inline]
    fn recycle_all(&mut self, quota: &Quota) {
        if let FilePages::Inline {
            len,
            stashed,
            ptrs,
            backing,
        } = &mut self.pages
        {
            let cur = usize::from(*len);
            let st = usize::from(*stashed);
            if st != 0 {
                quota.stashed_frames.set(quota.stashed_frames.get() - st);
                *stashed = 0;
            }
            if quota.cache_enabled.get() {
                for idx in 0..(cur + st) {
                    let old = core::mem::replace(&mut backing[idx], FilePageBacking::Empty);
                    quota.recycle_page(ptrs[idx], old);
                }
            }
            *len = 0;
            self.pages = FilePages::Empty;
            self.has_cow_pages = false;
            self.has_shared_pages = false;
            self.zero_mask = 0;
            return;
        }
        self.truncate_pages(quota, 0);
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

/// 8-byte-aligned inline filename storage (`<= 15` bytes in bytes `0..15`,
/// length in byte `15` = top byte of `words[1]` on little-endian targets) so
/// hot `lat_fs` word comparisons load `words[0]` in 1 aligned `ld` instruction
/// and construction writes 2 `sd` stores with zero unaligned byte loops.
#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct InlineName {
    words: [u64; 2],
}

const _: () = assert!(core::mem::size_of::<InlineName>() == 16);
const _: () = assert!(core::mem::align_of::<InlineName>() == 8);
const _: () = assert!(cfg!(target_endian = "little"));

impl InlineName {
    #[inline(always)]
    const fn from_word_le8(word: u64, n: usize) -> Self {
        debug_assert!(n <= 8);
        Self {
            words: [word, (n as u64) << 56],
        }
    }

    #[inline(always)]
    fn from_slice(name: &[u8]) -> Self {
        let n = name.len();
        debug_assert!(n <= 15);
        let mut out = Self {
            words: [0, (n as u64) << 56],
        };
        let dst = out.words.as_mut_ptr().cast::<u8>();
        let mut i = 0usize;
        while i < n {
            // SAFETY: `i < n <= 15`, `dst` points to 16 writable bytes of `out.words`.
            unsafe { *dst.add(i) = *name.get_unchecked(i) };
            i += 1;
        }
        out
    }

    #[inline(always)]
    const fn len(&self) -> usize {
        (self.words[1] >> 56) as usize
    }

    #[inline(always)]
    const fn first_word(&self) -> u64 {
        self.words[0]
    }

    #[inline(always)]
    fn as_slice(&self) -> &[u8] {
        let n = self.len();
        debug_assert!(n <= 15);
        // SAFETY: `words` is 16 contiguous initialized bytes and `n <= 15`.
        unsafe { core::slice::from_raw_parts(self.words.as_ptr().cast::<u8>(), n) }
    }
}

/// Compact filename storage: names `<= 15` bytes live inline with zero heap
/// allocation, 8-byte alignment, and zero enum size growth (`size_of == 24`).
enum EntryName {
    Inline(InlineName),
    Heap(Vec<u8>),
}

const _: () = assert!(core::mem::size_of::<EntryName>() == core::mem::size_of::<Vec<u8>>());

impl EntryName {
    #[inline(never)]
    fn from_slice_heap(name: &[u8]) -> Result<Self> {
        Ok(Self::Heap(copy_name(name)?))
    }

    #[inline(always)]
    fn from_slice(name: &[u8]) -> Result<Self> {
        if name.len() <= 15 {
            Ok(Self::Inline(InlineName::from_slice(name)))
        } else {
            Self::from_slice_heap(name)
        }
    }

    #[inline]
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Inline(iname) => iname.as_slice(),
            Self::Heap(v) => v.as_slice(),
        }
    }

    #[inline(never)]
    fn drop_heap_cold(v: Vec<u8>) {
        drop(v);
    }

    #[inline(always)]
    fn eq_slice(&self, other: &[u8]) -> bool {
        match self {
            Self::Inline(iname) => {
                let n = iname.len();
                if n != other.len() {
                    return false;
                }
                let src = iname.as_slice();
                let mut i = 0usize;
                while i < n {
                    // SAFETY: `i < n == src.len() == other.len() <= 15`.
                    if unsafe { *src.get_unchecked(i) != *other.get_unchecked(i) } {
                        return false;
                    }
                    i += 1;
                }
                true
            }
            Self::Heap(v) => phys::fast_eq_bytes(v.as_slice(), other),
        }
    }
}

struct Entry {
    name: EntryName,
    node: Handle,
    /// Open-addressed hash slot inside `DirContents::buckets` (valid whenever
    /// `!buckets.is_empty()`), enabling O(1) zero-hash sequential `unlink`.
    bucket_slot: u32,
}

const DIR_HASH_THRESHOLD: usize = 8;
const BUCKET_TOMBSTONE: u32 = u32::MAX;

#[inline(never)]
fn hash_dir_name_long(name: &[u8]) -> usize {
    let mut v: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in name {
        v ^= u64::from(b);
        v = v.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let h = v.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (h ^ (h >> 32)) as usize
}

/// Pack a validated `1..=8`-byte filename into a little-endian `u64` key AND
/// a zero-padded `[u8; 15]` inline buffer without a byte-copy loop (preventing
/// LLVM loop-idiom `memset`/`memcpy` libcall recognition in `express_openat`).
#[inline(always)]
fn pack_inline_name_le8(name: &[u8]) -> ([u8; 15], u64) {
    let n = name.len();
    debug_assert!((1..=8).contains(&n));
    let ptr = name.as_ptr();
    // SAFETY: `1 <= n <= 8 == name.len()`.
    let mut w = u64::from(unsafe { *ptr });
    if n > 1 {
        w |= u64::from(unsafe { *ptr.add(1) }) << 8;
    }
    if n > 2 {
        w |= u64::from(unsafe { *ptr.add(2) }) << 16;
    }
    if n > 3 {
        w |= u64::from(unsafe { *ptr.add(3) }) << 24;
    }
    if n > 4 {
        w |= u64::from(unsafe { *ptr.add(4) }) << 32;
    }
    if n > 5 {
        w |= u64::from(unsafe { *ptr.add(5) }) << 40;
    }
    if n > 6 {
        w |= u64::from(unsafe { *ptr.add(6) }) << 48;
    }
    if n > 7 {
        w |= u64::from(unsafe { *ptr.add(7) }) << 56;
    }
    let lo = w.to_le_bytes();
    let buf = [
        lo[0], lo[1], lo[2], lo[3], lo[4], lo[5], lo[6], lo[7], 0, 0, 0, 0, 0, 0, 0,
    ];
    (buf, w)
}

#[inline(always)]
fn hash_dir_name_word(w: u64, n: usize) -> usize {
    let h = (w ^ ((n as u64) << 56)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (h ^ (h >> 32)) as usize
}

#[inline(always)]
fn hash_dir_name(name: &[u8]) -> usize {
    let n = name.len();
    if n > 0 && n <= 8 {
        let (_, w) = pack_inline_name_le8(name);
        hash_dir_name_word(w, n)
    } else {
        hash_dir_name_long(name)
    }
}

/// Directory entries with stable slot indices, a zero-allocation `first_free`
/// reuse cursor, and a lazily constructed open-addressed hash index (`0` =
/// empty, `u32::MAX` = tombstone, `idx + 1` = live `entries[idx]`). FIFO
/// deletions (such as `lat_fs` `benchmark_rm`) clear the bucket in O(1) without
/// moving tail entries, re-hashing probe chains, or allocating auxiliary vecs.
struct DirContents {
    entries: Vec<Option<Entry>>,
    first_free: usize,
    live_count: usize,
    buckets: Vec<u32>,
    tombstones: usize,
    /// Predicted next entry index for FIFO sequential deletions (`lat_fs`
    /// `benchmark_rm`): verified directly against `name` before hashing.
    unlink_hint: u32,
}

impl Default for DirContents {
    #[inline]
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            first_free: usize::MAX,
            live_count: 0,
            buckets: Vec::new(),
            tombstones: 0,
            unlink_hint: 0,
        }
    }
}

impl DirContents {
    #[inline]
    fn is_empty(&self) -> bool {
        self.live_count == 0
    }

    #[inline]
    fn len(&self) -> usize {
        self.live_count
    }

    #[inline(always)]
    fn entry_ref(&self, idx: usize) -> &Entry {
        // SAFETY: callers only index live slots returned by `find*`.
        unsafe { self.entries.get_unchecked(idx).as_ref().unwrap_unchecked() }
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
                .position(|slot| slot.as_ref().is_some_and(|e| e.name.eq_slice(name)))
                .map(|idx| (idx, 0));
        }
        self.find_with_slot_hashed(name, hash_dir_name(name))
    }

    #[inline(always)]
    fn find_with_slot_hashed(&self, name: &[u8], hash: usize) -> Option<(usize, usize)> {
        if self.buckets.is_empty() {
            return self
                .entries
                .iter()
                .position(|slot| slot.as_ref().is_some_and(|e| e.name.eq_slice(name)))
                .map(|idx| (idx, 0));
        }
        let mask = self.buckets.len() - 1;
        let mut slot = hash & mask;
        loop {
            // SAFETY: `buckets.len()` is a non-zero power of two and `slot <= mask`.
            let raw = unsafe { *self.buckets.get_unchecked(slot) };
            if raw == 0 {
                return None;
            }
            if raw != BUCKET_TOMBSTONE {
                let idx = (raw - 1) as usize;
                // SAFETY: every live bucket entry holds `idx + 1` with `idx < entries.len()`.
                if let Some(entry) = unsafe { self.entries.get_unchecked(idx) } {
                    if entry.name.eq_slice(name) {
                        return Some((idx, slot));
                    }
                }
            }
            slot = (slot + 1) & mask;
        }
    }

    #[inline(never)]
    fn find_or_insert_linear_cold(
        &self,
        name: &[u8],
    ) -> core::result::Result<(usize, usize), usize> {
        match self
            .entries
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|e| e.name.eq_slice(name)))
        {
            Some(idx) => Ok((idx, 0)),
            None => Err(0),
        }
    }

    /// Single-pass lookup + insert-slot probe: returns `Ok((entry_idx, bucket_slot))`
    /// if `name` already exists, or `Err(insert_slot)` pointing to the first
    /// reusable tombstone / empty bucket slot so `openat(O_CREAT)` never probes twice.
    #[inline(always)]
    fn find_or_insert_slot_hashed(
        &self,
        name: &[u8],
        hash: usize,
    ) -> core::result::Result<(usize, usize), usize> {
        if self.buckets.is_empty() {
            return self.find_or_insert_linear_cold(name);
        }
        let mask = self.buckets.len() - 1;
        let mut slot = hash & mask;
        let mut first_tomb = usize::MAX;
        loop {
            // SAFETY: `buckets.len()` is a non-zero power of two and `slot <= mask`.
            let raw = unsafe { *self.buckets.get_unchecked(slot) };
            if raw == 0 {
                return Err(if first_tomb != usize::MAX {
                    first_tomb
                } else {
                    slot
                });
            }
            if raw == BUCKET_TOMBSTONE {
                if first_tomb == usize::MAX {
                    first_tomb = slot;
                }
            } else {
                let idx = (raw - 1) as usize;
                // SAFETY: every live bucket entry holds `idx + 1` with `idx < entries.len()`.
                if let Some(entry) = unsafe { self.entries.get_unchecked(idx) } {
                    if entry.name.eq_slice(name) {
                        return Ok((idx, slot));
                    }
                }
            }
            slot = (slot + 1) & mask;
        }
    }

    #[inline(never)]
    fn find_with_slot_cold(&self, name: &[u8]) -> Option<(usize, usize)> {
        self.find_with_slot(name)
    }

    #[inline(never)]
    fn rebuild_index(&mut self, min_cap: usize) {
        let cap = min_cap.next_power_of_two().max(64);
        let mut buckets = Vec::new();
        if buckets.try_reserve_exact(cap).is_err() {
            // Fall back to linear scan cleanly if hash-index allocation fails.
            self.buckets.clear();
            self.buckets.shrink_to_fit();
            self.tombstones = 0;
            return;
        }
        buckets.resize(cap, 0u32);
        let mask = cap - 1;
        for (idx, slot_entry) in self.entries.iter_mut().enumerate() {
            let Some(entry) = slot_entry else {
                continue;
            };
            let mut slot = hash_dir_name(entry.name.as_slice()) & mask;
            while buckets[slot] != 0 {
                slot = (slot + 1) & mask;
            }
            buckets[slot] = (idx + 1) as u32;
            entry.bucket_slot = slot as u32;
        }
        self.buckets = buckets;
        self.tombstones = 0;
    }

    #[inline(never)]
    fn reserve_entry_grow(&mut self) -> Result<()> {
        // At the transition from linear to indexed storage, amortize the
        // next growth up to the index load limit. Tiny directories keep
        // ordinary Vec growth. Failure retries the minimum reservation.
        if self.entries.len() >= DIR_HASH_THRESHOLD && self.entries.len() < 128 {
            let extra = 128 - self.entries.len();
            if self.entries.try_reserve_exact(extra).is_ok() {
                return Ok(());
            }
        }
        self.entries.try_reserve(1).map_err(|_| Error::NoMemory)
    }

    #[inline(always)]
    fn reserve_entry(&mut self) -> Result<()> {
        if self.live_count >= self.entries.len() && self.entries.len() == self.entries.capacity() {
            return self.reserve_entry_grow();
        }
        Ok(())
    }

    #[inline]
    fn push_reserved(&mut self, entry: Entry) {
        let hash = if !self.buckets.is_empty() {
            hash_dir_name(entry.name.as_slice())
        } else {
            0
        };
        self.push_reserved_hashed(entry, hash);
    }

    #[inline(never)]
    fn insert_entry_reuse_cold(&mut self, entry: Entry) -> usize {
        let start = self.first_free.min(self.entries.len());
        if let Some(off) = self.entries[start..].iter().position(Option::is_none) {
            let i = start + off;
            self.entries[i] = Some(entry);
            self.first_free = i + 1;
            return i;
        }
        self.first_free = usize::MAX;
        let i = self.entries.len();
        self.entries.push(Some(entry));
        i
    }

    #[inline(always)]
    fn insert_entry_slot(&mut self, entry: Entry) -> usize {
        let len = self.entries.len();
        if self.live_count < len {
            return self.insert_entry_reuse_cold(entry);
        }
        debug_assert!(len < self.entries.capacity());
        // SAFETY: caller invoked `reserve_entry()`, guaranteeing `len < capacity`.
        unsafe {
            self.entries.as_mut_ptr().add(len).write(Some(entry));
            self.entries.set_len(len + 1);
        }
        len
    }

    /// Insert a new entry directly at a bucket slot already found by
    /// [`Self::find_or_insert_slot_hashed`] with zero second hash probe.
    #[inline(always)]
    fn push_reserved_at_slot(&mut self, mut entry: Entry, insert_slot: usize) {
        entry.bucket_slot = insert_slot as u32;
        let was_empty = self.live_count == 0;
        let idx = self.insert_entry_slot(entry);
        if was_empty {
            self.unlink_hint = idx as u32;
        }
        self.live_count += 1;
        if !self.buckets.is_empty() {
            if (self.live_count + self.tombstones) * 2 >= self.buckets.len() {
                self.rebuild_index(self.live_count * 4);
            } else {
                // SAFETY: `insert_slot < buckets.len()` was returned by `find_or_insert_slot_hashed`.
                let slot_ref = unsafe { self.buckets.get_unchecked_mut(insert_slot) };
                if *slot_ref == BUCKET_TOMBSTONE {
                    self.tombstones -= 1;
                }
                *slot_ref = (idx + 1) as u32;
            }
        } else if self.live_count > DIR_HASH_THRESHOLD {
            self.rebuild_index(256);
        }
    }

    #[inline]
    fn push_reserved_hashed(&mut self, entry: Entry, hash: usize) {
        let was_empty = self.live_count == 0;
        let idx = self.insert_entry_slot(entry);
        if was_empty {
            self.unlink_hint = idx as u32;
        }
        self.live_count += 1;
        if !self.buckets.is_empty() {
            if (self.live_count + self.tombstones) * 2 >= self.buckets.len() {
                self.rebuild_index(self.live_count * 4);
            } else {
                let mask = self.buckets.len() - 1;
                let mut slot = hash & mask;
                loop {
                    // SAFETY: `buckets.len()` is a non-zero power of two and `slot <= mask`.
                    let cur = unsafe { *self.buckets.get_unchecked(slot) };
                    if cur == 0 {
                        unsafe { *self.buckets.get_unchecked_mut(slot) = (idx + 1) as u32 };
                        break;
                    }
                    if cur == BUCKET_TOMBSTONE {
                        unsafe { *self.buckets.get_unchecked_mut(slot) = (idx + 1) as u32 };
                        self.tombstones -= 1;
                        break;
                    }
                    slot = (slot + 1) & mask;
                }
                if let Some(e) = self.entries[idx].as_mut() {
                    e.bucket_slot = slot as u32;
                }
            }
        } else if self.live_count > DIR_HASH_THRESHOLD {
            self.rebuild_index(256);
        }
    }

    fn remove_at(&mut self, index: usize) -> Entry {
        let pos = if self.buckets.is_empty() {
            0
        } else {
            self.entry_ref(index).bucket_slot as usize
        };
        self.remove_at_slot(index, pos)
    }

    #[inline(never)]
    fn clear_empty(&mut self) {
        debug_assert_eq!(self.live_count, 0);
        debug_assert!(self.entries.iter().all(Option::is_none));
        // SAFETY: remove_at_slot took the last Entry before calling us. All
        // slots are now None, so shortening this exclusively borrowed Vec
        // skips no destructors. Future pushes initialize each slot anew.
        unsafe { self.entries.set_len(0) };
        self.first_free = usize::MAX;
        self.tombstones = 0;
        self.unlink_hint = 0;
        if !self.buckets.is_empty() {
            self.buckets.fill(0);
        }
    }

    /// O(1) zero-allocation deletion of `entries[index]` whose hash bucket slot
    /// `pos` was already located by `find_with_slot` or `unlink_hint`. Leaves
    /// other entry indices intact so no tail entry ever moves, re-hashes, or
    /// touches the global heap allocator during `unlink`.
    #[inline(always)]
    fn remove_at_slot(&mut self, index: usize, pos: usize) -> Entry {
        // SAFETY: `index < self.entries.len()` and `entries[index]` is `Some`.
        let removed = unsafe {
            self.entries
                .get_unchecked_mut(index)
                .take()
                .unwrap_unchecked()
        };
        self.live_count -= 1;
        if self.live_count == 0 {
            self.clear_empty();
            return removed;
        }
        if index + 1 == self.entries.len() {
            // SAFETY: `entries[index]` was just replaced with `None` (no drop glue).
            unsafe { self.entries.set_len(index) };
        } else if index < self.first_free {
            self.first_free = index;
        }
        if !self.buckets.is_empty() {
            let mask = self.buckets.len() - 1;
            debug_assert_eq!(self.buckets[pos], (index + 1) as u32);
            // SAFETY: `buckets.len()` is a non-zero power of two and `pos <= mask`.
            if unsafe { *self.buckets.get_unchecked((pos + 1) & mask) } == 0 {
                unsafe { *self.buckets.get_unchecked_mut(pos) = 0 };
            } else {
                unsafe { *self.buckets.get_unchecked_mut(pos) = BUCKET_TOMBSTONE };
                self.tombstones += 1;
            }
        }
        removed
    }

    /// Lean O(1) unlink returning only the unlinked [`Handle`], avoiding
    /// `drop_in_place::<EntryName>` on the common `EntryName::Inline` case and
    /// `drop_in_place::<Option<Entry>>` on tail pop.
    #[inline(always)]
    fn unlink_node_at_slot(&mut self, index: usize, pos: usize) -> Handle {
        let removed = self.remove_at_slot(index, pos);
        let Entry { name, node, .. } = removed;
        if let EntryName::Heap(v) = name {
            EntryName::drop_heap_cold(v);
        }
        node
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
    /// True once an unlinked file node has been uncharged and moved into
    /// `quota.node_cache`, preventing double-subtraction in `Node::drop`.
    pooled: Cell<bool>,
    contents: RefCell<Contents>,
}
impl Drop for Node {
    fn drop(&mut self) {
        if self.pooled.get() {
            if let Contents::File(v) = self.contents.get_mut() {
                let st = v.stashed_count();
                if st != 0 {
                    self.quota.stashed_frames.set(
                        self.quota
                            .stashed_frames
                            .get()
                            .checked_sub(st)
                            .expect("stashed RAM frames"),
                    );
                }
            }
            return;
        }
        let capacity = match self.contents.get_mut() {
            Contents::File(v) => {
                let cap = v.capacity();
                v.recycle_all(&self.quota);
                cap
            }
            Contents::Directory(dir) => {
                // A detached directory can outlive rmdir through an open fd.
                // Reuse storage only at final release, never at detach time.
                if self.quota.cache_enabled.get()
                    && dir.entries.is_empty()
                    && dir.live_count == 0
                    && dir.entries.capacity() <= 128
                    && !dir.buckets.is_empty()
                    && dir.buckets.capacity() <= 256
                    && dir.tombstones == 0
                {
                    // clear_empty resets all buckets before releasing the
                    // last entry. Empty rebuilt tables also start zeroed.
                    debug_assert!(dir.buckets.iter().all(|&b| b == 0));
                    let mut pool = self.quota.dir_cache.borrow_mut();
                    if pool.len() < 32 && pool.try_reserve(1).is_ok() {
                        let mut table = core::mem::take(dir);
                        table.first_free = usize::MAX;
                        table.unlink_hint = 0;
                        pool.push(table);
                    }
                }
                0
            }
            Contents::Symlink(_) | Contents::Fifo => 0,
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

/// Cold fallback for [`recycle_unlinked_file`] handling `node_cache` vector
/// growth, `Multi`/COW/overflow frame recycling, and normal `Rc` drop so the
/// hot 99% `Empty`/`Inline` stashed-frame recycle path stays tiny with minimal
/// register pressure.
#[inline(never)]
fn recycle_unlinked_file_slow(quota: &Quota, handle: Handle) {
    if !quota.cache_enabled.get() || handle.0.kind != Kind::File || handle.0.mappings.get() != 0 {
        return;
    }
    let mut rc = handle.0;
    if Rc::strong_count(&rc) != 1 || Rc::weak_count(&rc) != 0 {
        return;
    }
    // SAFETY: `!Send`/`!Sync` sole-hart mount; non-reentrant capacity check.
    let cache_has_room = unsafe {
        let cache = &mut *quota.node_cache.as_ptr();
        cache.len() < NODE_CACHE_CAP
            && (cache.len() < cache.capacity() || cache.try_reserve(1).is_ok())
    };
    if !cache_has_room {
        return;
    }
    if let Some(node) = Rc::get_mut(&mut rc) {
        if let Contents::File(data) = node.contents.get_mut() {
            let cap = data.capacity();
            let stashed_ok = !data.has_cow_pages
                && !data.has_shared_pages
                && matches!(quota.source, PageSource::Frames(..))
                && match &mut data.pages {
                    FilePages::Empty => true,
                    FilePages::Inline { len, stashed, .. } => {
                        let cur = usize::from(*len);
                        if cur == 0 {
                            true
                        } else if quota.total_cached_frames() + cur <= FRAME_CACHE_CAP {
                            *stashed += *len;
                            *len = 0;
                            quota
                                .bytes
                                .set(quota.bytes.get().checked_sub(cap).expect("owned RAM bytes"));
                            quota.stashed_frames.set(quota.stashed_frames.get() + cur);
                            true
                        } else {
                            false
                        }
                    }
                    FilePages::Multi { .. } => false,
                };
            if !stashed_ok && cap != 0 {
                data.recycle_all(quota);
                quota
                    .bytes
                    .set(quota.bytes.get().checked_sub(cap).expect("owned RAM bytes"));
            }
            data.has_cow_pages = false;
            data.length = 0;
        } else {
            return;
        }
        quota
            .nodes
            .set(quota.nodes.get().checked_sub(1).expect("owned RAM node"));
        node.pooled.set(true);
        // SAFETY: `!Send`/`!Sync` sole-hart mount; capacity verified above.
        unsafe { (*quota.node_cache.as_ptr()).push(rc) };
    }
}

/// Recycle an unlinked regular-file handle into `quota.node_cache` when it has
/// no surviving open descriptors or mappings (`strong_count == 1 && weak_count == 0`).
///
/// For `Empty` and `FilePages::Inline` files (`<= 12 KiB`, `lat_fs 0k/1k/4k/10k`)
/// with exclusive unshared frames within `FRAME_CACHE_CAP`, keeps frames stashed
/// in place (`len = 0, stashed += cur`) with zero frame moves, zero `frame_cache`
/// churn, and zero `FilePages::Empty` drop-glue / 144 B struct rewrites.
#[inline(always)]
fn recycle_unlinked_file(quota: &Quota, handle: Handle) {
    if quota.cache_enabled.get()
        && handle.0.kind == Kind::File
        && handle.0.mappings.get() == 0
        && Rc::strong_count(&handle.0) == 1
        && Rc::weak_count(&handle.0) == 0
    {
        // SAFETY: `!Send`/`!Sync` sole-hart mount; non-reentrant capacity check.
        let cache = unsafe { &mut *quota.node_cache.as_ptr() };
        let cache_len = cache.len();
        if cache_len < NODE_CACHE_CAP && cache_len < cache.capacity() {
            let mut rc = handle.0;
            if let Some(node) = Rc::get_mut(&mut rc) {
                if let Contents::File(data) = node.contents.get_mut() {
                    if !data.has_cow_pages {
                        let ok = match &mut data.pages {
                            FilePages::Empty => true,
                            FilePages::Inline {
                                len,
                                stashed,
                                backing,
                                ..
                            } => {
                                let cur = usize::from(*len);
                                if cur == 0 {
                                    true
                                } else if quota.total_cached_frames() + cur <= FRAME_CACHE_CAP {
                                    debug_assert!(cur <= INLINE_PAGES);
                                    let mut all_excl = true;
                                    let mut j = 0usize;
                                    while j < cur {
                                        // SAFETY: `j < cur <= INLINE_PAGES == backing.len()`.
                                        if !matches!(
                                            unsafe { backing.get_unchecked(j) },
                                            FilePageBacking::Exclusive(_)
                                        ) {
                                            all_excl = false;
                                            break;
                                        }
                                        j += 1;
                                    }
                                    if all_excl {
                                        *stashed += *len;
                                        *len = 0;
                                        let old_bytes = quota.bytes.get();
                                        debug_assert!(old_bytes >= (cur << 12));
                                        quota.bytes.set(old_bytes.wrapping_sub(cur << 12));
                                        quota.stashed_frames.set(quota.stashed_frames.get() + cur);
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                }
                            }
                            FilePages::Multi { .. } => false,
                        };
                        if ok {
                            data.length = 0;
                            let old_nodes = quota.nodes.get();
                            debug_assert!(old_nodes >= 1);
                            quota.nodes.set(old_nodes.wrapping_sub(1));
                            node.pooled.set(true);
                            // SAFETY: `cache_len < cache.capacity()` verified above;
                            // avoids emitting cold `RawVec::grow_one` in the leaf.
                            unsafe {
                                cache.as_mut_ptr().add(cache_len).write(rc);
                                cache.set_len(cache_len + 1);
                            }
                            return;
                        }
                    }
                }
            }
            recycle_unlinked_file_slow(quota, Handle(rc));
            return;
        }
    }
    recycle_unlinked_file_slow(quota, handle);
}

/// Opaque direct handle to an open regular `ramfs::Node` for single-hart
/// express I/O syscalls (`read`/`write`/`pread64`/`pwrite64`/`lseek`/`readv`/
/// `writev`) bypassing `RefCell` borrow guards and `dyn FileSystem` vtables.
#[repr(transparent)]
pub struct RawFileNode(Node);

impl RawFileNode {
    /// Return a direct pointer to `data.length` for a freshly created 0-capacity
    /// regular RAM file so express `openat(O_CREAT)` can pre-arm `EXPRESS_ASM_CTX`
    /// with `file_cap == 0` in 3 instructions (avoiding full `express_meta` work
    /// on 0-byte `lat_fs 0k` files that never call `write`).
    ///
    /// # Safety
    /// Same sole-hart SIE=0, live regular-file `RawFileNode`, and non-aliased
    /// `contents` contract as [`Self::express_meta`].
    #[inline(always)]
    pub unsafe fn express_len_ptr(node: *const Self) -> *mut usize {
        // SAFETY: sole hart, SIE=0, no active borrow on `contents`.
        let contents = unsafe { &mut *(*node).0.contents.as_ptr() };
        let Contents::File(data) = contents else {
            return core::ptr::null_mut();
        };
        &mut data.length as *mut usize
    }

    /// Cold rollback for a freshly created regular file whose stashed zero
    /// frames were pre-promoted on `openat` (`file_zero_cap != 0`) and then
    /// closed without ever being written (`data.length == 0`): moves the
    /// unused frames back to `stashed` and refunds `quota.bytes`.
    ///
    /// # Safety
    /// Same sole-hart SIE=0, live regular-file `RawFileNode`, and non-aliased
    /// `contents` contract as [`Self::express_meta`].
    #[inline(never)]
    pub unsafe fn demote_unused_zero_inline(node: *const Self) {
        if node.is_null() {
            return;
        }
        // SAFETY: sole hart, SIE=0, no active borrow on `contents`.
        let raw_node = unsafe { &(*node).0 };
        if raw_node.mappings.get() != 0 {
            return;
        }
        let Contents::File(data) = (unsafe { &mut *raw_node.contents.as_ptr() }) else {
            return;
        };
        if data.length != 0 || data.has_cow_pages || data.has_shared_pages {
            return;
        }
        if let FilePages::Inline { len, stashed, .. } = &mut data.pages {
            let cur = usize::from(*len);
            if cur != 0 {
                *stashed += *len;
                *len = 0;
                raw_node
                    .quota
                    .bytes
                    .set(raw_node.quota.bytes.get().wrapping_sub(cur << 12));
                raw_node
                    .quota
                    .stashed_frames
                    .set(raw_node.quota.stashed_frames.get() + cur);
            }
        }
    }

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
        let synced = !data.has_cow_pages
            && data.zero_mask == 0
            && raw_node.mtime.get() == now
            && raw_node.ctime.get() == now;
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
                let needed_pages = (end + (FRAME_SIZE - 1)) >> 12;
                let charge = needed_pages << 12;
                let q_bytes = raw_node.quota.bytes.get();
                if old_len == 0
                    && needed_pages <= INLINE_PAGES
                    && end <= raw_node.quota.limits.file_bytes
                    && q_bytes.saturating_add(charge) <= raw_node.quota.limits.data_capacity
                    && data.try_promote_stashed_inline(&raw_node.quota, needed_pages)
                {
                    raw_node.quota.bytes.set(q_bytes + charge);
                } else {
                    Self::express_grow_pages(raw_node, data, end)?;
                }
            }
            data.length = end;
        }
        if data.has_cow_pages {
            data.break_cow_range(raw_node.quota.source, start >> 12, ((end - 1) >> 12) + 1)
                .ok()?;
        }
        let page_off = start & (FRAME_SIZE - 1);
        if crate::mm::user::is_demand_zero_ptr(src) {
            if let FilePages::Inline { ptrs, .. } = &data.pages {
                let end_page = (end + (FRAME_SIZE - 1)) >> 12;
                debug_assert!(end_page <= INLINE_PAGES);
                let need_mask = (1u8 << end_page) - 1;
                if (data.zero_mask & need_mask) == need_mask {
                    // Every touched inline frame is already proven 100% zeroed.
                } else if old_len == 0 && start == 0 && !data.has_cow_pages {
                    let mut p = 0usize;
                    while p < end_page {
                        if (data.zero_mask & (1u8 << p)) == 0 {
                            // SAFETY: `p < end_page <= data.page_count()`; sole-hart exclusive RAM page.
                            unsafe {
                                phys::fast_zero_bytes(ptrs.get_unchecked(p).as_ptr(), FRAME_SIZE)
                            };
                        }
                        p += 1;
                    }
                    data.zero_mask |= need_mask;
                } else if page_off + count <= FRAME_SIZE {
                    // SAFETY: `end <= data.capacity()`, so `start >> 12 < data.page_count()`.
                    let dst = unsafe { ptrs.get_unchecked(start >> 12).as_ptr().add(page_off) };
                    unsafe { phys::fast_zero_bytes(dst, count) };
                } else {
                    unsafe { Self::express_zero_multi(data, start, count) };
                }
            } else if page_off + count <= FRAME_SIZE {
                // SAFETY: `end <= data.capacity()`, so `start >> 12 < data.page_count()`.
                let dst = unsafe { data.ptr_at_unchecked(start >> 12).as_ptr().add(page_off) };
                unsafe { phys::fast_zero_bytes(dst, count) };
            } else {
                unsafe { Self::express_zero_multi(data, start, count) };
            }
        } else {
            data.zero_mask = 0;
            if page_off + count <= FRAME_SIZE {
                // SAFETY: `end <= data.capacity()`, so `start >> 12 < data.page_count()`.
                let dst = unsafe { data.ptr_at_unchecked(start >> 12).as_ptr().add(page_off) };
                // SAFETY: disjoint validated buffers of length `count`.
                unsafe { phys::fast_copy_nonoverlapping(src, dst, count) };
            } else {
                // SAFETY: `end <= data.capacity()`, disjoint validated buffers.
                unsafe { Self::express_write_multi(data, start, src, count) };
            }
        }
        let now = raw_node.quota.now.get();
        if raw_node.mtime.get() != now || raw_node.ctime.get() != now {
            raw_node.mtime.set(now);
            raw_node.ctime.set(now);
        }
        Some(count)
    }

    /// Direct batched express write from up to 5 validated direct-map source
    /// segments (`lat_fs 4k/10k` unaligned stack writes). Grows backing pages
    /// once for the combined length and stamps `mtime`/`ctime` once.
    ///
    /// # Safety
    /// Same sole-hart SIE=0, non-aliased `contents`, and disjoint validated
    /// source segment contract as [`Self::express_write_at`].
    #[inline]
    pub unsafe fn express_write_segs(
        node: *const Self,
        offset: u64,
        segs: &[(*const u8, usize)],
        total: usize,
    ) -> Option<usize> {
        if total == 0 {
            return Some(0);
        }
        let start = usize::try_from(offset).ok()?;
        let end = start.checked_add(total)?;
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
                let needed_pages = (end + (FRAME_SIZE - 1)) >> 12;
                let charge = needed_pages << 12;
                let q_bytes = raw_node.quota.bytes.get();
                if old_len == 0
                    && needed_pages <= INLINE_PAGES
                    && end <= raw_node.quota.limits.file_bytes
                    && q_bytes.saturating_add(charge) <= raw_node.quota.limits.data_capacity
                    && data.try_promote_stashed_inline(&raw_node.quota, needed_pages)
                {
                    raw_node.quota.bytes.set(q_bytes + charge);
                } else {
                    Self::express_grow_pages(raw_node, data, end)?;
                }
            }
            data.length = end;
        }
        if data.has_cow_pages {
            data.break_cow_range(raw_node.quota.source, start >> 12, ((end - 1) >> 12) + 1)
                .ok()?;
        }
        let mut all_zero = true;
        for &(src, _) in segs {
            if !crate::mm::user::is_demand_zero_ptr(src) {
                all_zero = false;
                break;
            }
        }
        if all_zero {
            if let FilePages::Inline { ptrs, .. } = &data.pages {
                let end_page = (end + (FRAME_SIZE - 1)) >> 12;
                debug_assert!(end_page <= INLINE_PAGES);
                let need_mask = (1u8 << end_page) - 1;
                if (data.zero_mask & need_mask) == need_mask {
                    // Every touched inline frame is already proven 100% zeroed.
                } else if old_len == 0 && start == 0 && !data.has_cow_pages {
                    let mut p = 0usize;
                    while p < end_page {
                        if (data.zero_mask & (1u8 << p)) == 0 {
                            // SAFETY: `p < end_page <= data.page_count()`; sole-hart exclusive RAM page.
                            unsafe {
                                phys::fast_zero_bytes(ptrs.get_unchecked(p).as_ptr(), FRAME_SIZE)
                            };
                        }
                        p += 1;
                    }
                    data.zero_mask |= need_mask;
                } else {
                    // SAFETY: `end <= data.capacity()`.
                    unsafe { Self::express_zero_multi(data, start, total) };
                }
            } else {
                // SAFETY: `end <= data.capacity()`.
                unsafe { Self::express_zero_multi(data, start, total) };
            }
        } else if let FilePages::Inline { ptrs, .. } = &data.pages {
            // Snapshot `orig_zero_mask` before any non-zero segment clears a
            // page's `zero_mask` bit so a subsequent `DEMAND_ZERO_PAGE` segment
            // landing later in that same `old_len == 0` page still knows its
            // unwritten bytes are already `0x00`.
            let orig_zero_mask = if old_len == 0 && !data.has_cow_pages {
                data.zero_mask
            } else {
                0
            };
            let mut cursor = start;
            for &(src, len) in segs {
                if len == 0 {
                    continue;
                }
                let is_zero = crate::mm::user::is_demand_zero_ptr(src);
                if is_zero {
                    let mut done = 0usize;
                    while done < len {
                        let at = cursor + done;
                        let p = at >> 12;
                        let page_off = at & (FRAME_SIZE - 1);
                        let step = (FRAME_SIZE - page_off).min(len - done);
                        if ((data.zero_mask | orig_zero_mask) & (1u8 << p)) != 0 {
                            // Unwritten bytes at `at..at+step` are already `0x00`.
                        } else if old_len == 0 && page_off == 0 && !data.has_cow_pages {
                            // SAFETY: `p < data.page_count()`; `page_off == 0` and
                            // `old_len == 0` guarantee no live bytes precede `at` in `p`.
                            unsafe {
                                phys::fast_zero_bytes(ptrs.get_unchecked(p).as_ptr(), FRAME_SIZE)
                            };
                            data.zero_mask |= 1u8 << p;
                        } else {
                            // SAFETY: `at + step <= end <= data.capacity()`.
                            let dst = unsafe { ptrs.get_unchecked(p).as_ptr().add(page_off) };
                            unsafe { phys::fast_zero_bytes(dst, step) };
                        }
                        done += step;
                    }
                } else {
                    let p_lo = cursor >> 12;
                    let p_hi = (cursor + len - 1) >> 12;
                    let mut p = p_lo;
                    while p <= p_hi {
                        data.zero_mask &= !(1u8 << p);
                        p += 1;
                    }
                    let page_off = cursor & (FRAME_SIZE - 1);
                    if page_off + len <= FRAME_SIZE {
                        // SAFETY: `cursor + len <= end <= data.capacity()`.
                        let dst = unsafe { ptrs.get_unchecked(p_lo).as_ptr().add(page_off) };
                        unsafe { phys::fast_copy_nonoverlapping(src, dst, len) };
                    } else {
                        // SAFETY: `cursor + len <= end <= data.capacity()`.
                        unsafe { Self::express_write_multi(data, cursor, src, len) };
                    }
                }
                cursor += len;
            }
        } else {
            data.zero_mask = 0;
            let mut cursor = start;
            for &(src, len) in segs {
                let page_off = cursor & (FRAME_SIZE - 1);
                let is_zero = crate::mm::user::is_demand_zero_ptr(src);
                if page_off + len <= FRAME_SIZE {
                    // SAFETY: `cursor + len <= end <= data.capacity()`.
                    let dst = unsafe { data.ptr_at_unchecked(cursor >> 12).as_ptr().add(page_off) };
                    // SAFETY: disjoint validated buffers of length `len`.
                    if is_zero {
                        unsafe { phys::fast_zero_bytes(dst, len) };
                    } else {
                        unsafe { phys::fast_copy_nonoverlapping(src, dst, len) };
                    }
                } else if is_zero {
                    // SAFETY: `cursor + len <= end <= data.capacity()`.
                    unsafe { Self::express_zero_multi(data, cursor, len) };
                } else {
                    // SAFETY: `cursor + len <= end <= data.capacity()`.
                    unsafe { Self::express_write_multi(data, cursor, src, len) };
                }
                cursor += len;
            }
        }
        let now = raw_node.quota.now.get();
        if raw_node.mtime.get() != now || raw_node.ctime.get() != now {
            raw_node.mtime.set(now);
            raw_node.ctime.set(now);
        }
        Some(total)
    }

    /// Direct 2-segment `pos == 0`, `<= 4 KiB` express write onto a freshly
    /// created empty RAM file (`lat_fs 4k` unaligned stack writes). Promotes a
    /// stashed inline frame in place and copies both segments without building
    /// a `segs` array or entering `express_write_segs`.
    ///
    /// # Safety
    /// Same sole-hart SIE=0, non-aliased `contents`, and disjoint validated
    /// source pointer contract as [`Self::express_write_at`]; `c0 > 0`, `c1 > 0`,
    /// and `c0 + c1 <= FRAME_SIZE`.
    #[inline(always)]
    pub unsafe fn express_write_pair_at0(
        node: *const Self,
        s0: *const u8,
        c0: usize,
        s1: *const u8,
        c1: usize,
    ) -> Option<usize> {
        let total = c0 + c1;
        debug_assert!(c0 > 0 && c1 > 0 && total <= FRAME_SIZE);
        // SAFETY: sole hart, SIE=0, no active borrow on `contents`.
        let raw_node = unsafe { &(*node).0 };
        let contents = unsafe { &mut *raw_node.contents.as_ptr() };
        let Contents::File(data) = contents else {
            return None;
        };
        if data.length != 0 || raw_node.mappings.get() != 0 || data.has_cow_pages {
            return None;
        }
        if data.capacity() < total {
            let q_bytes = raw_node.quota.bytes.get();
            if total <= raw_node.quota.limits.file_bytes
                && q_bytes.saturating_add(FRAME_SIZE) <= raw_node.quota.limits.data_capacity
                && data.try_promote_stashed_inline(&raw_node.quota, 1)
            {
                raw_node.quota.bytes.set(q_bytes + FRAME_SIZE);
            } else {
                Self::express_grow_pages(raw_node, data, total)?;
            }
        }
        data.length = total;
        let FilePages::Inline { ptrs, .. } = &data.pages else {
            return None;
        };
        // SAFETY: `data.capacity() >= total > 0`, so inline page 0 exists.
        let dst = unsafe { ptrs.get_unchecked(0).as_ptr() };
        let orig_zero = (data.zero_mask & 1) != 0;
        let s0_zero = crate::mm::user::is_demand_zero_ptr(s0);
        let s1_zero = crate::mm::user::is_demand_zero_ptr(s1);
        if s0_zero && s1_zero {
            if !orig_zero {
                unsafe { phys::fast_zero_bytes(dst, FRAME_SIZE) };
                data.zero_mask |= 1;
            }
        } else {
            data.zero_mask &= !1;
            if s0_zero {
                if !orig_zero {
                    unsafe { phys::fast_zero_bytes(dst, c0) };
                }
            } else {
                unsafe { phys::fast_copy_nonoverlapping(s0, dst, c0) };
            }
            if s1_zero {
                if !orig_zero {
                    unsafe { phys::fast_zero_bytes(dst.add(c0), c1) };
                }
            } else {
                unsafe { phys::fast_copy_nonoverlapping(s1, dst.add(c0), c1) };
            }
        }
        let now = raw_node.quota.now.get();
        if raw_node.mtime.get() != now || raw_node.ctime.get() != now {
            raw_node.mtime.set(now);
            raw_node.ctime.set(now);
        }
        Some(total)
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
        // Zero-Vec fast path for small files (`<= 12 KiB`, `lat_fs 1k/4k/10k`).
        if needed_pages <= INLINE_PAGES && !matches!(data.pages, FilePages::Multi { .. }) {
            data.grow_inline_pages(&raw_node.quota, needed_pages)?;
            raw_node.quota.bytes.set(existing + min_charge);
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
            let (reserve, ptrs, backing) = if let Ok((ptrs, backing)) =
                data.ensure_multi_for(&raw_node.quota, target_growth)
            {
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
                let (ptrs, backing) = data.ensure_multi_for(&raw_node.quota, min_growth).ok()?;
                ptrs.try_reserve(min_growth).ok()?;
                backing.try_reserve(min_growth).ok()?;
                (min_growth, ptrs, backing)
            };
            let mut got = 0usize;
            if raw_node.quota.cache_enabled.get() {
                while got < reserve {
                    let Some((ptr, frame)) = raw_node.quota.pop_cached_frame() else {
                        break;
                    };
                    ptrs.push(ptr);
                    backing.push(FilePageBacking::Exclusive(frame));
                    got += 1;
                }
            }
            if got < reserve {
                got += raw_node.quota.source.allocate_exclusive_batch_unzeroed(
                    reserve - got,
                    |ptr, frame| {
                        ptrs.push(ptr);
                        backing.push(FilePageBacking::Exclusive(frame));
                    },
                );
            }
            if got < min_growth && raw_node.quota.cache_enabled.get() {
                while got < min_growth {
                    let Some((ptr, frame)) = raw_node.quota.reclaim_stashed_frame() else {
                        break;
                    };
                    ptrs.push(ptr);
                    backing.push(FilePageBacking::Exclusive(frame));
                    got += 1;
                }
            }
            if got < min_growth {
                data.truncate_pages(&raw_node.quota, old_len);
                return None;
            }
            let new_pages = ptrs.len();
            raw_node.quota.bytes.set(existing + new_pages * FRAME_SIZE);
            return Some(());
        }
        let (ptrs, backing) = data.ensure_multi_for(&raw_node.quota, min_growth).ok()?;
        ptrs.try_reserve(min_growth).ok()?;
        backing.try_reserve(min_growth).ok()?;
        for _ in 0..min_growth {
            let Some((ptr, b)) = raw_node.quota.allocate_page_unzeroed() else {
                data.truncate_pages(&raw_node.quota, old_len);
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
    unsafe fn express_zero_multi(data: &FileData, start: usize, total: usize) {
        let mut done = 0usize;
        while done < total {
            let at = start + done;
            let page_off = at & (FRAME_SIZE - 1);
            let step = (FRAME_SIZE - page_off).min(total - done);
            // SAFETY: `start + total <= data.capacity()`.
            let dst = unsafe { data.ptr_at_unchecked(at >> 12).as_ptr().add(page_off) };
            // SAFETY: sole-hart exclusive RAMFS backing page, `page_off + step <= FRAME_SIZE`.
            unsafe { phys::fast_zero_bytes(dst, step) };
            done += step;
        }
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
    /// Direct clean child directory lookup inside a validated pure-RAMFS
    /// directory (`overlay::resolve_pure_ram_dir` hot path), rejecting non-dirs
    /// and symlinks without `RamFs::validate` or `name_valid` overhead.
    #[inline]
    pub fn lookup_clean_dir_child(&self, name: &[u8]) -> Option<(Handle, bool)> {
        let contents = self.0.contents.try_borrow().ok()?;
        let Contents::Directory(dir) = &*contents else {
            return None;
        };
        let index = dir.find(name)?;
        let child = dir.entry_ref(index).node.clone();
        if child.0.kind != Kind::Directory {
            return None;
        }
        let has_sgid = (child.0.mode.get() & 0o2000) != 0;
        Some((child, has_sgid))
    }

    /// Direct single-hart `unlink` of a non-directory child inside a validated
    /// pure-RAMFS directory (`lat_fs` `benchmark_rm` hot path), bypassing
    /// `dyn FileSystem` / `RootOverlay` vtables and `RefCell` borrow guards.
    ///
    /// Current strong reference count of this node handle (used by express
    /// cached-fd `close` to verify the handle stays live in its parent dir).
    #[inline(always)]
    pub fn strong_count(&self) -> usize {
        Rc::strong_count(&self.0)
    }

    /// Unlink a short leaf only when its full name and terminating NUL
    /// match the next cached entry. A miss leaves every entry untouched.
    /// Recycling requires a unique, unmapped regular file with no weak
    /// observers. Open or linked files must use the ordinary unlink path.
    ///
    /// # Safety
    /// Sole hart with SIE=0 and no active borrow of the directory contents.
    /// The caller has validated a writable RAMFS parent and a readable user
    /// range of `tail_rem` bytes at `tail_ptr` inside one mapped 4 KiB page.
    #[inline(always)]
    pub unsafe fn express_unlink_file_hit_tail(
        &self,
        tail_ptr: *const u8,
        tail_rem: usize,
    ) -> Option<()> {
        if tail_rem < 16 {
            return None;
        }
        let dir_node = &self.0;
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `contents`.
        let Contents::Directory(dir) = (unsafe { &mut *dir_node.contents.as_ptr() }) else {
            return None;
        };
        if dir.live_count <= 1 {
            return None;
        }
        let hint = dir.unlink_hint as usize;
        if hint >= dir.entries.len() {
            return None;
        }
        // SAFETY: `hint < dir.entries.len()`.
        let entry_ref = unsafe { dir.entries.get_unchecked(hint) }.as_ref()?;
        let EntryName::Inline(iname) = &entry_ref.name else {
            return None;
        };
        let n = iname.len();
        if n > 7 {
            return None;
        }
        // Compare all `n` filename bytes plus the trailing NUL byte (`buf[n] == 0`)
        // in one 64-bit masked XOR. `iname.first_word()` is a single aligned `ld`.
        let e = iname.first_word();
        #[cfg(target_arch = "loongarch64")]
        let u = unsafe { (tail_ptr as *const u64).read_unaligned() };
        #[cfg(not(target_arch = "loongarch64"))]
        let u = {
            let tail_addr = tail_ptr as usize;
            let off = tail_addr & 7;
            let aligned = tail_addr & !7;
            // SAFETY: `tail_rem >= 16` guarantees `aligned..aligned + 16` stays
            // inside the validated 4 KiB user page (`aligned <= page_end - 16`).
            let lo = unsafe { *(aligned as *const u64) };
            if off + n < 8 {
                lo >> (off * 8)
            } else {
                let hi = unsafe { *((aligned + 8) as *const u64) };
                (lo >> (off * 8)) | (hi << (64 - off * 8))
            }
        };
        if ((u ^ e) << ((7 - n) * 8)) != 0 {
            return None;
        }
        let quota = &*dir_node.quota;
        if !quota.cache_enabled.get() || !matches!(quota.source, PageSource::Frames(..)) {
            return None;
        }
        let target_node = &entry_ref.node.0;
        if target_node.kind != Kind::File
            || target_node.mappings.get() != 0
            || Rc::strong_count(target_node) != 1
            || Rc::weak_count(target_node) != 0
        {
            return None;
        }
        // SAFETY: `!Send`/`!Sync` sole-hart mount; non-reentrant `node_cache` access.
        let cache = unsafe { &mut *quota.node_cache.as_ptr() };
        let cache_len = cache.len();
        if cache_len >= NODE_CACHE_CAP || cache_len >= cache.capacity() {
            return None;
        }
        // Single pre-validation of `FileData` recyclability BEFORE mutating any
        // directory or quota state. When `!has_cow_pages && !has_shared_pages`
        // on `PageSource::Frames`, every inline slot is proven `Exclusive`.
        // SAFETY: sole hart, SIE=0, `target_node` has `strong_count == 1` and is
        // distinct from `dir_node` (`Kind::File != Kind::Directory`).
        let Contents::File(data_check) = (unsafe { &*target_node.contents.as_ptr() }) else {
            return None;
        };
        if data_check.has_cow_pages || data_check.has_shared_pages {
            return None;
        }
        let cur_pages = match &data_check.pages {
            FilePages::Empty => 0usize,
            FilePages::Inline { len, .. } => {
                let cur = usize::from(*len);
                if cur != 0 && quota.total_cached_frames() + cur > FRAME_CACHE_CAP {
                    return None;
                }
                cur
            }
            FilePages::Multi { .. } => return None,
        };
        // Commit point: every precondition passed; zero fallible or cold calls below.
        let pos = entry_ref.bucket_slot as usize;
        // SAFETY: `hint < dir.entries.len()`, `entries[hint]` is `Some` whose
        // `name` was verified `EntryName::Inline` (POD, no drop glue).
        let mut rc = unsafe { core::ptr::read(&entry_ref.node.0) };
        unsafe { core::ptr::write(dir.entries.get_unchecked_mut(hint), None) };
        dir.live_count -= 1;
        if hint + 1 == dir.entries.len() {
            // SAFETY: `entries[hint]` was just set to `None`.
            unsafe { dir.entries.set_len(hint) };
        } else if hint < dir.first_free {
            dir.first_free = hint;
        }
        if !dir.buckets.is_empty() {
            let mask = dir.buckets.len() - 1;
            // SAFETY: `buckets.len()` is a non-zero power of two and `pos <= mask`.
            if unsafe { *dir.buckets.get_unchecked((pos + 1) & mask) } == 0 {
                unsafe { *dir.buckets.get_unchecked_mut(pos) = 0 };
            } else {
                unsafe { *dir.buckets.get_unchecked_mut(pos) = BUCKET_TOMBSTONE };
                dir.tombstones += 1;
            }
        }
        dir.unlink_hint = (hint + 1) as u32;
        let now = quota.now.get();
        // SAFETY: `Rc::strong_count == 1 && Rc::weak_count == 0` verified above on sole hart.
        let node = unsafe { Rc::get_mut(&mut rc).unwrap_unchecked() };
        // Private pooled nodes have no observers. All acquisition paths
        // reset link count and ctime before the node becomes reachable.
        if let Contents::File(data) = node.contents.get_mut() {
            if cur_pages != 0 {
                if let FilePages::Inline { len, stashed, .. } = &mut data.pages {
                    *stashed += *len;
                    *len = 0;
                    quota
                        .bytes
                        .set(quota.bytes.get().wrapping_sub(cur_pages << 12));
                    quota
                        .stashed_frames
                        .set(quota.stashed_frames.get() + cur_pages);
                }
            }
            data.length = 0;
        }
        quota.nodes.set(quota.nodes.get().wrapping_sub(1));
        node.pooled.set(true);
        // SAFETY: `cache_len < cache.capacity()` verified above; transfers `rc`
        // ownership into `node_cache` without emitting `Rc::drop_slow`.
        unsafe {
            cache.as_mut_ptr().add(cache_len).write(rc);
            cache.set_len(cache_len + 1);
        }
        dir_node.mtime.set(now);
        dir_node.ctime.set(now);
        Some(())
    }

    /// Pre-scan consecutive recyclable short-name (`1..=7` B) regular files
    /// starting at `dir.unlink_hint` for the pure-assembly `unlinkat` run
    /// (`UNLINK_RUN_CTX`). Does NOT mutate any directory or quota state; each
    /// entry's `[expected_word, mask]` is later verified byte-for-byte on each
    /// real `unlinkat` trap, and only the actually verified prefix is committed
    /// by [`Self::commit_express_unlink_run`].
    ///
    /// # Safety
    /// Sole hart with SIE=0 and no active borrow of directory contents.
    #[inline]
    pub unsafe fn scan_express_unlink_run(&self, out: &mut [[u64; 2]]) -> Option<(usize, usize)> {
        let dir_node = &self.0;
        let Contents::Directory(dir) = (unsafe { &*dir_node.contents.as_ptr() }) else {
            return None;
        };
        if dir.live_count < 2 {
            return None;
        }
        let quota = &*dir_node.quota;
        if !quota.cache_enabled.get() || !matches!(quota.source, PageSource::Frames(..)) {
            return None;
        }
        let cache = unsafe { &*quota.node_cache.as_ptr() };
        let cache_room = NODE_CACHE_CAP
            .min(cache.capacity())
            .saturating_sub(cache.len());
        let start_hint = dir.unlink_hint as usize;
        let max_by_live = dir.live_count;
        let max_by_entries = dir.entries.len().saturating_sub(start_hint);
        let limit = out
            .len()
            .min(cache_room)
            .min(max_by_live)
            .min(max_by_entries);
        if limit < 2 {
            return None;
        }
        let mut frame_room = FRAME_CACHE_CAP.saturating_sub(quota.total_cached_frames());
        let mut count = 0usize;
        while count < limit {
            let entry_ref = match unsafe { dir.entries.get_unchecked(start_hint + count) } {
                Some(e) => e,
                None => break,
            };
            let EntryName::Inline(iname) = &entry_ref.name else {
                break;
            };
            let n = iname.len();
            if n == 0 || n > 7 {
                break;
            }
            let target_node = &entry_ref.node.0;
            if target_node.kind != Kind::File
                || target_node.mappings.get() != 0
                || Rc::strong_count(target_node) != 1
                || Rc::weak_count(target_node) != 0
            {
                break;
            }
            let Contents::File(data_check) = (unsafe { &*target_node.contents.as_ptr() }) else {
                break;
            };
            if data_check.has_cow_pages || data_check.has_shared_pages {
                break;
            }
            let cur_pages = match &data_check.pages {
                FilePages::Empty => 0usize,
                FilePages::Inline { len, .. } => usize::from(*len),
                FilePages::Multi { .. } => break,
            };
            if cur_pages > frame_room {
                break;
            }
            frame_room -= cur_pages;
            let mask = u64::MAX >> ((7 - n) * 8);
            unsafe {
                *out.get_unchecked_mut(count) = [iname.first_word(), mask];
            }
            count += 1;
        }
        if count < 2 {
            None
        } else {
            Some((start_hint, count))
        }
    }

    /// Commit `count` consecutive pre-validated and trap-verified unlinks
    /// starting at `start_hint`. Must be called synchronously before any other
    /// syscall, interrupt, signal, or slice exit can observe the directory.
    ///
    /// # Safety
    /// Sole hart with SIE=0, no active borrow of directory contents, and
    /// `start_hint..start_hint + count` was just validated by
    /// [`Self::scan_express_unlink_run`] with zero intervening FS mutations.
    #[inline]
    pub unsafe fn commit_express_unlink_run(&self, start_hint: usize, count: usize) {
        if count == 0 {
            return;
        }
        let dir_node = &self.0;
        let Contents::Directory(dir) = (unsafe { &mut *dir_node.contents.as_ptr() }) else {
            return;
        };
        let quota = &*dir_node.quota;
        let cache = unsafe { &mut *quota.node_cache.as_ptr() };
        let mut cache_len = cache.len();
        // Only actual, verified deletions count. When the entire live set
        // disappears no probe chain survives. Clear the index once instead
        // of repairing it for each deleted name.
        let empty = count == dir.live_count;
        let buckets_non_empty = !empty && !dir.buckets.is_empty();
        let bmask = if buckets_non_empty {
            dir.buckets.len() - 1
        } else {
            0
        };
        let mut freed_pages = 0usize;
        let mut tombstones_added = 0usize;
        let end = start_hint + count;
        for hint in start_hint..end {
            let slot = unsafe { dir.entries.get_unchecked_mut(hint) };
            let entry_ref = unsafe { slot.as_ref().unwrap_unchecked() };
            let pos = entry_ref.bucket_slot as usize;
            // SAFETY: scan accepted only inline names (no destructor), unique
            // files and enough cache slots. Move each Rc once and invalidate
            // its source before publishing the enlarged cache.
            let mut rc = unsafe { core::ptr::read(&entry_ref.node.0) };
            unsafe { core::ptr::write(slot, None) };
            if buckets_non_empty {
                if unsafe { *dir.buckets.get_unchecked((pos + 1) & bmask) } == 0 {
                    unsafe { *dir.buckets.get_unchecked_mut(pos) = 0 };
                } else {
                    unsafe { *dir.buckets.get_unchecked_mut(pos) = BUCKET_TOMBSTONE };
                    tombstones_added += 1;
                }
            }
            let node = unsafe { Rc::get_mut(&mut rc).unwrap_unchecked() };
            if let Contents::File(data) = node.contents.get_mut() {
                if let FilePages::Inline { len, stashed, .. } = &mut data.pages {
                    let cur = usize::from(*len);
                    if cur != 0 {
                        *stashed += *len;
                        *len = 0;
                        freed_pages += cur;
                    }
                }
                data.length = 0;
            }
            node.pooled.set(true);
            unsafe {
                cache.as_mut_ptr().add(cache_len).write(rc);
            }
            cache_len += 1;
        }
        unsafe { cache.set_len(cache_len) };
        dir.live_count -= count;
        if empty {
            dir.clear_empty();
        } else {
            dir.tombstones += tombstones_added;
            if end == dir.entries.len() {
                unsafe { dir.entries.set_len(start_hint) };
            } else if start_hint < dir.first_free {
                dir.first_free = start_hint;
            }
            dir.unlink_hint = end as u32;
        }
        if freed_pages != 0 {
            quota
                .bytes
                .set(quota.bytes.get().wrapping_sub(freed_pages << 12));
            quota
                .stashed_frames
                .set(quota.stashed_frames.get() + freed_pages);
        }
        quota.nodes.set(quota.nodes.get().wrapping_sub(count));
        let now = quota.now.get();
        dir_node.mtime.set(now);
        dir_node.ctime.set(now);
    }

    /// Zero-call leaf file creation for the hot `lat_fs` `benchmark_mk` path:
    /// requires a pre-validated, pre-packed `name` (`1 <= n <= 8`), an
    /// already-built directory hash table with `< 50%` load, sequential
    /// `entries` spare capacity (`live_count == len < cap`), and a pooled
    /// `Rc<Node>` ready in `quota.node_cache`. Returns `None` without mutating
    /// state on any miss so the caller tail-calls the general path.
    ///
    /// # Safety
    /// Same sole-hart SIE=0, non-aliased `contents`, validated writable
    /// pure-RAMFS directory, and validated `name` contract as [`Self::express_open_create_file`].
    #[inline(always)]
    pub unsafe fn express_open_create_file_hit_packed(
        &self,
        name_word: u64,
        n: usize,
        mode: u32,
        promote_zero: bool,
    ) -> Option<(Handle, *const *mut u8, usize, u8)> {
        if n == 0 || n > 8 || self.0.link_count.get() == 0 {
            return None;
        }
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `contents`.
        let Contents::Directory(dir) = (unsafe { &mut *self.0.contents.as_ptr() }) else {
            return None;
        };
        let blen = dir.buckets.len();
        let elen = dir.entries.len();
        if dir.live_count != elen || elen >= dir.entries.capacity() {
            return None;
        }
        if blen == 0 {
            if elen >= DIR_HASH_THRESHOLD {
                return None;
            }
        } else if (dir.live_count + 1 + dir.tombstones) * 2 >= blen {
            return None;
        }
        let quota = &*self.0.quota;
        let cur_nodes = quota.nodes.get();
        let inode = quota.next_inode.get();
        if !quota.cache_enabled.get() || cur_nodes >= quota.limits.nodes || inode == u64::MAX {
            return None;
        }
        // SAFETY: `!Send`/`!Sync` sole-hart mount; non-reentrant `node_cache` access.
        let cache = unsafe { &mut *quota.node_cache.as_ptr() };
        let nlen = cache.len();
        if nlen == 0 {
            return None;
        }
        // SAFETY: `nlen > 0`. Verify uniqueness before popping so `Rc::get_mut`
        // cannot fail and no `Rc::drop_slow` is emitted in the leaf.
        let top_rc = unsafe { cache.get_unchecked(nlen - 1) };
        if Rc::strong_count(top_rc) != 1 || Rc::weak_count(top_rc) != 0 {
            return None;
        }
        let insert_slot = if blen == 0 {
            // Small directory (up to the indexing threshold in each
            // subdir): verify no duplicate inline in 1 aligned word compare per entry.
            let mut idx = 0usize;
            while idx < elen {
                // SAFETY: `idx < elen == dir.entries.len()`.
                if let Some(entry) = unsafe { dir.entries.get_unchecked(idx) } {
                    let EntryName::Inline(iname) = &entry.name else {
                        return None;
                    };
                    if iname.len() == n && iname.first_word() == name_word {
                        return None;
                    }
                }
                idx += 1;
            }
            0usize
        } else {
            let mask = blen - 1;
            let mut slot = hash_dir_name_word(name_word, n) & mask;
            // A never-used bucket ends the probe immediately. Keep the
            // collision loop out of the common empty-slot branch.
            // SAFETY: the hash is masked by the power-of-two table size.
            let mut raw = unsafe { *dir.buckets.get_unchecked(slot) };
            let mut first_tomb = usize::MAX;
            while raw != 0 {
                if raw == BUCKET_TOMBSTONE {
                    if first_tomb == usize::MAX {
                        first_tomb = slot;
                    }
                } else {
                    let idx = (raw - 1) as usize;
                    // SAFETY: every live bucket entry holds `idx + 1` with `idx < entries.len()`.
                    if let Some(entry) = unsafe { dir.entries.get_unchecked(idx) } {
                        let EntryName::Inline(iname) = &entry.name else {
                            return None;
                        };
                        if iname.len() == n && iname.first_word() == name_word {
                            return None;
                        }
                    }
                }
                slot = (slot + 1) & mask;
                // SAFETY: masking wraps the next probe inside this table.
                raw = unsafe { *dir.buckets.get_unchecked(slot) };
            }
            if first_tomb == usize::MAX {
                slot
            } else {
                first_tomb
            }
        };
        // Commit point: every precondition passed; zero cold calls below.
        // SAFETY: `nlen > 0` and uniqueness was verified above.
        unsafe { cache.set_len(nlen - 1) };
        let mut rc = unsafe { cache.as_ptr().add(nlen - 1).read() };
        quota.next_inode.set(inode + 1);
        quota.nodes.set(cur_nodes + 1);
        let now = quota.now.get();
        // SAFETY: `strong_count == 1 && weak_count == 0` verified above on sole hart.
        let node = unsafe { Rc::get_mut(&mut rc).unwrap_unchecked() };
        node.inode = inode;
        node.mode.set(mode & 0o7777);
        node.uid.set(0);
        node.gid.set(0);
        node.link_count.set(1);
        node.parent_inode.set(self.0.inode);
        node.atime.set(now);
        node.mtime.set(now);
        node.ctime.set(now);
        node.reserved_end.set(0);
        node.pooled.set(false);
        // When opened writable and the recycled node already carries 1..=3
        // exclusively owned stashed frames with ample quota headroom,
        // pre-promote them immediately (clearing `zero_mask` bit 0 since page 0
        // will be written from live user bytes while preserving bits 1..2 for
        // `DEMAND_ZERO_PAGE` tail skipping) so pure-assembly `.Lasm_write_cap_miss`
        // handles `lat_fs 1k/4k/10k` with zero Rust calls.
        let mut promoted_ptrs: *const *mut u8 = core::ptr::null();
        let mut zero_cap = 0usize;
        let mut zero_mask = 0u8;
        if promote_zero {
            if let Contents::File(data) = node.contents.get_mut() {
                if !data.has_cow_pages && !data.has_shared_pages {
                    if let FilePages::Inline {
                        len, stashed, ptrs, ..
                    } = &mut data.pages
                    {
                        let st = usize::from(*stashed);
                        if *len == 0 && st != 0 {
                            let charge = st << 12;
                            let q_bytes = quota.bytes.get();
                            let reserve = quota.limits.data_capacity >> 4;
                            if charge <= quota.limits.file_bytes
                                && q_bytes.saturating_add(charge).saturating_add(reserve)
                                    <= quota.limits.data_capacity
                            {
                                *len = *stashed;
                                *stashed = 0;
                                data.zero_mask &= !1u8;
                                quota.bytes.set(q_bytes + charge);
                                quota.stashed_frames.set(quota.stashed_frames.get() - st);
                                promoted_ptrs = ptrs.as_ptr().cast::<*mut u8>();
                                zero_cap = charge;
                                zero_mask = data.zero_mask;
                            }
                        }
                    }
                }
            }
        }
        let dir_handle = Handle(Rc::clone(&rc));
        let was_empty = dir.live_count == 0;
        // SAFETY: `elen < dir.entries.capacity()` verified above.
        unsafe {
            dir.entries.as_mut_ptr().add(elen).write(Some(Entry {
                name: EntryName::Inline(InlineName::from_word_le8(name_word, n)),
                node: dir_handle,
                bucket_slot: insert_slot as u32,
            }));
            dir.entries.set_len(elen + 1);
        }
        if was_empty {
            dir.unlink_hint = elen as u32;
        }
        dir.live_count = elen + 1;
        if blen != 0 {
            // SAFETY: `insert_slot < blen`.
            let slot_ref = unsafe { dir.buckets.get_unchecked_mut(insert_slot) };
            if *slot_ref == BUCKET_TOMBSTONE {
                dir.tombstones -= 1;
            }
            *slot_ref = (elen + 1) as u32;
        }
        self.0.mtime.set(now);
        self.0.ctime.set(now);
        Some((Handle(rc), promoted_ptrs, zero_cap, zero_mask))
    }

    /// # Safety
    /// Caller must run on the sole hart with SIE=0, hold no active `RefCell`
    /// borrow on `self.0.contents`, and guarantee `self` is a validated
    /// writable pure-RAMFS directory and `name` is already validated non-empty,
    /// `<= 255` bytes, with no `'/'` or NUL and not `"."`/`".."`.
    #[inline(always)]
    pub unsafe fn express_unlink_file(&self, name: &[u8]) -> Result<()> {
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `contents`.
        let Contents::Directory(dir) = (unsafe { &mut *self.0.contents.as_ptr() }) else {
            return Err(Error::NotDirectory);
        };
        let hint = dir.unlink_hint as usize;
        let (index, slot) = if hint < dir.entries.len() {
            // SAFETY: `hint < dir.entries.len()`.
            match unsafe { dir.entries.get_unchecked(hint) } {
                Some(entry) if entry.name.eq_slice(name) => (hint, entry.bucket_slot as usize),
                _ => dir.find_with_slot_cold(name).ok_or(Error::NotFound)?,
            }
        } else {
            dir.find_with_slot_cold(name).ok_or(Error::NotFound)?
        };
        let node = &dir.entry_ref(index).node.0;
        if node.kind == Kind::Directory {
            return Err(Error::IsDirectory);
        }
        node.link_count.set(node.link_count.get().saturating_sub(1));
        let now = self.0.quota.now.get();
        node.ctime.set(now);
        let removed_node = dir.unlink_node_at_slot(index, slot);
        if dir.live_count != 0 {
            dir.unlink_hint = (index + 1) as u32;
        }
        recycle_unlinked_file(&self.0.quota, removed_node);
        self.0.mtime.set(now);
        self.0.ctime.set(now);
        Ok(())
    }

    #[inline(never)]
    unsafe fn express_open_existing_cold(
        &self,
        dir: &DirContents,
        idx: usize,
        create: bool,
        excl: bool,
        trunc: bool,
    ) -> Result<(Handle, bool)> {
        if create && excl {
            return Err(Error::Exists);
        }
        let node = dir.entry_ref(idx).node.clone();
        if node.0.kind != Kind::File {
            return Err(Error::IsDirectory);
        }
        if trunc {
            if node.0.mappings.get() != 0 {
                return Err(Error::Busy);
            }
            // SAFETY: sole hart, SIE=0, `node` is a distinct regular-file node.
            let Contents::File(data) = (unsafe { &mut *node.0.contents.as_ptr() }) else {
                return Err(Error::IsDirectory);
            };
            let old_cap = data.capacity();
            if old_cap != 0 {
                data.truncate_pages(&self.0.quota, 0);
                self.0.quota.bytes.set(
                    self.0
                        .quota
                        .bytes
                        .get()
                        .checked_sub(old_cap)
                        .expect("owned RAM bytes"),
                );
            }
            data.length = 0;
            node.0.reserved_end.set(0);
            let now = self.0.quota.now.get();
            node.0.mtime.set(now);
            node.0.ctime.set(now);
        }
        Ok((node, false))
    }

    /// Direct single-hart open-or-create of a regular file inside a validated
    /// pure-RAMFS directory (`lat_fs` `benchmark_mk` hot path), bypassing
    /// `dyn FileSystem` / `RootOverlay` vtables and `RefCell` borrow guards.
    ///
    /// # Safety
    /// Same sole-hart SIE=0, non-aliased `contents`, validated pure-RAMFS
    /// directory, and validated `name` contract as [`Self::express_unlink_file`].
    #[inline(always)]
    pub unsafe fn express_open_create_file(
        &self,
        name: &[u8],
        create: bool,
        excl: bool,
        trunc: bool,
        mode: u32,
    ) -> Result<(Handle, bool)> {
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `contents`.
        let Contents::Directory(dir) = (unsafe { &mut *self.0.contents.as_ptr() }) else {
            return Err(Error::NotDirectory);
        };
        let hash = if !dir.buckets.is_empty() {
            hash_dir_name(name)
        } else {
            0
        };
        let insert_slot = match dir.find_or_insert_slot_hashed(name, hash) {
            Ok((idx, _)) => {
                // SAFETY: forwarded from caller; `idx` is a live directory entry.
                return unsafe { self.express_open_existing_cold(dir, idx, create, excl, trunc) };
            }
            Err(slot) => slot,
        };
        if !create || self.0.link_count.get() == 0 {
            return Err(Error::NotFound);
        }
        let entry_name = EntryName::from_slice(name)?;
        dir.reserve_entry()?;
        let node = RamFs::allocate_file_fast(&self.0.quota, self.0.inode, mode)?;
        dir.push_reserved_at_slot(
            Entry {
                name: entry_name,
                node: node.clone(),
                bucket_slot: insert_slot as u32,
            },
            insert_slot,
        );
        let now = self.0.quota.now.get();
        self.0.mtime.set(now);
        self.0.ctime.set(now);
        Ok((node, true))
    }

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
                if new_pages <= INLINE_PAGES && !matches!(data.pages, FilePages::Multi { .. }) {
                    data.grow_inline_pages(&self.0.quota, new_pages)?;
                } else {
                    let (ptrs, backing) = data.ensure_multi_for(&self.0.quota, 1).ok()?;
                    ptrs.try_reserve(1).ok()?;
                    backing.try_reserve(1).ok()?;
                    let (ptr, b) = self.0.quota.allocate_page_unzeroed()?;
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
        data.zero_mask = 0;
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
        data.zero_mask = 0;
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
        data.zero_mask = 0;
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
        let cache_enabled = limits.nodes > 256 && matches!(source, PageSource::Frames(..));
        let quota = Rc::try_new(Quota {
            limits,
            nodes: Cell::new(0),
            bytes: Cell::new(0),
            stashed_frames: Cell::new(0),
            next_inode: Cell::new(1),
            now: Cell::new(now),
            device: Cell::new(0),
            source,
            cache_enabled: Cell::new(cache_enabled),
            frame_cache: RefCell::new(Vec::new()),
            node_cache: RefCell::new(Vec::new()),
            dir_cache: RefCell::new(Vec::new()),
        })
        .map_err(|_| Error::NoMemory)?;
        let root = Self::allocate(&quota, None, 1, Kind::Directory, 0o755)?;
        Ok(Self { quota, root })
    }
    /// Fast inline regular-file allocation popping from `quota.node_cache` with
    /// zero stack `Node` construction; falls back to `allocate_cold` on cache miss.
    #[inline(always)]
    fn allocate_file_fast(quota: &Rc<Quota>, parent_inode: u64, mode: u32) -> Result<Handle> {
        if quota.cache_enabled.get() {
            let cur_nodes = quota.nodes.get();
            if cur_nodes < quota.limits.nodes {
                if let Some(mut rc) = quota.pop_cached_node() {
                    let inode = quota.next_inode.get();
                    let Some(next) = inode.checked_add(1) else {
                        // SAFETY: `!Send`/`!Sync` sole-hart mount; push back to cache.
                        unsafe { (*quota.node_cache.as_ptr()).push(rc) };
                        return Err(Error::Overflow);
                    };
                    quota.next_inode.set(next);
                    quota.nodes.set(cur_nodes + 1);
                    let now = quota.now.get();
                    let node = Rc::get_mut(&mut rc).expect("unique pooled file node");
                    node.inode = inode;
                    node.mode.set(mode & 0o7777);
                    node.uid.set(0);
                    node.gid.set(0);
                    node.link_count.set(1);
                    node.parent_inode.set(parent_inode);
                    node.atime.set(now);
                    node.mtime.set(now);
                    node.ctime.set(now);
                    node.reserved_end.set(0);
                    node.pooled.set(false);
                    return Ok(Handle(rc));
                }
            }
        }
        Self::allocate(quota, None, parent_inode, Kind::File, mode)
    }

    #[inline(never)]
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
        if kind == Kind::File && quota.cache_enabled.get() {
            let cached = quota.pop_cached_node();
            if let Some(mut rc) = cached {
                let node = Rc::get_mut(&mut rc).expect("unique pooled file node");
                node.inode = inode;
                node.mode.set(mode & 0o7777);
                node.uid.set(0);
                node.gid.set(0);
                node.link_count.set(1);
                node.parent_inode.set(parent_inode);
                node.atime.set(now);
                node.mtime.set(now);
                node.ctime.set(now);
                node.reserved_end.set(0);
                node.pooled.set(false);
                return Ok(Handle(rc));
            }
        }
        // Regular files never query `node.parent` (only directories use it for
        // `..` lookup and `rename` cycle checks), avoiding Weak refcount churn.
        let stored_parent = if kind == Kind::Directory {
            parent
        } else {
            None
        };
        Rc::try_new(Node {
            quota: quota.clone(),
            inode,
            kind,
            mode: Cell::new(mode & 0o7777),
            uid: Cell::new(0),
            gid: Cell::new(0),
            link_count: Cell::new(1),
            parent: RefCell::new(stored_parent),
            parent_inode: Cell::new(parent_inode),
            atime: Cell::new(now),
            mtime: Cell::new(now),
            ctime: Cell::new(now),
            mappings: Cell::new(0),
            reserved_end: Cell::new(0),
            pooled: Cell::new(false),
            contents: RefCell::new(match kind {
                Kind::File => Contents::File(FileData::default()),
                Kind::Directory => {
                    Contents::Directory(quota.dir_cache.borrow_mut().pop().unwrap_or_default())
                }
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
            PageSource::Frames(..) => {
                self.quota.bytes.get() / FRAME_SIZE
                    + self.quota.frame_cache.borrow().len()
                    + self.quota.stashed_frames.get()
            }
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
            .map(|idx| dir.entry_ref(idx).node.clone())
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
        let hash = if !dir.buckets.is_empty() {
            hash_dir_name(name)
        } else {
            0
        };
        if dir.find_with_slot_hashed(name, hash).is_some() {
            return Err(Error::Exists);
        }
        let name = EntryName::from_slice(name)?;
        dir.reserve_entry()?;
        let parent_weak = if kind == Kind::Directory {
            Some(Rc::downgrade(&parent.0))
        } else {
            None
        };
        let node = Self::allocate(&self.quota, parent_weak, parent.0.inode, kind, mode)?;
        dir.push_reserved_hashed(
            Entry {
                name,
                node: node.clone(),
                bucket_slot: 0,
            },
            hash,
        );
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
            let hash = if !dir.buckets.is_empty() {
                hash_dir_name(name)
            } else {
                0
            };
            if let Some((idx, _)) = dir.find_with_slot_hashed(name, hash) {
                if create && excl {
                    return Err(Error::Exists);
                }
                let node = dir.entry_ref(idx).node.clone();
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
                let node = Self::allocate(&self.quota, None, parent.0.inode, Kind::File, mode)?;
                dir.push_reserved_hashed(
                    Entry {
                        name,
                        node: node.clone(),
                        bucket_slot: 0,
                    },
                    hash,
                );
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
            bucket_slot: 0,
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
            bucket_slot: 0,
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
        let node = &dir.entry_ref(index).node.0;
        Self::check_removal(node, expected)?;
        node.link_count.set(node.link_count.get().saturating_sub(1));
        let now = self.quota.now.get();
        node.ctime.set(now);
        let removed = dir.remove_at_slot(index, slot);
        recycle_unlinked_file(&self.quota, removed.node);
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
            if source.kind() == Kind::Directory {
                *source.0.parent.borrow_mut() = Some(Rc::downgrade(&new_parent.0));
            }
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
        data.zero_mask = 0;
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
        data.zero_mask = 0;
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
            if pages <= INLINE_PAGES && !matches!(data.pages, FilePages::Multi { .. }) {
                data.grow_inline_pages(&self.quota, pages)
                    .ok_or(Error::NoMemory)?;
            } else if growth == 1 {
                let (ptrs, backing) = data.ensure_multi_for(&self.quota, 1)?;
                ptrs.try_reserve(1).map_err(|_| Error::NoMemory)?;
                backing.try_reserve(1).map_err(|_| Error::NoMemory)?;
                let (ptr, b) = self.quota.allocate_page_unzeroed().ok_or(Error::NoMemory)?;
                ptrs.push(ptr);
                backing.push(b);
            } else if matches!(self.quota.source, PageSource::Frames(..)) {
                let (ptrs, backing) = data.ensure_multi_for(&self.quota, growth)?;
                ptrs.try_reserve(growth).map_err(|_| Error::NoMemory)?;
                backing.try_reserve(growth).map_err(|_| Error::NoMemory)?;
                let mut got = 0usize;
                if self.quota.cache_enabled.get() {
                    while got < growth {
                        let Some((ptr, frame)) = self.quota.pop_cached_frame() else {
                            break;
                        };
                        ptrs.push(ptr);
                        backing.push(FilePageBacking::Exclusive(frame));
                        got += 1;
                    }
                }
                if got < growth {
                    got += self.quota.source.allocate_exclusive_batch_unzeroed(
                        growth - got,
                        |ptr, frame| {
                            ptrs.push(ptr);
                            backing.push(FilePageBacking::Exclusive(frame));
                        },
                    );
                }
                if got < growth && self.quota.cache_enabled.get() {
                    while got < growth {
                        let Some((ptr, frame)) = self.quota.reclaim_stashed_frame() else {
                            break;
                        };
                        ptrs.push(ptr);
                        backing.push(FilePageBacking::Exclusive(frame));
                        got += 1;
                    }
                }
                if got < growth {
                    data.truncate_pages(&self.quota, old_len);
                    return Err(Error::NoMemory);
                }
            } else {
                let (ptrs, backing) = data.ensure_multi_for(&self.quota, growth)?;
                ptrs.try_reserve(growth).map_err(|_| Error::NoMemory)?;
                backing.try_reserve(growth).map_err(|_| Error::NoMemory)?;
                for _ in 0..growth {
                    let Some((ptr, b)) = self.quota.allocate_page_unzeroed() else {
                        data.truncate_pages(&self.quota, old_len);
                        return Err(Error::NoMemory);
                    };
                    ptrs.push(ptr);
                    backing.push(b);
                }
            }
        } else {
            data.truncate_pages(&self.quota, pages);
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
        data.zero_mask = 0;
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
        data.zero_mask = 0;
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
                        .filter(|slot| {
                            slot.as_ref()
                                .is_some_and(|entry| entry.node.0.kind == Kind::Directory)
                        })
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
        for entry in dir.entries.iter().flatten() {
            out.push(DirectoryEntry {
                inode: entry.node.0.inode,
                kind: entry.node.0.kind,
                name: copy_name(entry.name.as_slice())?,
            });
        }
        Ok(out)
    }
}

impl Drop for RamFs {
    fn drop(&mut self) {
        self.quota.drain_caches();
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
    fn empty_index_reuses_slots_without_retaining_old_nodes() {
        let mut fs = RamFs::new(
            Limits {
                nodes: 65,
                ..Limits::default()
            },
            Timestamp::default(),
        )
        .unwrap();
        let root = fs.root();
        let names: Vec<_> = (0..64)
            .map(|i| alloc::format!("long-name-that-requires-heap-storage-{i}"))
            .collect();
        for _ in 0..3 {
            for name in &names {
                fs.create(&root, name.as_bytes(), Kind::File, 0o600)
                    .unwrap();
            }
            // Leave holes on both sides of the final live entry.
            for i in (0..64).step_by(2).chain((1..64).rev().step_by(2)) {
                fs.remove(&root, names[i].as_bytes(), Kind::File).unwrap();
            }
            assert_eq!(
                fs.lookup(&root, names[1].as_bytes()).err(),
                Some(Error::NotFound)
            );
        }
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

    #[test]
    fn inline3_tombstone_fifo_and_volume_caches_preserve_frame_balance() {
        use crate::boot::{Region, Regions};
        use crate::mm::{owned::FramePool, phys::IdentityRam, FrameAllocator};
        use alloc::vec;

        #[repr(C, align(4096))]
        #[derive(Clone, Copy)]
        struct AlignedPage([u8; FRAME_SIZE]);

        const NUM_FRAMES: usize = 64;
        let backing = vec![AlignedPage([0; FRAME_SIZE]); NUM_FRAMES];
        let start = backing.as_ptr() as usize;
        let end = start + NUM_FRAMES * FRAME_SIZE;
        let mut regions = Regions::default();
        regions.push(Region { start, end }).unwrap();
        let mut bitmap = [0u64; 1];
        let alloc = FrameAllocator::new(regions, &mut bitmap).unwrap();
        let pool = FramePool::new(alloc);
        let baseline = pool.free_frames();
        // SAFETY: `pool` and `backing` outlive `fs` inside the inner block.
        let pool_static: &'static FramePool<'static> =
            unsafe { &*core::ptr::from_ref(&pool).cast() };
        let ram = unsafe { IdentityRam::new() };
        let source = PageSource::Frames(pool_static, ram);
        {
            // `nodes > 256` enables production `frame_cache` and `node_cache`.
            let mut fs = RamFs::with_backing(
                Limits {
                    nodes: 512,
                    data_capacity: NUM_FRAMES * FRAME_SIZE,
                    file_bytes: 32 * 1024,
                },
                Timestamp::default(),
                source,
            )
            .unwrap();
            let root = fs.root();
            let dir = fs.create(&root, b"sub", Kind::Directory, 0o755).unwrap();
            let payload_10k = vec![0x5au8; 10 * 1024]; // 3 inline pages (Inline3)
            let payload_20k = vec![0xa5u8; 20 * 1024]; // 5 pages -> Multi promotion
            let mut names = Vec::new();
            for i in 0..40usize {
                names.push(alloc::format!("{i}").into_bytes());
            }
            // Two create/unlink FIFO rounds exercise tombstone reuse, free_slots,
            // Inline3 (10 KiB), and node_cache/frame_cache recycling.
            for round in 0..2usize {
                for name in &names {
                    let (h, created) = unsafe {
                        dir.express_open_create_file(name, true, true, true, 0o644)
                            .unwrap()
                    };
                    assert!(created);
                    let raw = h.raw_file_node().unwrap();
                    let bytes = if round == 0 && name == b"0" {
                        &payload_20k
                    } else {
                        &payload_10k[..FRAME_SIZE]
                    };
                    assert_eq!(
                        unsafe {
                            RawFileNode::express_write_at(raw, 0, bytes.as_ptr(), bytes.len())
                        },
                        Some(bytes.len())
                    );
                }
                assert_eq!(fs.read_dir(&dir).unwrap().len(), 42);
                for name in &names {
                    unsafe { dir.express_unlink_file(name).unwrap() };
                }
                assert_eq!(fs.usage().nodes, 2); // root + sub
                assert_eq!(fs.usage().data_capacity, 0);
                // `free_frames + retained_frames` must stay strictly balanced even while caches hold frames.
                assert_eq!(pool.free_frames() + fs.retained_frames(), baseline);
                assert!(fs.retained_frames() > 0);
            }
            // A mismatch or interrupt may stop a run after any prefix.
            // The suffix must remain searchable through the original buckets.
            for name in &names {
                let h = fs.create(&dir, name, Kind::File, 0o600).unwrap();
                fs.write_at(&h, 0, b"live").unwrap();
            }
            let mut records = [[0u64; 2]; 40];
            for (first, take) in [(0, 13), (13, 27)] {
                // SAFETY: single-threaded, no outstanding borrows or FS mutation
                // between validation and commit. Check each deleted key and NUL.
                let (hint, available) =
                    unsafe { dir.scan_express_unlink_run(&mut records) }.unwrap();
                assert_eq!(available, names.len() - first);
                for (name, [word, mask]) in names[first..].iter().zip(records).take(take) {
                    let mut bytes = [0; 8];
                    bytes[..name.len()].copy_from_slice(name);
                    assert_eq!(word, u64::from_le_bytes(bytes));
                    assert_eq!(mask, u64::MAX >> (8 * (7 - name.len())));
                }
                // SAFETY: the exact validated prefix above still owns its slots.
                unsafe { dir.commit_express_unlink_run(hint, take) };
                for (i, name) in names.iter().enumerate() {
                    assert_eq!(fs.lookup(&dir, name).is_ok(), i >= first + take);
                }
                assert_eq!(fs.usage().nodes, 2 + names.len() - first - take);
                assert_eq!(
                    fs.usage().data_capacity,
                    (names.len() - first - take) * FRAME_SIZE
                );
            }
            assert_eq!(pool.free_frames() + fs.retained_frames(), baseline);
            // A live handle blocks recycling. After it closes, the private
            // pooled node can be reused only with fresh identity and timestamps.
            let old = fs.create(&dir, b"old", Kind::File, 0o600).unwrap();
            let old_ino = fs.metadata(&old).unwrap().inode;
            fs.write_at(&old, 0, b"private").unwrap();
            let other = fs.create(&dir, b"other", Kind::File, 0o600).unwrap();
            let mut path = AlignedPage([0; FRAME_SIZE]);
            path.0[9..12].copy_from_slice(b"old");
            let tail = &path.0[9..];
            // SAFETY: exclusive test mount and directory, no outstanding borrow.
            // Both aligned loads stay inside the initialized 4 KiB page.
            let unlink = || unsafe { dir.express_unlink_file_hit_tail(tail.as_ptr(), tail.len()) };
            assert_eq!(unlink(), None);
            drop(old);
            let now = Timestamp {
                seconds: 37,
                nanoseconds: 5,
            };
            fs.set_time(now).unwrap();
            assert_eq!(unlink(), Some(()));
            assert_eq!(fs.metadata(&dir).unwrap().mtime, now);
            assert_eq!(fs.lookup(&dir, b"old").err(), Some(Error::NotFound));
            let fresh = fs.create(&dir, b"fresh", Kind::File, 0o644).unwrap();
            let meta = fs.metadata(&fresh).unwrap();
            assert_ne!(meta.inode, old_ino);
            assert_eq!(meta.links, 1);
            assert_eq!(meta.ctime, now);
            assert_eq!(meta.size, 0);
            drop((fresh, other));
            fs.remove(&dir, b"other", Kind::File).unwrap();
            fs.remove(&dir, b"fresh", Kind::File).unwrap();
            // Verify 3-page Inline -> 5-page Multi -> truncate -> Inline roundtrip.
            let (h, _) = unsafe {
                dir.express_open_create_file(b"grow", true, false, true, 0o644)
                    .unwrap()
            };
            let raw = h.raw_file_node().unwrap();
            assert_eq!(
                unsafe {
                    RawFileNode::express_write_at(raw, 0, payload_10k.as_ptr(), payload_10k.len())
                },
                Some(payload_10k.len())
            );
            let mut check = vec![0u8; payload_10k.len()];
            assert_eq!(fs.read_at(&h, 0, &mut check).unwrap(), check.len());
            assert_eq!(check, payload_10k);
            assert_eq!(
                unsafe {
                    RawFileNode::express_write_at(
                        raw,
                        payload_10k.len() as u64,
                        payload_10k.as_ptr(),
                        payload_10k.len(),
                    )
                },
                Some(payload_10k.len())
            );
            assert_eq!(
                fs.metadata(&h).unwrap().size,
                (payload_10k.len() * 2) as u64
            );
            drop(h);
            unsafe { dir.express_unlink_file(b"grow").unwrap() };
            assert_eq!(pool.free_frames() + fs.retained_frames(), baseline);
            // Verify 0-byte files reusing stashed nodes report zero blocks/usage,
            // and reverse-order unlinks fall back cleanly past `unlink_hint`.
            for name in &names[..10] {
                let (h0, created) = unsafe {
                    dir.express_open_create_file(name, true, true, true, 0o644)
                        .unwrap()
                };
                assert!(created);
                assert_eq!(fs.metadata(&h0).unwrap().size, 0);
                assert_eq!(fs.metadata(&h0).unwrap().blocks_512, 0);
            }
            assert_eq!(fs.usage().data_capacity, 0);
            assert_eq!(pool.free_frames() + fs.retained_frames(), baseline);
            for name in names[..10].iter().rev() {
                unsafe { dir.express_unlink_file(name).unwrap() };
            }
            assert_eq!(fs.usage().nodes, 2);
            assert_eq!(fs.usage().data_capacity, 0);
            assert_eq!(pool.free_frames() + fs.retained_frames(), baseline);
            // An open directory handle postpones table reuse. After final
            // release even previously hashed names must be absent.
            let old_inode = dir.0.inode;
            fs.remove(&root, b"sub", Kind::Directory).unwrap();
            assert!(fs.quota.dir_cache.borrow().is_empty());
            assert_eq!(fs.read_dir(&dir).unwrap().len(), 2);
            drop(dir);
            assert_eq!(fs.quota.dir_cache.borrow().len(), 1);
            let fresh = fs.create(&root, b"fresh", Kind::Directory, 0o700).unwrap();
            assert!(fs.quota.dir_cache.borrow().is_empty());
            assert_ne!(fresh.0.inode, old_inode);
            for name in &names {
                assert!(matches!(fs.lookup(&fresh, name), Err(Error::NotFound)));
                fs.create(&fresh, name, Kind::File, 0o600).unwrap();
            }
            assert_eq!(fs.read_dir(&fresh).unwrap().len(), names.len() + 2);
        }
        // `RamFs::drop` drains `node_cache` and `frame_cache` completely.
        assert_eq!(pool.free_frames(), baseline);
    }

    #[test]
    fn zero_mask_invariance_across_recycle_and_overwrite() {
        use crate::boot::{Region, Regions};
        use crate::mm::{owned::FramePool, phys::IdentityRam, FrameAllocator};
        use alloc::vec;

        #[repr(C, align(4096))]
        #[derive(Clone, Copy)]
        struct AlignedPage([u8; FRAME_SIZE]);

        const NUM_FRAMES: usize = 64;
        let backing = vec![AlignedPage([0; FRAME_SIZE]); NUM_FRAMES];
        let start = backing.as_ptr() as usize;
        let end = start + NUM_FRAMES * FRAME_SIZE;
        let mut regions = Regions::default();
        regions.push(Region { start, end }).unwrap();
        let mut bitmap = [0u64; 1];
        let alloc = FrameAllocator::new(regions, &mut bitmap).unwrap();
        let pool = FramePool::new(alloc);
        let baseline = pool.free_frames();
        // SAFETY: `pool` and `backing` outlive `fs` inside the inner block.
        let pool_static: &'static FramePool<'static> =
            unsafe { &*core::ptr::from_ref(&pool).cast() };
        let ram = unsafe { IdentityRam::new() };
        let source = PageSource::Frames(pool_static, ram);
        let dz = core::ptr::addr_of!(crate::mm::user::DEMAND_ZERO_PAGE.0) as *const u8;
        let pattern = [0xA5u8; 4096];
        {
            let limits = Limits {
                nodes: 512,
                data_capacity: NUM_FRAMES * FRAME_SIZE,
                file_bytes: 32 * 1024,
            };
            let mut fs = RamFs::with_backing(limits, Timestamp::default(), source).unwrap();
            let root = fs.root();
            let dir = fs.create(&root, b"zm", Kind::Directory, 0o755).unwrap();

            // 1. Write 10 KiB of non-zero data -> unlink (stashes dirty frames) ->
            //    recreate -> write 10 KiB via DEMAND_ZERO_PAGE -> must read all 0x00!
            let (h1, _) = unsafe {
                dir.express_open_create_file(b"a", true, true, true, 0o644)
                    .unwrap()
            };
            let raw1 = h1.raw_file_node().unwrap();
            let dirty_segs = [
                (pattern.as_ptr(), 4096),
                (pattern.as_ptr(), 4096),
                (pattern.as_ptr(), 2048),
            ];
            assert_eq!(
                unsafe { RawFileNode::express_write_segs(raw1, 0, &dirty_segs, 10240) },
                Some(10240)
            );
            drop(h1);
            unsafe { dir.express_unlink_file(b"a").unwrap() };

            // Recreate reuses stashed node (dirty frames, zero_mask == 0); demand-zero
            // write zeroes full 4 KiB frames and sets zero_mask == 0b111.
            let (h2, _) = unsafe {
                dir.express_open_create_file(b"b", true, true, true, 0o644)
                    .unwrap()
            };
            let raw2 = h2.raw_file_node().unwrap();
            let dz_segs = [(dz, 4096), (dz, 4096), (dz, 2048)];
            assert_eq!(
                unsafe { RawFileNode::express_write_segs(raw2, 0, &dz_segs, 10240) },
                Some(10240)
            );
            // `express_meta` must report `synced == false` while `zero_mask != 0`.
            assert!(!unsafe { RawFileNode::express_meta(raw2).3 });
            let mut out = vec![0xFFu8; 10240];
            assert_eq!(fs.read_at(&h2, 0, &mut out).unwrap(), 10240);
            assert!(out.iter().all(|&b| b == 0));
            drop(h2);
            unsafe { dir.express_unlink_file(b"b").unwrap() };

            // 2. Second recycle: zero_mask == 0b111 preserved across unlink; 1 KiB
            //    and 10 KiB demand-zero writes skip zeroing and still read all 0x00.
            let (h3, _) = unsafe {
                dir.express_open_create_file(b"c", true, true, true, 0o644)
                    .unwrap()
            };
            let raw3 = h3.raw_file_node().unwrap();
            assert_eq!(
                unsafe { RawFileNode::express_write_at(raw3, 0, dz, 1024) },
                Some(1024)
            );
            // Overwrite [0..512) non-zero -> clears zero_mask -> express_meta becomes synced.
            assert_eq!(
                unsafe { RawFileNode::express_write_at(raw3, 0, pattern.as_ptr(), 512) },
                Some(512)
            );
            assert!(unsafe { RawFileNode::express_meta(raw3).3 });
            // Partial demand-zero overwrite of [0..256) on an existing non-zero file
            // MUST NOT clobber [256..512)!
            assert_eq!(
                unsafe { RawFileNode::express_write_at(raw3, 0, dz, 256) },
                Some(256)
            );
            let mut check = vec![0u8; 1024];
            assert_eq!(fs.read_at(&h3, 0, &mut check).unwrap(), 1024);
            assert!(check[..256].iter().all(|&b| b == 0));
            assert!(check[256..512].iter().all(|&b| b == 0xA5));
            assert!(check[512..1024].iter().all(|&b| b == 0));

            // 3. Mixed non-zero + demand-zero segments on fresh file + unlink + verify.
            drop(h3);
            unsafe { dir.express_unlink_file(b"c").unwrap() };
            let (h4, _) = unsafe {
                dir.express_open_create_file(b"d", true, true, true, 0o644)
                    .unwrap()
            };
            let raw4 = h4.raw_file_node().unwrap();
            let mixed = [(pattern.as_ptr(), 512), (dz, 4096), (dz, 2048)];
            assert_eq!(
                unsafe { RawFileNode::express_write_segs(raw4, 0, &mixed, 6656) },
                Some(6656)
            );
            let mut out4 = vec![0xFFu8; 6656];
            assert_eq!(fs.read_at(&h4, 0, &mut out4).unwrap(), 6656);
            assert!(out4[..512].iter().all(|&b| b == 0xA5));
            assert!(out4[512..6656].iter().all(|&b| b == 0));
            // `shared_mapping` must clear `zero_mask`.
            let _lease = h4.shared_mapping(0, FRAME_SIZE, true).unwrap();
            assert!(unsafe { RawFileNode::express_meta(raw4).3 });
            drop(_lease);
            drop(h4);
            unsafe { dir.express_unlink_file(b"d").unwrap() };
        }
        assert_eq!(pool.free_frames(), baseline);
    }

    #[test]
    fn express_open_hit_packed_zero_cap_and_demote_preserve_exact_quota_and_data() {
        use crate::boot::{Region, Regions};
        use crate::mm::{owned::FramePool, phys::IdentityRam, FrameAllocator};
        use alloc::vec;

        #[repr(C, align(4096))]
        #[derive(Clone, Copy)]
        struct AlignedPage([u8; FRAME_SIZE]);

        const NUM_FRAMES: usize = 64;
        let backing = vec![AlignedPage([0; FRAME_SIZE]); NUM_FRAMES];
        let start = backing.as_ptr() as usize;
        let end = start + NUM_FRAMES * FRAME_SIZE;
        let mut regions = Regions::default();
        regions.push(Region { start, end }).unwrap();
        let mut bitmap = [0u64; 1];
        let alloc = FrameAllocator::new(regions, &mut bitmap).unwrap();
        let pool = FramePool::new(alloc);
        let baseline = pool.free_frames();
        let pool_static: &'static FramePool<'static> =
            unsafe { &*core::ptr::from_ref(&pool).cast() };
        let ram = unsafe { IdentityRam::new() };
        let source = PageSource::Frames(pool_static, ram);
        let dz = core::ptr::addr_of!(crate::mm::user::DEMAND_ZERO_PAGE.0) as *const u8;
        let pattern = [0x5Au8; 4096];
        {
            let limits = Limits {
                nodes: 512,
                data_capacity: NUM_FRAMES * FRAME_SIZE,
                file_bytes: 32 * 1024,
            };
            let mut fs = RamFs::with_backing(limits, Timestamp::default(), source).unwrap();
            let root = fs.root();
            let dir = fs.create(&root, b"zc", Kind::Directory, 0o755).unwrap();

            // Seed a pooled node with 3 zeroed stashed frames (12 KiB).
            let (seed, _) = unsafe {
                dir.express_open_create_file(b"s0", true, true, true, 0o644)
                    .unwrap()
            };
            let raw_seed = seed.raw_file_node().unwrap();
            let dz_segs = [(dz, 4096), (dz, 4096), (dz, 2048)];
            assert_eq!(
                unsafe { RawFileNode::express_write_segs(raw_seed, 0, &dz_segs, 10240) },
                Some(10240)
            );
            drop(seed);
            // Unlinking the sole tail entry truncates `entries.len()` to 0 while
            // preserving `entries.capacity() >= 1`, matching `lat_fs` clean dirs.
            unsafe { dir.express_unlink_file(b"s0").unwrap() };
            assert_eq!(fs.usage().data_capacity, 0);

            // 1. Pre-promote on writable packed create -> returns zero_cap == 12288,
            //    clears bit 0 of zero_mask while preserving bits 1..2 (`0b110`).
            let word1 = u64::from_le_bytes(*b"f1\0\0\0\0\0\0");
            let (h1, ptrs1, zcap1, zmask1) =
                unsafe { dir.express_open_create_file_hit_packed(word1, 2, 0o644, true) }
                    .expect("hit packed");
            assert!(!ptrs1.is_null());
            assert_eq!(zcap1, 3 * FRAME_SIZE);
            assert_eq!(zmask1, 0b110);
            assert_eq!(fs.usage().data_capacity, 3 * FRAME_SIZE);
            // Simulate pure-asm write filling page 0 and skipping zeroed pages 1..2.
            let raw1 = h1.raw_file_node().unwrap();
            unsafe {
                core::ptr::write_bytes(*ptrs1, 0x3C, 512);
                core::ptr::write_bytes((*ptrs1).add(512), 0, FRAME_SIZE - 512);
                *RawFileNode::express_len_ptr(raw1) = 10240;
            }
            let mut out = vec![0xFFu8; 10240];
            assert_eq!(fs.read_at(&h1, 0, &mut out).unwrap(), 10240);
            assert!(out[..512].iter().all(|&b| b == 0x3C));
            assert!(out[512..10240].iter().all(|&b| b == 0));
            drop(h1);
            unsafe { dir.express_unlink_file(b"f1").unwrap() };
            assert_eq!(fs.usage().data_capacity, 0);

            // 2. Unused pre-promoted file closed empty -> demote refunds quota immediately.
            let word2 = u64::from_le_bytes(*b"f2\0\0\0\0\0\0");
            let (h2, _ptrs2, zcap2, zmask2) =
                unsafe { dir.express_open_create_file_hit_packed(word2, 2, 0o644, true) }
                    .expect("hit packed");
            assert_eq!(zcap2, 3 * FRAME_SIZE);
            assert_eq!(zmask2, 0b110);
            assert_eq!(fs.usage().data_capacity, 3 * FRAME_SIZE);
            let raw2 = h2.raw_file_node().unwrap();
            unsafe { RawFileNode::demote_unused_zero_inline(raw2) };
            assert_eq!(fs.usage().data_capacity, 0);
            drop(h2);
            unsafe { dir.express_unlink_file(b"f2").unwrap() };

            // 3. Non-zero write onto pre-promoted node must clear zero_mask and store exact bytes.
            let word3 = u64::from_le_bytes(*b"f3\0\0\0\0\0\0");
            let (h3, _ptrs3, zcap3, _zmask3) =
                unsafe { dir.express_open_create_file_hit_packed(word3, 2, 0o644, true) }
                    .expect("hit packed");
            assert_eq!(zcap3, 3 * FRAME_SIZE);
            let raw3 = h3.raw_file_node().unwrap();
            assert_eq!(
                unsafe { RawFileNode::express_write_at(raw3, 0, pattern.as_ptr(), 1024) },
                Some(1024)
            );
            let mut out3 = vec![0u8; 1024];
            assert_eq!(fs.read_at(&h3, 0, &mut out3).unwrap(), 1024);
            assert!(out3.iter().all(|&b| b == 0x5A));
            drop(h3);
            unsafe { dir.express_unlink_file(b"f3").unwrap() };

            // 4. Subsequent create after non-zero write still pre-promotes capacity (for page 0 copy)
            //    with zero_mask == 0 (so pages 1..2 are never skipped!).
            let word4 = u64::from_le_bytes(*b"f4\0\0\0\0\0\0");
            let (h4, _ptrs4, zcap4, zmask4) =
                unsafe { dir.express_open_create_file_hit_packed(word4, 2, 0o644, true) }
                    .expect("hit packed");
            assert_eq!(zcap4, 3 * FRAME_SIZE);
            assert_eq!(zmask4, 0);
            drop(h4);
            unsafe { dir.express_unlink_file(b"f4").unwrap() };
        }
        assert_eq!(pool.free_frames(), baseline);
    }
}
