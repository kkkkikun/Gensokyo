//! Bounded anonymous byte pipes, owned by the shared open-description pool.
//!
//! Each endpoint is deliberately not Clone: dup/fork share the existing open
//! description, so its final Drop changes peer liveness exactly once. No user
//! reference or waiter lives in this object. The process family owns blocked
//! continuations. Rc/Cell/RefCell require the existing sole-hart SIE=0 boundary.

use alloc::{collections::VecDeque, rc::Rc, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicU16, AtomicUsize, Ordering},
};

use crate::mm::{
    owned::OwnedFrames,
    paging::PAGE_SIZE,
    phys::{self, IdentityRam},
    user::{UserAddressSpace, UserL0Cursor},
};

/// Minimum page-aligned transfer size (16 KiB) to engage zero-copy COW pipe pages.
pub const COW_MIN_BYTES: usize = 4 * PAGE_SIZE;

const NO_WAITER: u16 = u16::MAX;
/// Tag bit marking a socket (rather than pipe) wakeup inside [`IO_WAKE_HINT`].
/// Keeps pipe-fairness budget capping isolated from loopback TCP/UDP bursts
/// while preserving O(1) direct scheduler handoff for both pipes and sockets.
const SOCKET_WAKE_FLAG: u16 = 0x8000;
const WAITER_IDX_MASK: u16 = 0x7fff;
#[no_mangle]
pub static IO_WAKE_HINT: AtomicU16 = AtomicU16::new(NO_WAITER);

/// Record a thread slot index that was just made potentially runnable by a
/// pipe I/O completion. Used by the scheduler for O(1) direct handoff and by
/// pipe-fairness budget capping.
#[inline]
pub fn record_io_wake_hint(thread_idx: u16) {
    if thread_idx < SOCKET_WAKE_FLAG {
        IO_WAKE_HINT.store(thread_idx, Ordering::Relaxed);
    }
}

/// Record a thread slot index that was just made potentially runnable by a
/// loopback socket I/O completion. Used for O(1) direct handoff without
/// triggering pipe-specific slice capping.
#[inline]
pub fn record_socket_wake_hint(thread_idx: u16) {
    if thread_idx < SOCKET_WAKE_FLAG {
        IO_WAKE_HINT.store(thread_idx | SOCKET_WAKE_FLAG, Ordering::Relaxed);
    }
}

/// Read the most recently recorded pipe or socket I/O wakeup hint without
/// consuming it.
#[inline]
pub fn peek_io_wake_hint() -> Option<usize> {
    let v = IO_WAKE_HINT.load(Ordering::Relaxed);
    if v == NO_WAITER {
        None
    } else {
        Some((v & WAITER_IDX_MASK) as usize)
    }
}

/// Read the most recently recorded pipe-only wakeup hint without consuming it.
/// Returns `None` for socket wakeups so loopback TCP/UDP streams are never
/// capped to pipe fairness windows.
#[inline]
pub fn peek_pipe_wake_hint() -> Option<usize> {
    let v = IO_WAKE_HINT.load(Ordering::Relaxed);
    if v == NO_WAITER || (v & SOCKET_WAKE_FLAG) != 0 {
        None
    } else {
        Some(v as usize)
    }
}

/// Consume the most recently recorded I/O wakeup hint, if any.
#[inline]
pub fn take_io_wake_hint() -> Option<usize> {
    let v = IO_WAKE_HINT.swap(NO_WAITER, Ordering::Relaxed);
    if v == NO_WAITER {
        None
    } else {
        Some((v & WAITER_IDX_MASK) as usize)
    }
}

/// Clear any stale I/O wakeup hint when returning to a full scheduler scan.
#[inline]
pub fn clear_io_wake_hint() {
    IO_WAKE_HINT.store(NO_WAITER, Ordering::Relaxed);
}

pub const CAPACITY: usize = 65536;
pub const MAX_CAPACITY: usize = 1024 * 1024;
pub const PIPE_BUF: usize = 4096;
const MIN_RING_ALLOC: usize = 4096;
static NEXT_INODE: AtomicUsize = AtomicUsize::new(2); // dev0/inode1 is console.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    NoMemory,
    Exhausted,
    BadEnd,
    WouldBlock,
    BrokenPipe,
    Invalid,
}
struct Ring {
    bytes: Vec<u8>,
    head: usize,
    length: usize,
    /// Optional zero-copy COW transfer state for bulk writes (>= 16 KiB):
    /// optional unaligned leading/trailing partial-page bytes flanking full
    /// page-aligned `cow_pages`. Invariant: `length == 0 || cow_bytes == 0`.
    cow_lead: Vec<u8>,
    cow_pages: VecDeque<Rc<OwnedFrames<'static, 'static>>>,
    cow_tail: Vec<u8>,
    cow_bytes: usize,
    cow_ram: Option<IdentityRam>,
}
impl Ring {
    const fn empty() -> Self {
        Self {
            bytes: Vec::new(),
            head: 0,
            length: 0,
            cow_lead: Vec::new(),
            cow_pages: VecDeque::new(),
            cow_tail: Vec::new(),
            cow_bytes: 0,
            cow_ram: None,
        }
    }

    #[inline]
    fn total_len(&self) -> usize {
        self.length + self.cow_bytes
    }

    fn append_to_ring(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let (s1, s2) = self.writable_slices_mut(data.len());
        let n1 = s1.len();
        let n2 = s2.len();
        phys::fast_copy_slice(s1, &data[..n1]);
        if n2 != 0 {
            phys::fast_copy_slice(s2, &data[n1..n1 + n2]);
        }
        self.length += data.len();
    }

