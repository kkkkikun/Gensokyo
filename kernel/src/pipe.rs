//! Bounded anonymous byte pipes, owned by the shared open-description pool.
//!
//! Each endpoint is deliberately not Clone: dup/fork share the existing open
//! description, so its final Drop changes peer liveness exactly once. No user
//! reference or waiter lives in this object. The process family owns blocked
//! continuations. Rc/Cell/RefCell require the existing sole-hart SIE=0 boundary.

use alloc::rc::Rc;
use core::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicUsize, Ordering},
};

pub const CAPACITY: usize = 4096;
pub const PIPE_BUF: usize = 4096;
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
    bytes: [u8; CAPACITY],
    head: usize,
    length: usize,
}
struct Shared {
    ring: RefCell<Ring>,
    readers: Cell<usize>,
    writers: Cell<usize>,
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
            ring: RefCell::new(Ring {
                bytes: [0; CAPACITY],
                head: 0,
                length: 0,
            }),
            readers: Cell::new(0),
            writers: Cell::new(0),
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
            self.shared.readers.set(
                self.shared
                    .readers
                    .get()
                    .checked_sub(1)
                    .expect("owned pipe reader"),
            );
        }
        if self.writable {
            self.shared.writers.set(
                self.shared
                    .writers
                    .get()
                    .checked_sub(1)
                    .expect("owned pipe writer"),
            );
        }
    }
}

pub fn pair() -> Result<(Endpoint, Endpoint), Error> {
    let inode = NEXT_INODE
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| Error::Exhausted)?;
    let shared = Rc::try_new(Shared {
        ring: RefCell::new(Ring {
            bytes: [0; CAPACITY],
            head: 0,
            length: 0,
        }),
        readers: Cell::new(1),
        writers: Cell::new(1),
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
        Readiness {
            readable: self.readable && length != 0,
            writable: self.writable && length < CAPACITY,
            hangup: self.readable && self.shared.writers.get() == 0,
            error: self.writable && self.shared.readers.get() == 0,
        }
    }

    pub fn inode(&self) -> u64 {
        self.shared.inode
    }
    pub fn is_reader(&self) -> bool {
        self.readable
    }
    /// Fixed byte capacity of this anonymous pipe ring buffer.
    pub fn capacity(&self) -> usize {
        CAPACITY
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
        let count = out.len().min(ring.length);
        for (i, byte) in out[..count].iter_mut().enumerate() {
            *byte = ring.bytes[(ring.head + i) % CAPACITY];
        }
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
        ring.head = (ring.head + count) % CAPACITY;
        ring.length -= count;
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
        let free = CAPACITY - ring.length;
        if free == 0 || (atomic && input.len() > free) {
            return Err(Error::WouldBlock);
        }
        let count = input.len().min(free);
        for (i, byte) in input[..count].iter().enumerate() {
            let at = (ring.head + ring.length + i) % CAPACITY;
            ring.bytes[at] = *byte;
        }
        ring.length += count;
        Ok(count)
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
        assert!(out[..1096].iter().all(|&b| b == b'a'));
        assert!(out[1096..].iter().all(|&b| b == b'b'));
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
