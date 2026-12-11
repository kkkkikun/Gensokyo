//! Bounded anonymous byte pipes, owned by the shared open-description pool.
//!
//! Each endpoint is deliberately not Clone: dup/fork share the existing open
//! description, so its final Drop changes peer liveness exactly once. No user
//! reference or waiter lives in this object. The process family owns blocked
//! continuations. Rc/Cell/RefCell require the existing sole-hart SIE=0 boundary.

use alloc::{rc::Rc, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicU16, AtomicUsize, Ordering},
};

const NO_WAITER: u16 = u16::MAX;
static IO_WAKE_HINT: AtomicU16 = AtomicU16::new(NO_WAITER);

/// Record a thread slot index that was just made potentially runnable by a
/// pipe or socket I/O completion. Used by the scheduler for O(1) direct handoff.
#[inline]
pub fn record_io_wake_hint(thread_idx: u16) {
    if thread_idx != NO_WAITER {
        IO_WAKE_HINT.store(thread_idx, Ordering::Relaxed);
    }
}

/// Consume the most recently recorded I/O wakeup hint, if any.
#[inline]
pub fn take_io_wake_hint() -> Option<usize> {
    let v = IO_WAKE_HINT.swap(NO_WAITER, Ordering::Relaxed);
    if v == NO_WAITER {
        None
    } else {
        Some(v as usize)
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
}
impl Ring {
    const fn empty() -> Self {
        Self {
            bytes: Vec::new(),
            head: 0,
            length: 0,
        }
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
        next.resize(target, 0);
        if self.length > 0 {
            let cap = self.bytes.len();
            let first = self.length.min(cap - self.head);
            next[..first].copy_from_slice(&self.bytes[self.head..self.head + first]);
            if first < self.length {
                next[first..self.length].copy_from_slice(&self.bytes[..self.length - first]);
            }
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
        let tail = (self.head + self.length) % cap;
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
        let length = self.shared.ring.borrow().length;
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
    pub fn set_write_waiter(&self, thread_idx: u16) {
        self.shared.write_waiter.set(thread_idx);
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
        if rounded < ring.length {
            return Err(-16); // EBUSY
        }
        self.shared.capacity.set(rounded);
        Ok(rounded)
    }
    /// Number of unread bytes currently buffered in this pipe.
    pub fn readable_bytes(&self) -> usize {
        self.shared.ring.borrow().length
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
        let ring = self.shared.ring.borrow();
        if ring.length == 0 && self.shared.writers.get() != 0 {
            return Err(Error::WouldBlock);
        }
        let (s1, s2) = ring.readable_slices(max_len);
        Ok(f(s1, s2))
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
            ring.head = (ring.head + count) % cap;
            ring.length -= count;
            if ring.length == 0 {
                ring.head = 0;
            }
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
        let free = cap.saturating_sub(ring.length);
        if free == 0 || (atomic && input.len() > free) {
            return Err(Error::WouldBlock);
        }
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
        let free = cap.saturating_sub(ring.length);
        if free == 0 || (atomic && want > free) {
            return Err(Error::WouldBlock);
        }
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
}