    /// Materialize any queued COW frames (and optional unaligned lead/tail
    /// slices) into the byte ring in exact FIFO order before byte-granular
    /// read/write/peek/splice operations.
    fn materialize_cow(&mut self, limit: usize) -> Result<(), Error> {
        if self.cow_bytes == 0 {
            return Ok(());
        }
        let ram = self.cow_ram.expect("cow_ram present when cow_bytes > 0");
        self.ensure_capacity(
            self.length + self.cow_bytes,
            limit.max(self.length + self.cow_bytes),
        )?;
        if !self.cow_lead.is_empty() {
            let lead = core::mem::take(&mut self.cow_lead);
            self.append_to_ring(&lead);
            self.cow_lead = lead;
            self.cow_lead.clear();
        }
        while let Some(page) = self.cow_pages.pop_front() {
            let (s1, s2) = self.writable_slices_mut(PAGE_SIZE);
            let n1 = s1.len();
            let n2 = s2.len();
            // SAFETY: `page` is an owned live RAM frame vouchered by `ram`.
            unsafe {
                phys::with_identity_slice(&ram, page.address(), PAGE_SIZE, |src| {
                    phys::fast_copy_slice(s1, &src[..n1]);
                    if n2 != 0 {
                        phys::fast_copy_slice(s2, &src[n1..n1 + n2]);
                    }
                });
            }
            self.length += PAGE_SIZE;
        }
        if !self.cow_tail.is_empty() {
            let tail = core::mem::take(&mut self.cow_tail);
            self.append_to_ring(&tail);
            self.cow_tail = tail;
            self.cow_tail.clear();
        }
        self.cow_bytes = 0;
        Ok(())
    }

    fn ensure_capacity(&mut self, needed: usize, limit: usize) -> Result<(), Error> {
        if needed <= self.bytes.len() {
            return Ok(());
        }
        let target = needed
            .next_power_of_two()
            .clamp(MIN_RING_ALLOC, limit.max(MIN_RING_ALLOC));
        let mut next = Vec::new();
        next.try_reserve_exact(target)
            .map_err(|_| Error::NoMemory)?;
        // SAFETY: `try_reserve_exact(target)` guarantees `next.capacity() >= target`
        // writable bytes. Copy live `[0..self.length)` from `self.bytes` via wide
        // copy and zero `[self.length..target)` via `fast_zero_bytes` before
        // `set_len(target)`, eliminating byte-by-byte `memset`/`memcpy` ring growth.
        unsafe {
            let dst = next.as_mut_ptr();
            if self.length > 0 {
                let cap = self.bytes.len();
                let first = self.length.min(cap - self.head);
                phys::fast_copy_nonoverlapping(self.bytes.as_ptr().add(self.head), dst, first);
                if first < self.length {
                    phys::fast_copy_nonoverlapping(
                        self.bytes.as_ptr(),
                        dst.add(first),
                        self.length - first,
                    );
                }
            }
            phys::fast_zero_bytes(dst.add(self.length), target - self.length);
            next.set_len(target);
        }
        self.bytes = next;
        self.head = 0;
        Ok(())
    }

    fn readable_slices(&self, max_len: usize) -> (&[u8], &[u8]) {
        let count = max_len.min(self.length);
        if count == 0 {
            return (&[], &[]);
        }
        let cap = self.bytes.len();
        let first = count.min(cap - self.head);
        let s1 = &self.bytes[self.head..self.head + first];
        let s2 = if first < count {
            &self.bytes[..count - first]
        } else {
            &[]
        };
        (s1, s2)
    }

    fn writable_slices_mut(&mut self, count: usize) -> (&mut [u8], &mut [u8]) {
        if count == 0 {
            return (&mut [], &mut []);
        }
        let cap = self.bytes.len();
        // head < cap and length <= cap, so at most one wrap is possible.
        let end = self.head + self.length;
        let tail = if end >= cap { end - cap } else { end };
        let first = count.min(cap - tail);
        let (left, right) = self.bytes.split_at_mut(tail);
        let s1 = &mut right[..first];
        let s2 = if first < count {
            &mut left[..count - first]
        } else {
            &mut []
        };
        (s1, s2)
    }
}
struct Shared {
    ring: RefCell<Ring>,
    capacity: Cell<usize>,
    readers: Cell<usize>,
    writers: Cell<usize>,
    read_waiter: Cell<u16>,
    write_waiter: Cell<u16>,
    inode: u64,
}
pub struct Endpoint {
    shared: Rc<Shared>,
    readable: bool,
    writable: bool,
}

/// Raw sole-hart pointers for pure-assembly 1..=8 byte empty-pipe writes
/// (`lmbench lat_ctx` 4B & `pipe_latency` 1B).
///
/// # Safety invariant
/// Valid only on the sole hart with SIE=0 while the owning `Endpoint` remains
/// live in `Files::table`, cleared before any `Ring::ensure_capacity` or
/// `close`/`dup`/slice exit.
#[derive(Clone, Copy)]
pub struct SmallPipeWritePtrs {
    pub buf: *mut u8,
    pub len_ptr: *mut usize,
    pub head_ptr: *mut usize,
    pub cow_ptr: *const usize,
    pub readers_ptr: *const usize,
    pub waiter_ptr: *mut u16,
}

#[derive(Clone)]
pub struct FifoChannel {
    shared: Rc<Shared>,
}

impl FifoChannel {
    pub fn new(inode: u64) -> Result<Self, Error> {
        let shared = Rc::try_new(Shared {
            ring: RefCell::new(Ring::empty()),
            capacity: Cell::new(CAPACITY),
            readers: Cell::new(0),
            writers: Cell::new(0),
            read_waiter: Cell::new(NO_WAITER),
            write_waiter: Cell::new(NO_WAITER),
            inode,
        })
        .map_err(|_| Error::NoMemory)?;
        Ok(Self { shared })
    }

    pub fn readers(&self) -> usize {
        self.shared.readers.get()
    }

    pub fn writers(&self) -> usize {
        self.shared.writers.get()
    }

    pub fn open(&self, readable: bool, writable: bool) -> Endpoint {
        if readable {
            self.shared.readers.set(self.shared.readers.get() + 1);
        }
        if writable {
            self.shared.writers.set(self.shared.writers.get() + 1);
        }
        Endpoint {
            shared: self.shared.clone(),
            readable,
            writable,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Readiness {
    pub readable: bool,
    pub writable: bool,
    pub hangup: bool,
    pub error: bool,
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        if self.readable {
            let next = self
                .shared
                .readers
                .get()
                .checked_sub(1)
                .expect("owned pipe reader");
            self.shared.readers.set(next);
            if next == 0 {
                let w = self.shared.write_waiter.replace(NO_WAITER);
                record_io_wake_hint(w);
            }
        }
        if self.writable {
            let next = self
                .shared
                .writers
                .get()
                .checked_sub(1)
                .expect("owned pipe writer");
            self.shared.writers.set(next);
            if next == 0 {
                let r = self.shared.read_waiter.replace(NO_WAITER);
                record_io_wake_hint(r);
            }
        }
    }
}

pub fn pair() -> Result<(Endpoint, Endpoint), Error> {
    let inode = NEXT_INODE
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| Error::Exhausted)?;
    let shared = Rc::try_new(Shared {
        ring: RefCell::new(Ring::empty()),
        capacity: Cell::new(CAPACITY),
        readers: Cell::new(1),
        writers: Cell::new(1),
        read_waiter: Cell::new(NO_WAITER),
        write_waiter: Cell::new(NO_WAITER),
        inode: inode as u64,
    })
    .map_err(|_| Error::NoMemory)?;
    Ok((
        Endpoint {
            shared: shared.clone(),
            readable: true,
            writable: false,
        },
        Endpoint {
            shared,
            readable: false,
            writable: true,
        },
    ))
}

impl Endpoint {
    /// Read the same ring and endpoint liveness used for read/write. No
    /// lease, mutable borrow, or waiter is retained by this snapshot.
    pub fn readiness(&self) -> Readiness {
        let length = self.shared.ring.borrow().total_len();
        let cap = self.shared.capacity.get();
        Readiness {
            readable: self.readable && length != 0,
            writable: self.writable && length < cap,
            hangup: self.readable && self.shared.writers.get() == 0,
            error: self.writable && self.shared.readers.get() == 0,
        }
    }

    pub fn set_read_waiter(&self, thread_idx: u16) {
        self.shared.read_waiter.set(thread_idx);
    }
    #[inline]
    pub fn peek_read_waiter(&self) -> Option<usize> {
        let w = self.shared.read_waiter.get();
        if w == NO_WAITER {
            None
        } else {
            Some(usize::from(w))
        }
    }
    #[inline]
    pub fn clear_read_waiter(&self) {
        self.shared.read_waiter.set(NO_WAITER);
    }
    pub fn set_write_waiter(&self, thread_idx: u16) {
        self.shared.write_waiter.set(thread_idx);
    }
    #[inline]
    pub fn peek_write_waiter(&self) -> Option<usize> {
        let w = self.shared.write_waiter.get();
        if w == NO_WAITER {
            None
        } else {
            Some(usize::from(w))
        }
    }
    #[inline]
    pub fn clear_write_waiter(&self) {
        self.shared.write_waiter.set(NO_WAITER);
    }
    #[inline]
    pub fn shared_id(&self) -> usize {
        Rc::as_ptr(&self.shared) as usize
    }
    pub fn inode(&self) -> u64 {
        self.shared.inode
    }
    pub fn is_reader(&self) -> bool {
        self.readable
    }
    pub fn is_writer(&self) -> bool {
        self.writable
    }
    pub fn has_writers(&self) -> bool {
        self.shared.writers.get() != 0
    }
    pub fn same_pipe(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.shared, &other.shared)
    }
    /// Current byte capacity of this pipe ring buffer.
    pub fn capacity(&self) -> usize {
        self.shared.capacity.get()
    }
    /// Resize pipe capacity per Linux `F_SETPIPE_SZ` semantics.
    pub fn set_capacity(&self, requested: usize, privileged: bool) -> Result<usize, i64> {
        if requested > MAX_CAPACITY {
            return Err(if privileged { -12 } else { -1 });
        }
        let rounded = requested
            .max(MIN_RING_ALLOC)
            .checked_next_power_of_two()
            .ok_or(-12i64)?;
        if rounded > MAX_CAPACITY {
            return Err(if privileged { -12 } else { -1 });
        }
        let ring = self.shared.ring.borrow();
        if rounded < ring.total_len() {
            return Err(-16); // EBUSY
        }
        self.shared.capacity.set(rounded);
        Ok(rounded)
    }
    /// Number of unread bytes currently buffered in this pipe.
    pub fn readable_bytes(&self) -> usize {
        self.shared.ring.borrow().total_len()
    }
    /// Peek never consumes bytes. Publish to the inactive user's checked
    /// buffer before discard; do not schedule or change the pipe in between.
    pub fn peek(&self, out: &mut [u8]) -> Result<usize, Error> {
        if !self.readable {
            return Err(Error::BadEnd);
        }
        if out.is_empty() {
            return Ok(0);
        }
        if self.shared.ring.borrow().cow_bytes != 0 {
            let cap = self.shared.capacity.get();
            self.shared.ring.borrow_mut().materialize_cow(cap)?;
        }
        let ring = self.shared.ring.borrow();
        if ring.length == 0 && self.shared.writers.get() != 0 {
            return Err(Error::WouldBlock);
        }
        let (s1, s2) = ring.readable_slices(out.len());
        let n1 = s1.len();
        let n2 = s2.len();
        crate::mm::phys::fast_copy_slice(&mut out[..n1], s1);
        if n2 != 0 {
            crate::mm::phys::fast_copy_slice(&mut out[n1..n1 + n2], s2);
        }
        Ok(n1 + n2)
    }

    /// Borrow up to `max_len` readable bytes as at most two contiguous slices
    /// without an intermediate stack copy. Caller must still call `discard`.
    pub fn peek_slices<R>(
        &self,
        max_len: usize,
        f: impl FnOnce(&[u8], &[u8]) -> R,
    ) -> Result<R, Error> {
        if !self.readable {
            return Err(Error::BadEnd);
        }
        if max_len == 0 {
            return Ok(f(&[], &[]));
        }
        if self.shared.ring.borrow().cow_bytes != 0 {
            let cap = self.shared.capacity.get();
            self.shared.ring.borrow_mut().materialize_cow(cap)?;
        }
        let ring = self.shared.ring.borrow();
        if ring.length == 0 && self.shared.writers.get() != 0 {
            return Err(Error::WouldBlock);
        }
        let (s1, s2) = ring.readable_slices(max_len);
        Ok(f(s1, s2))
    }

    /// Zero-copy COW bulk write (`count >= COW_MIN_BYTES`) directly from
    /// `space` into the pipe's COW queue when the byte ring is empty.
    /// Supports both page-aligned buffers and unaligned buffers (such as
    /// `malloc(65536)` at `page + 16` in `lmbench bw_pipe`) by keeping small
    /// leading/trailing partial-page bytes alongside zero-copy full middle pages.
    ///
    /// Returns `Ok(Some(bytes))` on zero-copy commit, `Ok(None)` to fall back
    /// to ordinary byte-ring copy, or `Err(BrokenPipe / WouldBlock / BadEnd)`.
    ///
    /// # Safety
    /// Every pipe endpoint referencing this channel must drop before `space`'s
    /// backing `FramePool` drops (upheld inside `process::run`).
    pub unsafe fn try_write_cow(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        buf: usize,
        count: usize,
    ) -> Result<Option<usize>, Error> {
        if !self.writable {
            return Err(Error::BadEnd);
        }
        if count < COW_MIN_BYTES || buf.checked_add(count).is_none() {
            return Ok(None);
        }
        if !self.has_readers() {
            return Err(Error::BrokenPipe);
        }
        let mut ring = self.shared.ring.borrow_mut();
        if ring.length != 0 {
            return Ok(None);
        }
        let cap = self.shared.capacity.get();
        let free = cap.saturating_sub(ring.cow_bytes);
        if free == 0 {
            return Err(Error::WouldBlock);
        }
        let aligned = (buf & (PAGE_SIZE - 1)) == 0 && (count & (PAGE_SIZE - 1)) == 0;
        if aligned && ring.cow_lead.is_empty() && ring.cow_tail.is_empty() {
            let n_pages = (count / PAGE_SIZE).min(free / PAGE_SIZE);
            if n_pages == 0 {
                return Ok(None);
            }
            // SAFETY: caller upholds family-scoped pipe lifetime <= FramePool lifetime.
            return match unsafe { space.try_borrow_cow_pages(buf, n_pages, &mut ring.cow_pages) } {
                Ok(true) => {
                    let page_bytes = n_pages * PAGE_SIZE;
                    ring.cow_bytes += page_bytes;
                    ring.cow_ram = Some(space.identity_ram());
                    let r = self.shared.read_waiter.replace(NO_WAITER);
                    record_io_wake_hint(r);
                    Ok(Some(page_bytes))
                }
                _ => Ok(None),
            };
        }
        // Unaligned bulk write into an empty pipe (e.g. `bw_pipe` `malloc(65536)`):
        // split into `lead (< 4 KiB) + mid_pages (zero-copy COW) + tail (< 4 KiB)`.
        if ring.cow_bytes != 0 {
            return Ok(None);
        }
        let write_len = count.min(cap);
        let off = buf & (PAGE_SIZE - 1);
        let lead_len = if off == 0 { 0 } else { PAGE_SIZE - off };
        if write_len <= lead_len {
            return Ok(None);
        }
        let mid_va = buf + lead_len;
        let mid_pages = (write_len - lead_len) / PAGE_SIZE;
        if mid_pages < 3 {
            return Ok(None);
        }
        let tail_va = mid_va + mid_pages * PAGE_SIZE;
        let tail_len = write_len - lead_len - mid_pages * PAGE_SIZE;
        ring.cow_lead.clear();
        ring.cow_tail.clear();
        if lead_len != 0 {
            if ring.cow_lead.capacity() < lead_len
                && ring.cow_lead.try_reserve_exact(lead_len).is_err()
            {
                return Ok(None);
            }
            let ok = matches!(
                space.try_with_private_read_slice(buf, lead_len, |src| {
                    ring.cow_lead.extend_from_slice(src);
                }),
                Ok(Some(()))
            );
            if !ok {
                ring.cow_lead.clear();
                return Ok(None);
            }
        }
        if tail_len != 0 {
            if ring.cow_tail.capacity() < tail_len
                && ring.cow_tail.try_reserve_exact(tail_len).is_err()
            {
                ring.cow_lead.clear();
                return Ok(None);
            }
            let ok = matches!(
                space.try_with_private_read_slice(tail_va, tail_len, |src| {
                    ring.cow_tail.extend_from_slice(src);
                }),
                Ok(Some(()))
            );
            if !ok {
                ring.cow_lead.clear();
                ring.cow_tail.clear();
                return Ok(None);
            }
        }
        // SAFETY: caller upholds family-scoped pipe lifetime <= FramePool lifetime.
        match unsafe { space.try_borrow_cow_pages(mid_va, mid_pages, &mut ring.cow_pages) } {
            Ok(true) => {
                ring.cow_bytes = write_len;
                ring.cow_ram = Some(space.identity_ram());
                let r = self.shared.read_waiter.replace(NO_WAITER);
                record_io_wake_hint(r);
                Ok(Some(write_len))
            }
            _ => {
                ring.cow_lead.clear();
                ring.cow_tail.clear();
                Ok(None)
            }
        }
    }

    /// Zero-copy COW read from the pipe's COW queue into `space`, handling both
    /// page-aligned buffers and matching-offset unaligned buffers (`bw_pipe`).
    /// Returns `Ok(Some(bytes))` on zero-copy install, `Ok(None)` to fall back
    /// to ordinary byte-ring read (which materializes cleanly), or `Err(...)`.
    ///
    /// # Safety
    /// Every queued COW page must originate from `space`'s `FramePool` and
    /// outlive `space` (upheld for family-scoped pipes inside `process::run`).
    pub unsafe fn try_read_cow(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        buf: usize,
        count: usize,
    ) -> Result<Option<usize>, Error> {
        if !self.readable {
            return Err(Error::BadEnd);
        }
        if count < PAGE_SIZE || buf.checked_add(count).is_none() {
            return Ok(None);
        }
        let mut ring = self.shared.ring.borrow_mut();
        if ring.length != 0 {
            return Ok(None);
        }
        if ring.cow_bytes == 0 {
            return if self.shared.writers.get() != 0 {
                Err(Error::WouldBlock)
            } else {
                Ok(Some(0))
            };
        }
        let lead_len = ring.cow_lead.len();
        let tail_len = ring.cow_tail.len();
        if lead_len == 0 && tail_len == 0 {
            let n_pages = (count / PAGE_SIZE).min(ring.cow_pages.len());
            if n_pages == 0 {
                return Ok(None);
            }
            if (buf & (PAGE_SIZE - 1)) == 0 {
                // SAFETY: caller upholds same-pool lifetime contract.
                return match unsafe { space.try_install_cow_pages(buf, &ring.cow_pages, n_pages) } {
                    Ok(true) => {
                        for _ in 0..n_pages {
                            ring.cow_pages.pop_front();
                        }
                        let page_bytes = n_pages * PAGE_SIZE;
                        ring.cow_bytes -= page_bytes;
                        let w = self.shared.write_waiter.replace(NO_WAITER);
                        record_io_wake_hint(w);
                        Ok(Some(page_bytes))
                    }
                    _ => Ok(None),
                };
            }
            // Mismatched page offset (e.g. `lmbench bw_pipe`: writer `valloc(64K)`
            // offset=0, reader `valloc(68K)+128` offset=128): zero-copy page
            // remapping is impossible, so stream directly from `cow_pages` into
            // pre-validated destination pages in ONE pass instead of materializing
            // into `ring.bytes` and copying twice.
            const MAX_DIRECT_COW_PAGES: usize = 16;
            let take_pages = n_pages.min(MAX_DIRECT_COW_PAGES);
            let off = buf & (PAGE_SIZE - 1);
            let first_chunk = PAGE_SIZE - off;
            let mut dst_bases = [0usize; MAX_DIRECT_COW_PAGES + 1];
            let mut cursor = UserL0Cursor::new();
            let Some(b0) = cursor.resolve_private_write_page_base(space, buf, first_chunk) else {
                return Ok(None);
            };
            dst_bases[0] = b0;
            for (i, slot) in dst_bases.iter_mut().enumerate().take(take_pages).skip(1) {
                let va = (buf & !(PAGE_SIZE - 1)) + i * PAGE_SIZE;
                let Some(bi) = cursor.resolve_private_write_page_base(space, va, PAGE_SIZE) else {
                    return Ok(None);
                };
                *slot = bi;
            }
            let last_va = (buf & !(PAGE_SIZE - 1)) + take_pages * PAGE_SIZE;
            let Some(blast) = cursor.resolve_private_write_page_base(space, last_va, off) else {
                return Ok(None);
            };
            dst_bases[take_pages] = blast;
            let mut src_bases = [0usize; MAX_DIRECT_COW_PAGES];
            for (i, slot) in src_bases.iter_mut().enumerate().take(take_pages) {
                *slot = phys::phys_to_virt(ring.cow_pages[i].address());
            }
            // SAFETY: `src_bases[0..take_pages]` are live owned COW RAM frames
            // kept alive in `ring.cow_pages` during the copy; `dst_bases[0..=take_pages]`
            // are validated private-writable user RAM pages strictly disjoint from
            // read-only COW frames on the sole hart with SIE=0; `0 < off < PAGE_SIZE`.
            unsafe {
                phys::copy_pages_offset(src_bases.as_ptr(), dst_bases.as_ptr(), take_pages, off);
            }
            for _ in 0..take_pages {
                ring.cow_pages.pop_front();
            }
            let page_bytes = take_pages * PAGE_SIZE;
            ring.cow_bytes -= page_bytes;
            let w = self.shared.write_waiter.replace(NO_WAITER);
            record_io_wake_hint(w);
            return Ok(Some(page_bytes));
        }
        // Matching-offset unaligned read consuming the entire COW chunk atomically.
        if count < ring.cow_bytes || ((buf + lead_len) & (PAGE_SIZE - 1)) != 0 {
            return Ok(None);
        }
        let n_pages = ring.cow_pages.len();
        let mid_va = buf + lead_len;
        let tail_va = mid_va + n_pages * PAGE_SIZE;
        let lead_dst = if lead_len != 0 {
            let Some(pa_rw) = space.resolve_private_write_page(buf, lead_len) else {
                return Ok(None);
            };
            ((pa_rw & !(PAGE_SIZE - 1)) + (buf & (PAGE_SIZE - 1))) as *mut u8
        } else {
            core::ptr::null_mut()
        };
        let tail_dst = if tail_len != 0 {
            let Some(pa_rw) = space.resolve_private_write_page(tail_va, tail_len) else {
                return Ok(None);
            };
            ((pa_rw & !(PAGE_SIZE - 1)) + (tail_va & (PAGE_SIZE - 1))) as *mut u8
        } else {
            core::ptr::null_mut()
        };
        // SAFETY: caller upholds same-pool lifetime contract; `[mid_va, tail_va)`
        // is strictly disjoint from `buf`'s lead page and `tail_va`'s tail page.
        match unsafe { space.try_install_cow_pages(mid_va, &ring.cow_pages, n_pages) } {
            Ok(true) => {
                if lead_len != 0 {
                    // SAFETY: `lead_dst` is validated writable RAM disjoint from `cow_lead`.
                    unsafe {
                        phys::fast_copy_nonoverlapping(ring.cow_lead.as_ptr(), lead_dst, lead_len);
                    }
                }
                if tail_len != 0 {
                    // SAFETY: `tail_dst` is validated writable RAM disjoint from `cow_tail`.
                    unsafe {
                        phys::fast_copy_nonoverlapping(ring.cow_tail.as_ptr(), tail_dst, tail_len);
                    }
                }
                let total = ring.cow_bytes;
                ring.cow_lead.clear();
                ring.cow_pages.clear();
                ring.cow_tail.clear();
                ring.cow_bytes = 0;
                let w = self.shared.write_waiter.replace(NO_WAITER);
                record_io_wake_hint(w);
                Ok(Some(total))
            }
            _ => Ok(None),
        }
    }

    /// Ultra-fast inline 1..=8 byte read from an already-populated contiguous
    /// byte ring (`lat_ctx` 4-byte / `lat_pipe` 1-byte in-trap handoff), using
    /// `try_borrow_mut` to omit panic cold stubs and specializing 1/4-byte loads.
    ///
    /// # Safety
    /// `dst` must be valid for writes of `max_len` bytes and disjoint from the
    /// pipe ring buffer on the sole hart with SIE=0.
    #[inline(always)]
    pub unsafe fn try_take_small(&self, dst: *mut u8, max_len: usize) -> Option<usize> {
        if !self.readable || max_len == 0 || max_len > 8 {
            return None;
        }
        let mut ring = self.shared.ring.try_borrow_mut().ok()?;
        if ring.cow_bytes != 0 || ring.length == 0 {
            return None;
        }
        let count = max_len.min(ring.length);
        let cap = ring.bytes.len();
        let end = ring.head + count;
        if end > cap {
            return None;
        }
        // SAFETY: `ring.head + count <= cap == ring.bytes.len()`, disjoint `dst`.
        unsafe {
            let src = ring.bytes.as_ptr().add(ring.head);
            if count == 4 {
                (dst as *mut u32).write_unaligned((src as *const u32).read_unaligned());
            } else if count == 1 {
                *dst = *src;
            } else {
                core::ptr::copy_nonoverlapping(src, dst, count);
            }
        }
        ring.length -= count;
        ring.head = if ring.length == 0 || end >= cap {
            0
        } else {
            end
        };
        let w = self.shared.write_waiter.replace(NO_WAITER);
        record_io_wake_hint(w);
        Some(count)
    }

    /// Return raw pointers for pure-assembly 1..=8 byte empty-pipe writes when
    /// the pipe ring is already allocated (`>= 8` bytes, 8B-aligned) and this
    /// endpoint is writable with live readers.
    #[inline(always)]
    pub fn small_write_ptrs(&self) -> Option<SmallPipeWritePtrs> {
        if !self.writable || self.shared.readers.get() == 0 {
            return None;
        }
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `ring`.
        let ring = unsafe { &mut *self.shared.ring.as_ptr() };
        if ring.bytes.len() < 8 || !(ring.bytes.as_ptr() as usize).is_multiple_of(8) {
            return None;
        }
        Some(SmallPipeWritePtrs {
            buf: ring.bytes.as_mut_ptr(),
            len_ptr: &mut ring.length as *mut usize,
            head_ptr: &mut ring.head as *mut usize,
            cow_ptr: &ring.cow_bytes as *const usize,
            readers_ptr: self.shared.readers.as_ptr() as *const usize,
            waiter_ptr: self.shared.read_waiter.as_ptr(),
        })
    }

    /// Ultra-fast inline 1..=8 byte write into an already-allocated empty byte
    /// ring (`lat_ctx` 4-byte / `lat_pipe` 1-byte express write), avoiding
    /// out-of-line `Endpoint::write` call and `RefCell` panic cold stubs.
    ///
    /// # Safety
    /// `src` must be valid for reads of `len` bytes and disjoint from the pipe
    /// ring buffer on the sole hart with SIE=0.
    #[inline(always)]
    pub unsafe fn try_write_small_empty(&self, src: *const u8, len: usize) -> Option<usize> {
        if !self.writable || len == 0 || len > 8 || !self.has_readers() {
            return None;
        }
        let mut ring = self.shared.ring.try_borrow_mut().ok()?;
        if ring.length != 0 || ring.cow_bytes != 0 || len > ring.bytes.len() {
            return None;
        }
        // SAFETY: `len <= ring.bytes.len()`, disjoint `src`.
        unsafe {
            let dst = ring.bytes.as_mut_ptr();
            if len == 4 {
                (dst as *mut u32).write_unaligned((src as *const u32).read_unaligned());
            } else if len == 1 {
                *dst = *src;
            } else {
                core::ptr::copy_nonoverlapping(src, dst, len);
            }
        }
        ring.head = 0;
        ring.length = len;
        let r = self.shared.read_waiter.replace(NO_WAITER);
        record_io_wake_hint(r);
        Some(len)
    }

    /// Single-borrow read + discard for already-validated private-writable user
    /// buffers (`lat_pipe` / `lat_ctx` in-trap handoff and express small pipe read).
    /// Avoids the double `RefCell` borrow of `peek` + `discard`.
    #[inline]
    pub fn take_into(&self, out: &mut [u8]) -> Result<usize, Error> {
        if !self.readable {
            return Err(Error::BadEnd);
        }
        if out.is_empty() {
            return Ok(0);
        }
        let mut ring = self.shared.ring.borrow_mut();
        if ring.cow_bytes != 0 {
            let cap = self.shared.capacity.get();
            ring.materialize_cow(cap)?;
        }
        if ring.length == 0 {
            return if self.shared.writers.get() != 0 {
                Err(Error::WouldBlock)
            } else {
                Ok(0)
            };
        }
        let count = out.len().min(ring.length);
        let cap = ring.bytes.len();
        let first = count.min(cap - ring.head);
        if count <= 8 && first == count {
            // Fast small-token copy (1-byte `lat_pipe` / 4-byte `lat_ctx`).
            // SAFETY: `ring.head + count <= cap == ring.bytes.len()`, disjoint `out`.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    ring.bytes.as_ptr().add(ring.head),
                    out.as_mut_ptr(),
                    count,
                );
            }
        } else {
            phys::fast_copy_slice(&mut out[..first], &ring.bytes[ring.head..ring.head + first]);
            if first < count {
                phys::fast_copy_slice(&mut out[first..count], &ring.bytes[..count - first]);
            }
        }
        ring.length -= count;
        let end = ring.head + count;
        ring.head = if ring.length == 0 {
            0
        } else if end >= cap {
            end - cap
        } else {
            end
        };
        let w = self.shared.write_waiter.replace(NO_WAITER);
        record_io_wake_hint(w);
        Ok(count)
    }

    pub fn discard(&self, count: usize) -> Result<(), Error> {
        if !self.readable {
            return Err(Error::BadEnd);
        }
        let mut ring = self.shared.ring.borrow_mut();
        if count > ring.length {
            return Err(Error::Invalid);
        }
        if count != 0 {
            let cap = ring.bytes.len();
            ring.length -= count;
            let end = ring.head + count;
            ring.head = if ring.length == 0 {
                0
            } else if end >= cap {
                end - cap
            } else {
                end
            };
            let w = self.shared.write_waiter.replace(NO_WAITER);
            record_io_wake_hint(w);
        }
        Ok(())
    }
    pub fn has_readers(&self) -> bool {
        self.shared.readers.get() != 0
    }
    /// Atomic writes up to PIPE_BUF either commit all input or block. Larger
    /// caller requests may commit a bounded prefix. No partial commit on error.
    pub fn write(&self, input: &[u8], atomic: bool) -> Result<usize, Error> {
        if !self.writable {
            return Err(Error::BadEnd);
        }
        if input.is_empty() {
            return Ok(0);
        }
        if !self.has_readers() {
            return Err(Error::BrokenPipe);
        }
        let mut ring = self.shared.ring.borrow_mut();
        let cap = self.shared.capacity.get();
        // Fast path for small token writes into an already-allocated empty byte
        // ring (1-byte `lat_pipe`, 4-byte `lat_ctx`, `hackbench`).
        if ring.length == 0
            && ring.cow_bytes == 0
            && input.len() <= 8
            && input.len() <= ring.bytes.len()
        {
            // SAFETY: `input.len() <= ring.bytes.len()`, disjoint buffers.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    input.as_ptr(),
                    ring.bytes.as_mut_ptr(),
                    input.len(),
                );
            }
            ring.head = 0;
            ring.length = input.len();
            let r = self.shared.read_waiter.replace(NO_WAITER);
            record_io_wake_hint(r);
            return Ok(input.len());
        }
        let free = cap.saturating_sub(ring.total_len());
        if free == 0 || (atomic && input.len() > free) {
            return Err(Error::WouldBlock);
        }
        ring.materialize_cow(cap)?;
        let count = input.len().min(free);
        let needed = ring.length + count;
        ring.ensure_capacity(needed, cap)?;
        let (s1, s2) = ring.writable_slices_mut(count);
        let n1 = s1.len();
        let n2 = s2.len();
        crate::mm::phys::fast_copy_slice(s1, &input[..n1]);
        if n2 != 0 {
            crate::mm::phys::fast_copy_slice(s2, &input[n1..n1 + n2]);
        }
        ring.length += count;
        if count != 0 {
            let r = self.shared.read_waiter.replace(NO_WAITER);
            record_io_wake_hint(r);
        }
        Ok(count)
    }

    /// Reserve up to `want` writable tail bytes as at most two contiguous
    /// slices and invoke `f(s1, s2)` to populate them directly. Commits the
    /// byte count returned by `f` on `Ok(n)` without an intermediate copy.
    pub fn write_with<E>(
        &self,
        want: usize,
        atomic: bool,
        f: impl FnOnce(&mut [u8], &mut [u8]) -> Result<usize, E>,
    ) -> Result<Result<usize, E>, Error> {
        if !self.writable {
            return Err(Error::BadEnd);
        }
        if want == 0 {
            return Ok(Ok(0));
        }
        if !self.has_readers() {
            return Err(Error::BrokenPipe);
        }
        let mut ring = self.shared.ring.borrow_mut();
        let cap = self.shared.capacity.get();
        let free = cap.saturating_sub(ring.total_len());
        if free == 0 || (atomic && want > free) {
            return Err(Error::WouldBlock);
        }
        ring.materialize_cow(cap)?;
        let count = want.min(free);
        let needed = ring.length + count;
        ring.ensure_capacity(needed, cap)?;
        let (s1, s2) = ring.writable_slices_mut(count);
        match f(s1, s2) {
            Ok(written) => {
                debug_assert!(written <= count);
                ring.length += written;
                if written != 0 {
                    let r = self.shared.read_waiter.replace(NO_WAITER);
                    record_io_wake_hint(r);
                }
                Ok(Ok(written))
            }
            Err(err) => Ok(Err(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn byte_order_wrap_eof_and_peer_liveness() {
        let (read, write) = pair().unwrap();
        let mut out = [0; CAPACITY];
        assert_eq!(read.peek(&mut out), Err(Error::WouldBlock));
        assert_eq!(write.write(&[b'a'; CAPACITY], true), Ok(CAPACITY));
        assert_eq!(read.peek(&mut out[..3000]), Ok(3000));
        assert!(out[..3000].iter().all(|&b| b == b'a'));
        read.discard(3000).unwrap();
        assert_eq!(write.write(&[b'b'; 3000], true), Ok(3000));
        drop(write);
        assert_eq!(read.peek(&mut out), Ok(CAPACITY));
        assert!(out[..CAPACITY - 3000].iter().all(|&b| b == b'a'));
        assert!(out[CAPACITY - 3000..].iter().all(|&b| b == b'b'));
        read.discard(CAPACITY).unwrap();
        assert_eq!(read.peek(&mut out), Ok(0));
    }
    #[test]
    fn atomic_capacity_and_failed_publish_do_not_consume() {
        let (read, write) = pair().unwrap();
        write.write(&[1; CAPACITY - 2], true).unwrap();
        assert_eq!(write.write(b"abc", true), Err(Error::WouldBlock));
        assert_eq!(write.write(b"abc", false), Ok(2));
        let mut out = [0; CAPACITY];
        assert_eq!(read.peek(&mut out), Ok(CAPACITY));
        assert_eq!(read.peek(&mut out), Ok(CAPACITY));
        assert_eq!(&out[CAPACITY - 2..], b"ab");
        assert_eq!(read.discard(CAPACITY + 1), Err(Error::Invalid));
        drop(read);
        assert_eq!(write.write(b"x", true), Err(Error::BrokenPipe));
        assert_eq!(write.write(b"", true), Ok(0));
    }
    #[test]
    fn partial_discard_after_peek_preserves_remaining_bytes_across_wrap() {
        let (read, write) = pair().unwrap();
        assert_eq!(write.write(&[b'x'; CAPACITY - 4], true), Ok(CAPACITY - 4));
        let mut scratch = [0; CAPACITY];
        assert_eq!(read.peek(&mut scratch[..CAPACITY - 4]), Ok(CAPACITY - 4));
        read.discard(CAPACITY - 4).unwrap();
        assert_eq!(write.write(b"ABCDEF", true), Ok(6));
        let mut out = [0; 6];
        assert_eq!(read.peek(&mut out), Ok(6));
        assert_eq!(&out, b"ABCDEF");
        // Simulate a later vector fault after committing a 2-byte prefix.
        read.discard(2).unwrap();
        let mut rest = [0; 6];
        assert_eq!(read.peek(&mut rest), Ok(4));
        assert_eq!(&rest[..4], b"CDEF");
        read.discard(4).unwrap();
        drop(write);
        assert_eq!(read.peek(&mut rest), Ok(0));
    }
    #[test]
    fn endpoints_have_one_identity_and_enforce_direction() {
        let (read, write) = pair().unwrap();
        assert_eq!(read.inode(), write.inode());
        assert_eq!(read.capacity(), CAPACITY);
        assert_eq!(write.capacity(), CAPACITY);
        assert_eq!(read.write(b"x", true), Err(Error::BadEnd));
        assert_eq!(write.peek(&mut [0]), Err(Error::BadEnd));
    }
    #[test]
    fn capacity_and_readable_bytes_track_ring_occupancy_across_wrap() {
        let (read, write) = pair().unwrap();
        assert_eq!(read.readable_bytes(), 0);
        assert_eq!(write.readable_bytes(), 0);
        assert_eq!(write.write(&[b'a'; CAPACITY - 10], true), Ok(CAPACITY - 10));
        assert_eq!(read.readable_bytes(), CAPACITY - 10);
        assert_eq!(write.readable_bytes(), CAPACITY - 10);
        let mut out = [0; CAPACITY];
        assert_eq!(read.peek(&mut out[..CAPACITY - 100]), Ok(CAPACITY - 100));
        read.discard(CAPACITY - 100).unwrap();
        assert_eq!(read.readable_bytes(), 90);
        assert_eq!(write.write(b"wrap", true), Ok(4));
        assert_eq!(write.readable_bytes(), 94);
        assert_eq!(read.readable_bytes(), 94);
        assert_eq!(read.peek(&mut out[..94]), Ok(94));
        read.discard(94).unwrap();
        drop(write);
        assert_eq!(read.readable_bytes(), 0);
    }

    #[test]
    fn take_into_and_small_empty_write_preserve_fifo() {
        let (read, write) = pair().unwrap();
        // Prime backing ring, then exercise small empty-ring fast write + take_into.
        assert_eq!(write.write(b"a", true), Ok(1));
        let mut buf = [0u8; 8];
        assert_eq!(read.take_into(&mut buf[..1]), Ok(1));
        assert_eq!(buf[0], b'a');
        for i in 0u8..32 {
            let src = [i, i.wrapping_add(1), i.wrapping_add(2), i.wrapping_add(3)];
            assert_eq!(write.write(&src, true), Ok(4));
            assert_eq!(read.take_into(&mut buf[..4]), Ok(4));
            assert_eq!(&buf[..4], &src);
        }
        assert_eq!(read.take_into(&mut buf[..1]), Err(Error::WouldBlock));
        drop(write);
        assert_eq!(read.take_into(&mut buf[..1]), Ok(0));
    }
}
