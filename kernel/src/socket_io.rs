//! In-kernel loopback IPv4 (`AF_INET`) and UNIX domain (`AF_UNIX`) sockets.
//!
//! Implements non-blocking and blocking TCP stream rings (`StreamRing`),
//! UDP/UNIX datagram queues, socketpairs, `bind`/`listen`/`accept4`/`connect`,
//! `sendto`/`recvfrom`/`sendmsg`/`recvmsg`/`sendmmsg`/`recvmmsg`, `shutdown`,
//! and `setsockopt`/`getsockopt` without external network stack dependencies.
//!
//! # Performance & Ownership Invariants
//! - Large loopback TCP transfers support zero-copy COW page flipping between
//!   peer address spaces, while large loopback UDP packets (`>= 16 KiB`) use
//!   pooled `Box<CowDatagram>` interior page gifting (`DatagramPayload::Cow`)
//!   to keep small-packet `Datagram` descriptors compact (~32 B).
//! - A global `STREAM_HEAP_BUDGET` applies `-EAGAIN` backpressure under heavy
//!   socketpair fan-out (e.g., 400-task `hackbench`) so the kernel heap cannot
//!   be exhausted.
//! - Lockless single-hart generation counters (`DATAGRAM_ROUTE_GEN` /
//!   `STREAM_PEER_GEN`) invalidate per-slice express FD route caches whenever
//!   socket bindings or peer connections change.

use super::{fd_error, FileOutcome, Files, Target};
use crate::syscall::FileRequest;
use alloc::{
    collections::VecDeque,
    rc::{Rc, Weak},
    vec::Vec,
};
use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use gensokyo::{
    fd,
    mm::{
        owned::OwnedFrames,
        paging::PAGE_SIZE,
        phys::{self, IdentityRam},
        user::UserAddressSpace,
    },
};

/// Monotonic generation bumped on datagram bind/disconnect so UDP `socket_send`
/// validates its cached route without borrowing `self.network`.
static DATAGRAM_ROUTE_GEN: AtomicU64 = AtomicU64::new(1);

/// Monotonic generation bumped whenever any stream `Socket` drops so connected
/// loopback sockets can dereference their cached peer `*const RefCell<Socket>`
/// on hot `sendto`/`recvfrom`/`events` paths without per-call `Weak::upgrade`.
static STREAM_PEER_GEN: AtomicU64 = AtomicU64::new(1);

/// Total live kernel-heap bytes currently allocated across all `StreamRing`
/// byte buffers. Updated on growth and in `Drop for StreamRing`.
static STREAM_HEAP_BYTES: AtomicUsize = AtomicUsize::new(0);

/// Hint set when a loopback UDP `socket_send` fills a receiver's queue past
/// the near-full watermark so `try_fast_file_syscall` yields before packets drop.
static UDP_YIELD_HINT: AtomicBool = AtomicBool::new(false);

#[inline(always)]
pub(crate) fn take_udp_yield_hint() -> bool {
    UDP_YIELD_HINT.swap(false, Ordering::Relaxed)
}

const NONBLOCK: u32 = 0x800;
const CLOEXEC: u32 = 0x80000;
const PEEK: usize = 0x2;
const DONTWAIT: usize = 0x40;
const LOOPBACK: u32 = 0x7f000001;
/// Real Linux loopback (`lo`, MTU 65536) IPv4 TCP MSS (`65535 - 20 IP - 20 TCP - 12 TS`).
const LOOPBACK_TCP_MSS: u32 = 65483;
const STREAM_CAP: usize = 1024 * 1024;
const MIN_STREAM_ALLOC: usize = 1024;
/// Soft ceiling on combined kernel-heap bytes across all live `StreamRing`
/// byte buffers so multi-hundred-socket workloads (e.g. `hackbench` with 200
/// socketpairs) apply `EAGAIN` backpressure instead of exhausting the 16 MiB
/// kernel heap and starving `fork()`/`execve()`. Zero-copy `cow_pages` are
/// backed by physical RAM frames and do not count against this heap budget.
const STREAM_HEAP_BUDGET: usize = 4 * 1024 * 1024;
const COW_MIN_BYTES: usize = 4 * PAGE_SIZE;
const QUEUE_CAP: usize = 1024;
const COW_UDP_YIELD_MARK: usize = 256;
const DATAGRAM_POOL_CAP: usize = 1024;
type Endpoint = Rc<RefCell<Socket>>;
type CachedDatagramRoute = (Address, u64, Weak<RefCell<Socket>>, *const RefCell<Socket>);

/// Power-of-two contiguous ring buffer for connected loopback streams, paired
/// with an optional FIFO queue of read-only COW frames for zero-copy page-aligned
/// bulk transfers (>= 16 KiB). Invariant: `length == 0 || cow_bytes == 0`.
struct StreamRing {
    bytes: Vec<u8>,
    head: usize,
    length: usize,
    cow_pages: VecDeque<Rc<OwnedFrames<'static, 'static>>>,
    cow_head_off: usize,
    cow_bytes: usize,
    cow_ram: Option<IdentityRam>,
}

impl Drop for StreamRing {
    fn drop(&mut self) {
        let cap = self.bytes.len();
        if cap != 0 {
            STREAM_HEAP_BYTES.fetch_sub(cap, Ordering::Relaxed);
        }
    }
}

impl StreamRing {
    const fn new() -> Self {
        Self {
            bytes: Vec::new(),
            head: 0,
            length: 0,
            cow_pages: VecDeque::new(),
            cow_head_off: 0,
            cow_bytes: 0,
            cow_ram: None,
        }
    }

    #[inline]
    fn len(&self) -> usize {
        self.length + self.cow_bytes
    }

    #[inline]
    fn byte_len(&self) -> usize {
        self.length
    }

    #[inline]
    fn has_cow(&self) -> bool {
        self.cow_bytes != 0
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.length == 0 && self.cow_bytes == 0
    }

    /// Preserve strict FIFO ordering when a non-COW write or `recvmsg` arrives
    /// while zero-copy COW pages are queued: copy queued COW pages into `bytes`.
    #[inline(never)]
    fn materialize_cow_to_bytes(&mut self) -> Result<(), i64> {
        if self.cow_bytes == 0 {
            return Ok(());
        }
        let ram = self.cow_ram.expect("cow_ram present when cow_bytes > 0");
        self.ensure_capacity(self.length + self.cow_bytes)?;
        #[cfg(feature = "perf-profile")]
        crate::perf_prof::record_stream(
            crate::perf_prof::StreamBytes::Materialized,
            self.cow_bytes,
        );
        while let Some(page) = self.cow_pages.pop_front() {
            let off = self.cow_head_off;
            self.cow_head_off = 0;
            let n = PAGE_SIZE - off;
            let phys = gensokyo::mm::PhysAddr(page.address().0 + off);
            // SAFETY: `page` is an owned live RAM frame vouchered by `ram`.
            unsafe {
                phys::with_identity_slice(&ram, phys, n, |src| {
                    self.push_slice(src);
                });
            }
        }
        self.cow_bytes = 0;
        Ok(())
    }

    #[inline]
    fn byte_capacity_limit(&self) -> usize {
        let used = STREAM_HEAP_BYTES.load(Ordering::Relaxed);
        if used + STREAM_CAP <= STREAM_HEAP_BUDGET {
            return STREAM_CAP;
        }
        self.byte_capacity_limit_slow(self.bytes.len(), used)
    }

    #[inline(never)]
    fn byte_capacity_limit_slow(&self, cur: usize, used: usize) -> usize {
        if used >= STREAM_HEAP_BUDGET {
            return cur.max(MIN_STREAM_ALLOC);
        }
        let headroom = STREAM_HEAP_BUDGET - used;
        let mut cap = cur.max(MIN_STREAM_ALLOC);
        while cap < STREAM_CAP {
            let next = (cap * 2).min(STREAM_CAP);
            if next - cur > headroom {
                break;
            }
            cap = next;
        }
        cap
    }

    #[inline]
    fn writable_bytes(&self) -> usize {
        if self.cow_bytes != 0 {
            STREAM_CAP.saturating_sub(self.len())
        } else {
            self.byte_capacity_limit().saturating_sub(self.length)
        }
    }

    #[inline]
    fn ensure_capacity(&mut self, needed: usize) -> Result<(), i64> {
        if needed <= self.bytes.len() {
            return Ok(());
        }
        self.grow_capacity(needed)
    }

    #[inline(never)]
    fn grow_capacity(&mut self, needed: usize) -> Result<(), i64> {
        let cur = self.bytes.len();
        let target = needed
            .next_power_of_two()
            .clamp(MIN_STREAM_ALLOC, STREAM_CAP);
        let mut next = Vec::new();
        if next.try_reserve_exact(target).is_err() {
            return Err(if self.length > 0 { -11 } else { -12 });
        }
        // SAFETY: `try_reserve_exact(target)` guarantees `next.capacity() >= target`
        // writable bytes. Copy live `[0..self.length)` from `self.bytes` via wide
        // copy and zero `[self.length..target)` via `fast_zero_bytes` (Zicboz/LASX)
        // before `set_len(target)`, avoiding byte-by-byte `memset`/`memcpy` stalls
        // (~390-760 us on 64-128 KiB growth under `-icount` that delayed RT tasks).
        unsafe {
            let dst = next.as_mut_ptr();
            if self.length > 0 {
                let first = self.length.min(cur - self.head);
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
        STREAM_HEAP_BYTES.fetch_add(target - cur, Ordering::Relaxed);
        Ok(())
    }

    #[inline]
    fn push_slice(&mut self, src: &[u8]) {
        let count = src.len();
        if count == 0 {
            return;
        }
        let cap = self.bytes.len();
        let tail = (self.head + self.length) & (cap - 1);
        let first = count.min(cap - tail);
        gensokyo::mm::phys::fast_copy_slice(&mut self.bytes[tail..tail + first], &src[..first]);
        if first < count {
            gensokyo::mm::phys::fast_copy_slice(&mut self.bytes[..count - first], &src[first..]);
        }
        self.length += count;
    }

    #[inline]
    fn as_slices(&self) -> (&[u8], &[u8]) {
        if self.length == 0 {
            return (&[], &[]);
        }
        let cap = self.bytes.len();
        let first = self.length.min(cap - self.head);
        let s1 = &self.bytes[self.head..self.head + first];
        let s2 = if first < self.length {
            &self.bytes[..self.length - first]
        } else {
            &[]
        };
        (s1, s2)
    }

    #[inline]
    fn spare_slices_mut(&mut self, count: usize) -> (&mut [u8], &mut [u8]) {
        if count == 0 {
            return (&mut [], &mut []);
        }
        let cap = self.bytes.len();
        let tail = (self.head + self.length) & (cap - 1);
        let first = count.min(cap - tail);
        if first < count {
            let (left, right) = self.bytes.split_at_mut(tail);
            (&mut right[..first], &mut left[..count - first])
        } else {
            (&mut self.bytes[tail..tail + first], &mut [])
        }
    }

    #[inline]
    fn advance_write(&mut self, count: usize) {
        self.length += count;
    }

    #[inline]
    fn discard(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        let cap = self.bytes.len();
        self.head = (self.head + count) & (cap - 1);
        self.length -= count;
        if self.length == 0 {
            self.head = 0;
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Address {
    ip: u32,
    port: u16,
}

impl Address {
    fn read(space: &UserAddressSpace<'_, '_>, ptr: usize, len: usize) -> Result<Self, i64> {
        if len < 16 {
            return Err(-22);
        }
        let mut bytes = [0; 16];
        if (ptr & (gensokyo::mm::paging::PAGE_SIZE - 1)) + 16 <= gensokyo::mm::paging::PAGE_SIZE {
            match space
                .try_with_private_read_slice(ptr, 16, |src| {
                    bytes.copy_from_slice(src);
                })
                .map_err(|_| -14i64)?
            {
                Some(()) => {}
                None => space.copy_from_user(ptr, &mut bytes).map_err(|_| -14)?,
            }
        } else {
            space.copy_from_user(ptr, &mut bytes).map_err(|_| -14)?;
        }
        if u16::from_le_bytes([bytes[0], bytes[1]]) != 2 {
            return Err(-97);
        }
        Ok(Self {
            port: u16::from_be_bytes([bytes[2], bytes[3]]),
            ip: u32::from_be_bytes(bytes[4..8].try_into().unwrap()),
        })
    }
    fn local(self) -> bool {
        self.ip >> 24 == 127
    }
    fn bytes(self) -> [u8; 16] {
        let mut b = [0; 16];
        b[0] = 2;
        b[2..4].copy_from_slice(&self.port.to_be_bytes());
        b[4..8].copy_from_slice(&self.ip.to_be_bytes());
        b
    }
    fn overlaps(self, other: Self) -> bool {
        self.port == other.port && (self.ip == 0 || other.ip == 0 || self.ip == other.ip)
    }
    fn routed(self) -> Self {
        Self {
            ip: if self.ip == 0 { LOOPBACK } else { self.ip },
            ..self
        }
    }
}

struct AddressOut {
    ptr: usize,
    len_ptr: usize,
    len: usize,
}

impl AddressOut {
    fn capture(
        space: &mut UserAddressSpace<'_, '_>,
        ptr: usize,
        len_ptr: usize,
    ) -> Result<Option<Self>, i64> {
        if ptr == 0 {
            return Ok(None);
        }
        let mut b = [0; 4];
        let len_fast = (len_ptr & (gensokyo::mm::paging::PAGE_SIZE - 1)) + 4
            <= gensokyo::mm::paging::PAGE_SIZE
            && matches!(
                space
                    .try_with_private_write_slice(len_ptr, 4, |dst| {
                        b.copy_from_slice(dst);
                    })
                    .map_err(|_| -14i64)?,
                Some(())
            );
        if !len_fast {
            space.copy_from_user(len_ptr, &mut b).map_err(|_| -14)?;
        }
        let len = usize::try_from(i32::from_le_bytes(b))
            .map_err(|_| -22i64)?
            .min(16);
        if len != 0 {
            let ptr_fast = (ptr & (gensokyo::mm::paging::PAGE_SIZE - 1)) + len
                <= gensokyo::mm::paging::PAGE_SIZE
                && matches!(
                    space
                        .try_with_private_write_slice(ptr, len, |_| ())
                        .map_err(|_| -14i64)?,
                    Some(())
                );
            if !ptr_fast {
                space.check_writable(ptr, len).map_err(|_| -14)?;
            }
        }
        if !len_fast {
            space.check_writable(len_ptr, 4).map_err(|_| -14)?;
        }
        Ok(Some(Self { ptr, len_ptr, len }))
    }
    fn write(
        space: &mut UserAddressSpace<'_, '_>,
        dest: Option<Self>,
        addr: Address,
    ) -> Result<(), i64> {
        if let Some(out) = dest {
            if out.len != 0 {
                let raw = addr.bytes();
                let fast = (out.ptr & (gensokyo::mm::paging::PAGE_SIZE - 1)) + out.len
                    <= gensokyo::mm::paging::PAGE_SIZE
                    && matches!(
                        space
                            .try_with_private_write_slice(out.ptr, out.len, |dst| {
                                dst.copy_from_slice(&raw[..out.len]);
                            })
                            .map_err(|_| -14i64)?,
                        Some(())
                    );
                if !fast {
                    space
                        .copy_to_user(out.ptr, &raw[..out.len])
                        .map_err(|_| -14)?;
                }
            }
            let len_bytes = 16u32.to_le_bytes();
            let fast = (out.len_ptr & (gensokyo::mm::paging::PAGE_SIZE - 1)) + 4
                <= gensokyo::mm::paging::PAGE_SIZE
                && matches!(
                    space
                        .try_with_private_write_slice(out.len_ptr, 4, |dst| {
                            dst.copy_from_slice(&len_bytes);
                        })
                        .map_err(|_| -14i64)?,
                    Some(())
                );
            if !fast {
                space
                    .copy_to_user(out.len_ptr, &len_bytes)
                    .map_err(|_| -14)?;
            }
        }
        Ok(())
    }
}

type CowPageVec = VecDeque<Rc<OwnedFrames<'static, 'static>>>;

struct CowDatagram {
    head: Vec<u8>,
    pages: CowPageVec,
    tail: Vec<u8>,
    total_len: usize,
    ram: IdentityRam,
}

enum DatagramPayload {
    Bytes(Vec<u8>),
    /// Boxed zero-copy COW datagram for bulk loopback UDP (`>= 16 KiB`, e.g.
    /// `iperf3 -u`). Boxing keeps `size_of::<Datagram>()` small (~32 B) so
    /// small-packet `netperf` `UDP_STREAM`/`UDP_RR` queue moves stay compact,
    /// while `free_cow_boxes` pools boxes for zero steady-state allocation.
    Cow(alloc::boxed::Box<CowDatagram>),
}

struct Datagram {
    from: Address,
    payload: DatagramPayload,
}

impl Datagram {
    #[inline]
    fn from_bytes(from: Address, bytes: Vec<u8>) -> Self {
        Self {
            from,
            payload: DatagramPayload::Bytes(bytes),
        }
    }

    #[inline]
    fn len(&self) -> usize {
        match &self.payload {
            DatagramPayload::Bytes(b) => b.len(),
            DatagramPayload::Cow(cow) => cow.total_len,
        }
    }

    #[inline(never)]
    fn copy_range_to_user(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        mut start: usize,
        mut remaining: usize,
        mut dst_va: usize,
    ) -> Result<(), i64> {
        match &self.payload {
            DatagramPayload::Bytes(b) => {
                if remaining != 0 {
                    space
                        .copy_to_user(dst_va, &b[start..start + remaining])
                        .map_err(|_| -14)?;
                }
                Ok(())
            }
            DatagramPayload::Cow(cow) => {
                let CowDatagram {
                    head,
                    pages,
                    tail,
                    ram,
                    ..
                } = &**cow;
                if remaining == 0 {
                    return Ok(());
                }
                let head_len = head.len();
                if start < head_len {
                    let n = remaining.min(head_len - start);
                    space
                        .copy_to_user(dst_va, &head[start..start + n])
                        .map_err(|_| -14)?;
                    dst_va += n;
                    remaining -= n;
                    start = 0;
                } else {
                    start -= head_len;
                }
                let cow_bytes = pages.len() * PAGE_SIZE;
                if remaining != 0 && start < cow_bytes {
                    let mut p_idx = start / PAGE_SIZE;
                    let mut off = start % PAGE_SIZE;
                    let mut cow_rem = remaining.min(cow_bytes - start);
                    while cow_rem != 0 {
                        let chunk = (PAGE_SIZE - off).min(cow_rem);
                        let phys = gensokyo::mm::PhysAddr(pages[p_idx].address().0 + off);
                        // SAFETY: owned live RAM frame vouchered by `ram`.
                        let res = unsafe {
                            phys::with_identity_slice(ram, phys, chunk, |src| {
                                space.copy_to_user(dst_va, src)
                            })
                        };
                        res.map_err(|_| -14)?;
                        dst_va += chunk;
                        cow_rem -= chunk;
                        remaining -= chunk;
                        off += chunk;
                        if off == PAGE_SIZE {
                            off = 0;
                            p_idx += 1;
                        }
                    }
                    start = 0;
                } else {
                    start = start.saturating_sub(cow_bytes);
                }
                if remaining != 0 && start < tail.len() {
                    let n = remaining.min(tail.len() - start);
                    space
                        .copy_to_user(dst_va, &tail[start..start + n])
                        .map_err(|_| -14)?;
                }
                Ok(())
            }
        }
    }

    #[inline]
    #[allow(clippy::vec_box)] // Reuses boxed allocations across `DatagramPayload::Cow(Box<CowDatagram>)`.
    fn recycle(
        self,
        free_bufs: &mut Vec<Vec<u8>>,
        free_cow_boxes: &mut Vec<alloc::boxed::Box<CowDatagram>>,
    ) {
        match self.payload {
            DatagramPayload::Bytes(bytes) => {
                if free_bufs.len() < DATAGRAM_POOL_CAP && bytes.capacity() <= 65536 {
                    free_bufs.push(bytes);
                }
            }
            DatagramPayload::Cow(mut cow) => {
                // Drop every Rc<OwnedFrames> immediately before pooling the box.
                cow.pages.clear();
                cow.head.clear();
                cow.tail.clear();
                if free_cow_boxes.len() < DATAGRAM_POOL_CAP
                    && cow.pages.capacity() <= 32
                    && cow.head.capacity() <= 8192
                    && cow.tail.capacity() <= 8192
                {
                    free_cow_boxes.push(cow);
                }
            }
        }
    }
}

enum State {
    Datagram {
        peer: Option<Address>,
        rx: VecDeque<Datagram>,
        free_bufs: Vec<Vec<u8>>,
        #[allow(clippy::vec_box)]
        // Pools `Box<CowDatagram>` so `DatagramPayload::Cow` stays pointer-sized with zero steady-state allocs.
        free_cow_boxes: Vec<alloc::boxed::Box<CowDatagram>>,
        cached_route: Option<CachedDatagramRoute>,
    },
    Fresh,
    Listener {
        backlog: usize,
        pending: VecDeque<Endpoint>,
    },
    Connected {
        remote: Address,
        peer: Weak<RefCell<Socket>>,
        peer_raw: *const RefCell<Socket>,
        peer_gen: u64,
        rx: StreamRing,
    },
}

pub(crate) struct Socket {
    domain: i32,
    local: Address,
    unix_path: Option<alloc::vec::Vec<u8>>,
    datagram: bool,
    timeout: Option<gensokyo::time::Timespec>,
    reuse_addr: bool,
    keepalive: bool,
    tcp_nodelay: bool,
    tcp_maxseg: u32,
    sndbuf: u32,
    rcvbuf: u32,
    shut_rd: bool,
    shut_wr: bool,
    read_waiter: u16,
    write_waiter: u16,
    state: State,
}

impl Socket {
    fn new(domain: i32, datagram: bool) -> Result<Endpoint, i64> {
        Rc::try_new(RefCell::new(Self {
            domain,
            local: Address::default(),
            unix_path: None,
            datagram,
            timeout: None,
            reuse_addr: false,
            keepalive: false,
            tcp_nodelay: false,
            tcp_maxseg: LOOPBACK_TCP_MSS,
            sndbuf: STREAM_CAP as u32,
            rcvbuf: STREAM_CAP as u32,
            shut_rd: false,
            shut_wr: false,
            read_waiter: u16::MAX,
            write_waiter: u16::MAX,
            state: if datagram {
                State::Datagram {
                    peer: None,
                    rx: VecDeque::new(),
                    free_bufs: Vec::new(),
                    free_cow_boxes: Vec::new(),
                    cached_route: None,
                }
            } else {
                State::Fresh
            },
        }))
        .map_err(|_| -12)
    }

    pub(crate) fn set_read_waiter(&mut self, idx: u16) {
        self.read_waiter = idx;
    }

    pub(crate) fn set_write_waiter(&mut self, idx: u16) {
        self.write_waiter = idx;
    }

    #[inline]
    pub(crate) fn has_timeout(&self) -> bool {
        self.timeout.is_some()
    }

    #[inline(always)]
    pub(crate) fn is_datagram(&self) -> bool {
        self.datagram
    }

    /// Zero-walk caller-saved express UDP send for connected or unconnected
    /// loopback datagram sockets with a valid cached route (`iperf3` UDP
    /// `write(64)` and `netperf` `UDP_STREAM`/`UDP_RR` `sendto(206)`).
    /// Supports both single-page (`tail.is_empty()`) and 2-page-straddling user
    /// buffers. Uses the `DATAGRAM_ROUTE_GEN`-guarded raw peer pointer to avoid
    /// per-packet `Weak::upgrade` refcount churn (safe because `Drop for Socket`
    /// bumps `DATAGRAM_ROUTE_GEN` before any datagram socket frees).
    #[inline]
    pub(crate) fn try_express_udp_write(&self, head: &[u8], tail: &[u8]) -> Option<(usize, bool)> {
        self.try_express_udp_write_to(None, head, tail)
    }

    /// Express UDP send with optional explicit 16-byte `sockaddr_in` destination
    /// (for unconnected `sendto(206)` in `netperf` `UDP_STREAM`/`UDP_RR`).
    #[inline]
    pub(crate) fn try_express_udp_write_to(
        &self,
        dest_bytes: Option<&[u8; 16]>,
        head: &[u8],
        tail: &[u8],
    ) -> Option<(usize, bool)> {
        let len = head.len().checked_add(tail.len())?;
        if !self.datagram || self.local.port == 0 || len > 65507 {
            return None;
        }
        let cur_gen = DATAGRAM_ROUTE_GEN.load(Ordering::Relaxed);
        let (from, receiver_ptr) = if let Some(raw) = dest_bytes {
            if u16::from_le_bytes([raw[0], raw[1]]) != 2 {
                return None;
            }
            let target_dest = Address {
                port: u16::from_be_bytes([raw[2], raw[3]]),
                ip: u32::from_be_bytes([raw[4], raw[5], raw[6], raw[7]]),
            }
            .routed();
            if !target_dest.local() || target_dest.port == 0 {
                return None;
            }
            match &self.state {
                State::Datagram {
                    cached_route: Some((dst, gen, _, raw_ptr)),
                    ..
                } if *dst == target_dest && *gen == cur_gen => {
                    let from = Address {
                        ip: if self.local.ip == 0 {
                            target_dest.ip
                        } else {
                            self.local.ip
                        },
                        port: self.local.port,
                    };
                    (from, *raw_ptr)
                }
                _ => return None,
            }
        } else {
            // Single-match fast path for connected UDP (`iperf3 -u` `write`).
            match &self.state {
                State::Datagram {
                    peer: Some(target_dest),
                    cached_route: Some((dst, gen, _, raw_ptr)),
                    ..
                } if *dst == *target_dest && *gen == cur_gen => {
                    let from = Address {
                        ip: if self.local.ip == 0 {
                            target_dest.ip
                        } else {
                            self.local.ip
                        },
                        port: self.local.port,
                    };
                    (from, *raw_ptr)
                }
                _ => return None,
            }
        };
        // SAFETY: `DATAGRAM_ROUTE_GEN` increments in `Drop for Socket`, bind,
        // and disconnect on the sole hart with SIE=0; matching `cur_gen` proves
        // `receiver_ptr` points to a live `RefCell<Socket>`. `try_borrow_mut()`
        // rejects self-loop aliasing cleanly.
        let mut receiver = unsafe { &*receiver_ptr }.try_borrow_mut().ok()?;
        let State::Datagram { rx, free_bufs, .. } = &mut receiver.state else {
            return None;
        };
        if rx.len() >= QUEUE_CAP {
            return None;
        }
        let mut bytes = free_bufs.pop().unwrap_or_default();
        if bytes.capacity() < len {
            bytes.clear();
            bytes.try_reserve_exact(len).ok()?;
        }
        // SAFETY: `bytes.capacity() >= len`; `head` + `tail` initialize every
        // byte in `0..len` before `set_len(len)` exposes them.
        unsafe {
            let dst = bytes.as_mut_ptr();
            if !head.is_empty() {
                phys::fast_copy_nonoverlapping(head.as_ptr(), dst, head.len());
            }
            if !tail.is_empty() {
                phys::fast_copy_nonoverlapping(tail.as_ptr(), dst.add(head.len()), tail.len());
            }
            bytes.set_len(len);
        }
        if rx.len() == rx.capacity() && rx.try_reserve(1).is_err() {
            if free_bufs.len() < DATAGRAM_POOL_CAP && bytes.capacity() <= 65536 {
                free_bufs.push(bytes);
            }
            return None;
        }
        rx.push_back(Datagram::from_bytes(from, bytes));
        let near_full = rx.len() >= QUEUE_CAP - 64;
        if receiver.read_waiter != u16::MAX {
            receiver.notify_read_waiter();
        }
        Some((len, near_full))
    }

    /// Zero-walk caller-saved express UDP receive (`iperf3` UDP `read(63)`).
    /// Supports both single-page (`tail.is_empty()`) and 2-page-straddling user
    /// buffers. Returns `Some(copied_bytes)` when a byte-copied datagram is
    /// immediately queued, or `None` when empty or COW-backed so the caller
    /// falls back cleanly to `socket_recv`.
    #[inline]
    pub(crate) fn try_express_udp_read(
        &mut self,
        head: &mut [u8],
        tail: &mut [u8],
    ) -> Option<usize> {
        if !self.datagram {
            return None;
        }
        let State::Datagram { rx, free_bufs, .. } = &mut self.state else {
            return None;
        };
        if !matches!(
            rx.front(),
            Some(Datagram {
                payload: DatagramPayload::Bytes(_),
                ..
            })
        ) {
            return None;
        }
        let pkt = rx.pop_front()?;
        let DatagramPayload::Bytes(bytes) = pkt.payload else {
            unreachable!("pre-checked Bytes payload");
        };
        let total_dst = head.len().saturating_add(tail.len());
        let count = total_dst.min(bytes.len());
        let n1 = count.min(head.len());
        if n1 != 0 {
            phys::fast_copy_slice(&mut head[..n1], &bytes[..n1]);
        }
        let n2 = count - n1;
        if n2 != 0 {
            phys::fast_copy_slice(&mut tail[..n2], &bytes[n1..count]);
        }
        if free_bufs.len() < DATAGRAM_POOL_CAP && bytes.capacity() <= 65536 {
            free_bufs.push(bytes);
        }
        Some(count)
    }

    /// Express UDP receive also returning the sender's encoded 16-byte
    /// `sockaddr_in` for `recvfrom(207)` with a non-NULL `src_addr` (`netperf` `UDP_RR`).
    #[inline]
    pub(crate) fn try_express_udp_read_with_addr(
        &mut self,
        head: &mut [u8],
        tail: &mut [u8],
    ) -> Option<(usize, [u8; 16])> {
        if !self.datagram {
            return None;
        }
        let State::Datagram { rx, free_bufs, .. } = &mut self.state else {
            return None;
        };
        if !matches!(
            rx.front(),
            Some(Datagram {
                payload: DatagramPayload::Bytes(_),
                ..
            })
        ) {
            return None;
        }
        let pkt = rx.pop_front()?;
        let from_bytes = pkt.from.bytes();
        let DatagramPayload::Bytes(bytes) = pkt.payload else {
            unreachable!("pre-checked Bytes payload");
        };
        let total_dst = head.len().saturating_add(tail.len());
        let count = total_dst.min(bytes.len());
        let n1 = count.min(head.len());
        if n1 != 0 {
            phys::fast_copy_slice(&mut head[..n1], &bytes[..n1]);
        }
        let n2 = count - n1;
        if n2 != 0 {
            phys::fast_copy_slice(&mut tail[..n2], &bytes[n1..count]);
        }
        if free_bufs.len() < DATAGRAM_POOL_CAP && bytes.capacity() <= 65536 {
            free_bufs.push(bytes);
        }
        Some((count, from_bytes))
    }

    /// Zero-walk caller-saved express TCP send for connected loopback stream
    /// sockets when the peer ring has byte-buffer capacity (`netperf` `sendto`).
    /// Accepts a 1- or 2-page split `(head, tail)` so page-crossing 1 KiB ring
    /// buffers stay on the express lane.
    /// Returns `Some(Ok(n))` on write, `Some(Err(()))` when the peer ring is
    /// currently full (and records `waiter_idx` as `write_waiter` on `self`
    /// if provided), or `None` when full fallback is required.
    #[inline]
    pub(crate) fn try_express_stream_write(
        &mut self,
        head: &[u8],
        tail: &[u8],
        waiter_idx: Option<u16>,
    ) -> Option<Result<(usize, bool), ()>> {
        let total = head.len().saturating_add(tail.len());
        if self.datagram || self.shut_wr || total == 0 {
            return None;
        }
        let cur_gen = STREAM_PEER_GEN.load(Ordering::Relaxed);
        let (peer_raw, fast_live, peer_weak) = match &self.state {
            State::Connected {
                peer,
                peer_raw,
                peer_gen,
                ..
            } => (*peer_raw, *peer_gen == cur_gen, peer),
            _ => return None,
        };
        let mut upgraded = None;
        let peer_cell: &RefCell<Socket> = if fast_live {
            // SAFETY: `STREAM_PEER_GEN` increments in `Drop for Socket` for all
            // stream sockets on the sole hart with SIE=0; matching `cur_gen`
            // proves `peer_raw` still points to a live `RefCell<Socket>`.
            unsafe { &*peer_raw }
        } else {
            let rc = peer_weak.upgrade()?;
            let ptr = Rc::as_ptr(&rc);
            upgraded = Some(rc);
            if let State::Connected {
                peer_raw: pr,
                peer_gen: pg,
                ..
            } = &mut self.state
            {
                *pr = ptr;
                *pg = cur_gen;
            }
            // SAFETY: `upgraded` keeps the `Rc` alive for the remainder of this function.
            unsafe { &*ptr }
        };
        let mut peer_s = peer_cell.try_borrow_mut().ok()?;
        if peer_s.shut_rd {
            return None;
        }
        let State::Connected { rx, .. } = &mut peer_s.state else {
            return None;
        };
        if rx.has_cow() {
            return None;
        }
        let avail = rx.writable_bytes();
        if avail == 0 {
            drop(peer_s);
            drop(upgraded);
            if let Some(w) = waiter_idx {
                self.write_waiter = w;
            }
            return Some(Err(()));
        }
        let count = total.min(avail);
        rx.ensure_capacity(rx.len() + count).ok()?;
        let n1 = count.min(head.len());
        rx.push_slice(&head[..n1]);
        if count > n1 {
            rx.push_slice(&tail[..count - n1]);
        }
        // Yield before the stream ring approaches `STREAM_CAP` so blocking
        // small-message senders (e.g. `netperf TCP_STREAM` 1000 B writes) let
        // the peer drain instead of hitting a short write at the tail of the
        // 1 MiB power-of-two ring.
        let near_full = rx.writable_bytes() < 65536;
        peer_s.notify_read_waiter();
        drop(peer_s);
        drop(upgraded);
        Some(Ok((count, near_full)))
    }

    /// Zero-walk caller-saved express TCP receive for connected loopback stream
    /// sockets when bytes are immediately queued (`netperf` `recvfrom`).
    /// Accepts a 1- or 2-page split `(head, tail)`.
    #[inline]
    pub(crate) fn try_express_stream_read(
        &mut self,
        head: &mut [u8],
        tail: &mut [u8],
    ) -> Option<usize> {
        let total = head.len().saturating_add(tail.len());
        if self.datagram || total == 0 {
            return None;
        }
        if self.shut_rd {
            return Some(0);
        }
        let cur_gen = STREAM_PEER_GEN.load(Ordering::Relaxed);
        let State::Connected {
            rx,
            peer,
            peer_raw,
            peer_gen,
            ..
        } = &mut self.state
        else {
            return None;
        };
        if rx.has_cow() {
            return None;
        }
        let queued = rx.byte_len();
        if queued == 0 {
            return if *peer_gen != cur_gen && peer.upgrade().is_none() {
                Some(0)
            } else {
                None
            };
        }
        let count = total.min(queued);
        let (s1, s2) = rx.as_slices();
        let copy_span = |mut off: usize, mut dst: &mut [u8]| {
            if off < s1.len() {
                let take = dst.len().min(s1.len() - off);
                phys::fast_copy_slice(&mut dst[..take], &s1[off..off + take]);
                dst = &mut dst[take..];
                off += take;
            }
            if !dst.is_empty() {
                let s2_off = off - s1.len();
                phys::fast_copy_slice(dst, &s2[s2_off..s2_off + dst.len()]);
            }
        };
        let n1 = count.min(head.len());
        copy_span(0, &mut head[..n1]);
        if count > n1 {
            copy_span(n1, &mut tail[..count - n1]);
        }
        rx.discard(count);
        if *peer_gen == cur_gen {
            // SAFETY: matching `STREAM_PEER_GEN` on sole hart with SIE=0 proves
            // `*peer_raw` is a live `RefCell<Socket>`.
            if let Ok(mut peer_s) = unsafe { &**peer_raw }.try_borrow_mut() {
                if peer_s.write_waiter != u16::MAX {
                    peer_s.notify_write_waiter();
                }
            }
        } else if let Some(peer_rc) = peer.upgrade() {
            *peer_raw = Rc::as_ptr(&peer_rc);
            *peer_gen = cur_gen;
            if let Ok(mut peer_s) = peer_rc.try_borrow_mut() {
                if peer_s.write_waiter != u16::MAX {
                    peer_s.notify_write_waiter();
                }
            }
        }
        Some(count)
    }

    #[inline]
    fn notify_read_waiter(&mut self) {
        let w = core::mem::replace(&mut self.read_waiter, u16::MAX);
        gensokyo::pipe::record_socket_wake_hint(w);
    }

    #[inline]
    fn notify_write_waiter(&mut self) {
        let w = core::mem::replace(&mut self.write_waiter, u16::MAX);
        gensokyo::pipe::record_socket_wake_hint(w);
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        if self.datagram {
            // Invalidate all cached datagram peer route pointers before this
            // `RefCell<Socket>` allocation is freed.
            DATAGRAM_ROUTE_GEN.fetch_add(1, Ordering::Relaxed);
        } else {
            // Invalidate all cached stream peer raw pointers before freeing.
            STREAM_PEER_GEN.fetch_add(1, Ordering::Relaxed);
        }
        // Wake any peer blocked on recv/send when this end closes so O(1)
        // direct handoff can dispatch EOF/EPIPE without waiting for a full scan.
        if let State::Connected { peer, .. } = &self.state {
            if let Some(peer_rc) = peer.upgrade() {
                if let Ok(mut peer_ref) = peer_rc.try_borrow_mut() {
                    peer_ref.notify_read_waiter();
                    peer_ref.notify_write_waiter();
                }
            }
        }
    }
}

impl Socket {
    /// Fill and enqueue at most the current peer capacity. On error neither
    /// the peer queue nor the caller's transfer position advances.
    pub(super) fn send_stream(
        &self,
        buffer: &mut [u8],
        fill: impl FnOnce(&mut [u8]) -> Result<usize, i64>,
    ) -> Result<usize, i64> {
        if self.datagram {
            return Err(-89);
        }
        if self.shut_wr {
            return Err(-32);
        }
        let State::Connected { peer, .. } = &self.state else {
            return Err(-107);
        };
        let peer = peer.upgrade().ok_or(-32i64)?;
        let mut peer = peer.borrow_mut();
        if peer.shut_rd {
            return Err(-32);
        }
        let State::Connected { rx, .. } = &mut peer.state else {
            return Err(-32);
        };
        if buffer.is_empty() {
            return Ok(0);
        }
        if rx.has_cow() {
            rx.materialize_cow_to_bytes()?;
        }
        let count = buffer
            .len()
            .min(rx.byte_capacity_limit().saturating_sub(rx.length));
        if count == 0 {
            return Err(-11);
        }
        let filled = fill(&mut buffer[..count])?;
        if filled > count {
            return Err(-5);
        }
        rx.ensure_capacity(rx.len() + filled)?;
        rx.push_slice(&buffer[..filled]);
        if filled != 0 {
            peer.notify_read_waiter();
        }
        Ok(filled)
    }

    pub(super) fn events(&self) -> u16 {
        use crate::poll::{HUP, IN, OUT, RDNORM, WRNORM};
        let (read, write, hup) = match &self.state {
            State::Datagram { rx, .. } => (!rx.is_empty(), true, false),
            State::Listener { pending, .. } => (!pending.is_empty(), false, false),
            State::Connected {
                peer,
                peer_raw,
                peer_gen,
                rx,
                ..
            } => {
                let cur_gen = STREAM_PEER_GEN.load(Ordering::Relaxed);
                if *peer_gen == cur_gen {
                    // SAFETY: matching `STREAM_PEER_GEN` on sole hart with SIE=0 proves
                    // `*peer_raw` points to a live `RefCell<Socket>`.
                    let peer_ref = unsafe { &**peer_raw }.borrow();
                    let writable = !self.shut_wr
                        && !peer_ref.shut_rd
                        && matches!(&peer_ref.state, State::Connected { rx, .. } if rx.writable_bytes() > 0);
                    let readable = !rx.is_empty() || peer_ref.shut_wr || self.shut_rd;
                    (readable, writable, peer_ref.shut_wr && self.shut_wr)
                } else {
                    match peer.upgrade() {
                        Some(peer) => {
                            let peer_ref = peer.borrow();
                            let writable = !self.shut_wr
                                && !peer_ref.shut_rd
                                && matches!(&peer_ref.state, State::Connected { rx, .. } if rx.writable_bytes() > 0);
                            let readable = !rx.is_empty() || peer_ref.shut_wr || self.shut_rd;
                            (readable, writable, peer_ref.shut_wr && self.shut_wr)
                        }
                        None => (true, true, true),
                    }
                }
            }
            State::Fresh => (false, false, false),
        };
        (if read { IN | RDNORM } else { 0 })
            | (if write { OUT | WRNORM } else { 0 })
            | if hup { HUP } else { 0 }
    }

    /// Zero-walk helper for caller-saved express `getsockopt(209)` returning
    /// common 4-byte integer options (`netperf TCP_CRR` / `iperf3`).
    #[inline(always)]
    pub(crate) fn express_getsockopt_i32(&self, level: i32, opt: i32) -> Option<i32> {
        match (level, opt) {
            (1, 2) => Some(i32::from(self.reuse_addr)),
            (1, 3) => Some(if self.datagram { 2 } else { 1 }),
            (1, 4) => Some(0),
            (1, 7) => Some(self.sndbuf as i32),
            (1, 8) => Some(self.rcvbuf as i32),
            (1, 9) => Some(i32::from(self.keepalive)),
            (6, 1) => Some(i32::from(self.tcp_nodelay)),
            (6, 2) => Some(self.tcp_maxseg as i32),
            _ => None,
        }
    }

    /// Zero-walk helper for caller-saved express `setsockopt(208)` updating
    /// common 4-byte integer options (`netperf TCP_CRR` / `iperf3`).
    #[inline(always)]
    pub(crate) fn express_setsockopt_i32(&mut self, level: i32, opt: i32, val: i32) -> Option<()> {
        match (level, opt) {
            (1, 2) => {
                self.reuse_addr = val != 0;
                Some(())
            }
            (1, 9) => {
                self.keepalive = val != 0;
                Some(())
            }
            (1, 7 | 32) => {
                self.sndbuf = (val.max(1024) as u32).saturating_mul(2).min(262_144);
                Some(())
            }
            (1, 8 | 33) => {
                self.rcvbuf = (val.max(1024) as u32).saturating_mul(2).min(262_144);
                Some(())
            }
            (1, 5 | 10 | 15) => Some(()),
            (6, 1) => {
                self.tcp_nodelay = val != 0;
                Some(())
            }
            (6, 2) => {
                if (536..=65495).contains(&val) {
                    self.tcp_maxseg = val as u32;
                }
                Some(())
            }
            (6, 3..=6) | (0, 1 | 2 | 10) => Some(()),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Network {
    bound: Vec<Weak<RefCell<Socket>>>,
    next_port: u16,
}

impl Network {
    fn find(&self, addr: Address, datagram: bool) -> Option<Endpoint> {
        self.bound.iter().filter_map(Weak::upgrade).find(|socket| {
            let s = socket.borrow();
            s.datagram == datagram && s.local.overlaps(addr)
        })
    }
    fn find_datagram(&self, addr: Address, from: Address) -> Option<Endpoint> {
        let mut fallback = None;
        for socket in self.bound.iter().filter_map(Weak::upgrade) {
            let s = socket.borrow();
            if !s.datagram || !s.local.overlaps(addr) {
                continue;
            }
            match s.state {
                State::Datagram { peer: Some(p), .. }
                    if p.port == from.port && (p.ip == 0 || p.ip == from.ip) =>
                {
                    drop(s);
                    return Some(socket);
                }
                State::Datagram { peer: None, .. } if fallback.is_none() => {
                    drop(s);
                    fallback = Some(socket);
                }
                _ => {}
            }
        }
        fallback
    }
    fn bind(&mut self, socket: &Endpoint, mut addr: Address) -> Result<Address, i64> {
        let (datagram, reuse) = {
            let s = socket.borrow();
            (s.datagram, s.reuse_addr)
        };
        if socket.borrow().local.port != 0 {
            return Err(-22);
        }
        if addr.ip != 0 && !addr.local() {
            return Err(-99);
        }
        self.bound.retain(|s| s.strong_count() != 0);
        if addr.port == 0 {
            // A bounded live FD pool cannot exhaust this ephemeral range.
            loop {
                self.next_port = if (49152..65535).contains(&self.next_port) {
                    self.next_port + 1
                } else {
                    49152
                };
                addr.port = self.next_port;
                if self.find(addr, datagram).is_none() {
                    break;
                }
            }
        } else {
            let conflict = self.bound.iter().filter_map(Weak::upgrade).any(|existing| {
                let s = existing.borrow();
                if s.datagram != datagram || !s.local.overlaps(addr) {
                    return false;
                }
                if datagram && reuse && s.reuse_addr {
                    // Allow SO_REUSEADDR datagram listener alongside connected peers.
                    return matches!(s.state, State::Datagram { peer: None, .. });
                }
                true
            });
            if conflict {
                return Err(-98);
            }
        }
        self.bound.try_reserve(1).map_err(|_| -12)?;
        self.bound.push(Rc::downgrade(socket));
        socket.borrow_mut().local = addr;
        if datagram {
            DATAGRAM_ROUTE_GEN.fetch_add(1, Ordering::Relaxed);
        }
        Ok(addr)
    }
    fn autobind(&mut self, socket: &Endpoint, ip: u32) -> Result<Address, i64> {
        let addr = socket.borrow().local;
        if addr.port != 0 {
            return Ok(addr.routed());
        }
        self.bind(socket, Address { ip, port: 0 })
    }
}

impl<'a> Files<'a> {
    pub(super) fn socket_io(
        &mut self,
        fs: &mut Option<&mut dyn gensokyo::fs::vfs::FileSystem>,
        pool: &'a fd::OpenFiles<Target>,
        space: &mut UserAddressSpace<'_, '_>,
        request: FileRequest,
        nofile: usize,
    ) -> Option<FileOutcome> {
        let a = request.args;
        let nr = request.number;
        if nr == 198 {
            let result = (|| {
                let domain = a[0] as u32 as i32;
                let ty = a[1] as u32;
                let base_ty = ty & !(CLOEXEC | NONBLOCK);
                let proto = a[2] as u32 as i32;
                let datagram = match domain {
                    1 => match base_ty {
                        1 if proto == 0 => false,
                        2 | 5 if proto == 0 => true,
                        1 | 2 | 5 => return Err(-93),
                        _ => return Err(-22),
                    },
                    2 => match base_ty {
                        1 if matches!(proto, 0 | 6) => false,
                        2 if matches!(proto, 0 | 17) => true,
                        1..=3 => return Err(-93),
                        _ => return Err(-22),
                    },
                    _ => return Err(-97),
                };
                self.table
                    .check_open_capacity_limited(pool, nofile)
                    .map_err(fd_error)?;
                self.table
                    .open_limited(
                        pool,
                        Target::Socket(Socket::new(domain, datagram)?),
                        2 | (ty & NONBLOCK),
                        ty & CLOEXEC != 0,
                        nofile,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            })();
            return Some(FileOutcome::Return(result.unwrap_or_else(|e| e)));
        }
        if nr == 199 {
            let result = (|| {
                let domain = a[0] as u32 as i32;
                let ty = a[1] as u32;
                let base_ty = ty & !(CLOEXEC | NONBLOCK);
                let proto = a[2] as u32 as i32;
                if !matches!(base_ty, 1 | 2 | 3 | 5) {
                    return Err(-22);
                }
                match domain {
                    1 => {
                        if !matches!(base_ty, 1 | 2 | 5) {
                            return Err(-94);
                        }
                        if proto != 0 {
                            return Err(-93);
                        }
                    }
                    2 => {
                        return match (base_ty, proto) {
                            (1, 0 | 6) | (2, 0 | 17) => Err(-95),
                            (1..=3, _) => Err(-93),
                            _ => Err(-94),
                        };
                    }
                    _ => return Err(-97),
                }
                space.check_writable(a[3], 8).map_err(|_| -14)?;
                self.table
                    .check_open_capacity_n_limited(pool, 2, nofile)
                    .map_err(fd_error)?;
                let left = Socket::new(1, false)?;
                let right = Socket::new(1, false)?;
                let stream_gen = STREAM_PEER_GEN.load(Ordering::Relaxed);
                left.borrow_mut().state = State::Connected {
                    remote: Address::default(),
                    peer: Rc::downgrade(&right),
                    peer_raw: Rc::as_ptr(&right),
                    peer_gen: stream_gen,
                    rx: StreamRing::new(),
                };
                right.borrow_mut().state = State::Connected {
                    remote: Address::default(),
                    peer: Rc::downgrade(&left),
                    peer_raw: Rc::as_ptr(&left),
                    peer_gen: stream_gen,
                    rx: StreamRing::new(),
                };
                let status = 2 | (ty & NONBLOCK);
                let ids = self
                    .table
                    .open_pair_limited(
                        pool,
                        [Target::Socket(left), Target::Socket(right)],
                        [status, status],
                        ty & CLOEXEC != 0,
                        nofile,
                    )
                    .map_err(fd_error)?;
                let mut bytes = [0; 8];
                bytes[..4].copy_from_slice(&(ids[0] as i32).to_le_bytes());
                bytes[4..].copy_from_slice(&(ids[1] as i32).to_le_bytes());
                if space.copy_to_user(a[3], &bytes).is_err() {
                    self.table.close(ids[1]).expect("socketpair rollback 1");
                    self.table.close(ids[0]).expect("socketpair rollback 0");
                    return Err(-14);
                }
                Ok(0)
            })();
            return Some(FileOutcome::Return(result.unwrap_or_else(|e| e)));
        }
        let dedicated = matches!(nr, 200..=212 | 242 | 243 | 269);
        if !dedicated && !matches!(nr, 63 | 64) {
            return None;
        }
        let (socket, nonblock) = match self.table.description(a[0] as i32 as usize) {
            Ok(desc) => {
                if desc.status_flags & 0x200000 != 0 && dedicated {
                    return Some(FileOutcome::Return(-9));
                }
                match &desc.object {
                    Target::Socket(socket) => (socket.clone(), desc.status_flags & NONBLOCK != 0),
                    _ if dedicated => return Some(FileOutcome::Return(-88)),
                    _ => return None,
                }
            }
            Err(err) if dedicated => return Some(FileOutcome::Return(fd_error(err))),
            Err(_) => return None,
        };
        let flags = match nr {
            206 | 207 | 243 | 269 => a[3],
            211 | 212 => a[2],
            _ => 0,
        };
        if matches!(nr, 206 | 207) {
            let allowed =
                DONTWAIT | if nr == 206 { 0x4000 } else { 0 } | if nr == 207 { PEEK } else { 0 };
            if flags & !allowed != 0 {
                return Some(FileOutcome::Return(-95));
            }
        }
        let result = self.socket_request(fs, pool, space, &socket, request, nofile);
        Some(match result {
            Err(-11)
                if !nonblock
                    && flags & DONTWAIT == 0
                    && flags & 0x2000 == 0
                    && matches!(nr, 63 | 64 | 202 | 206 | 207 | 211 | 212 | 242 | 243 | 269) =>
            {
                let timeout = socket.borrow().timeout;
                if let Some(timeout) =
                    timeout.filter(|_| matches!(nr, 63 | 202 | 207 | 212 | 242 | 243))
                {
                    match crate::arch::time::CLOCK.deadline(&timeout) {
                        Ok(deadline) => FileOutcome::Wait(Some(deadline)),
                        Err(_) => FileOutcome::Return(-75),
                    }
                } else {
                    FileOutcome::Wait(None)
                }
            }
            Err(-32) if flags & 0x4000 == 0 => FileOutcome::Signal(13),
            Ok(n) => FileOutcome::Return(n),
            Err(e) => FileOutcome::Return(e),
        })
    }

    fn socket_request(
        &mut self,
        fs: &mut Option<&mut dyn gensokyo::fs::vfs::FileSystem>,
        pool: &'a fd::OpenFiles<Target>,
        space: &mut UserAddressSpace<'_, '_>,
        socket: &Endpoint,
        request: FileRequest,
        nofile: usize,
    ) -> Result<i64, i64> {
        let a = request.args;
        match request.number {
            200 => {
                if socket.borrow().domain == 1 && a[2] >= 2 {
                    let mut fam = [0u8; 2];
                    space.copy_from_user(a[1], &mut fam).map_err(|_| -14)?;
                    if u16::from_le_bytes(fam) == 1 {
                        // AF_UNIX bind
                        if socket.borrow().unix_path.is_some() {
                            return Err(-22);
                        }
                        if a[2] > 110 {
                            return Err(-22);
                        }
                        let plen = a[2] - 2;
                        if plen == 0 {
                            socket.borrow_mut().unix_path = Some(alloc::vec::Vec::new());
                            return Ok(0);
                        }
                        let mut raw = alloc::vec![0u8; plen];
                        space.copy_from_user(a[1] + 2, &mut raw).map_err(|_| -14)?;
                        if raw[0] == 0 {
                            socket.borrow_mut().unix_path = Some(raw);
                            return Ok(0);
                        }
                        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                        raw.truncate(end);
                        if raw.is_empty() {
                            return Err(-2);
                        }
                        let path = self.resolve_path(fs, raw, -100)?;
                        let filesystem = fs.as_deref_mut().ok_or(-19)?;
                        match filesystem.lookup_nofollow(&path) {
                            Ok(_) => return Err(-98), // EADDRINUSE
                            Err(gensokyo::fs::ext4_ro::FsError::NotFound) => {}
                            Err(e) => return Err(crate::file::fs_error_pub(e)),
                        }
                        let node = filesystem
                            .create(&path, gensokyo::fs::ramfs::Kind::File, 0o777)
                            .map_err(crate::file::fs_error_pub)?;
                        if let Ok((dev, meta)) = filesystem.metadata(&node) {
                            self.record_mknod_special(dev, meta.inode, 0o140000, 0);
                        }
                        socket.borrow_mut().unix_path = Some(path);
                        return Ok(0);
                    }
                }
                let addr = Address::read(space, a[1], a[2])?;
                if addr.port != 0 && addr.port < 1024 && !self.cred.cap_net_bind_service {
                    return Err(-13);
                }
                self.network.borrow_mut().bind(socket, addr)?;
                Ok(0)
            }
            201 => {
                let mut s = socket.borrow_mut();
                if s.datagram {
                    return Err(-95);
                }
                if s.local.port == 0 {
                    drop(s);
                    self.network.borrow_mut().bind(socket, Address::default())?;
                    s = socket.borrow_mut();
                }
                let backlog = (a[1] as i32).clamp(1, QUEUE_CAP as i32) as usize;
                match &mut s.state {
                    State::Fresh => {
                        s.state = State::Listener {
                            backlog,
                            pending: VecDeque::new(),
                        }
                    }
                    State::Listener { backlog: old, .. } => *old = backlog,
                    _ => return Err(-22),
                }
                Ok(0)
            }
            202 | 242 => {
                let flags = if request.number == 242 {
                    a[3] as u32
                } else {
                    0
                };
                if flags & !(NONBLOCK | CLOEXEC) != 0 {
                    return Err(-22);
                }
                self.table
                    .check_open_capacity_limited(pool, nofile)
                    .map_err(fd_error)?;
                let mut s = socket.borrow_mut();
                if s.datagram {
                    return Err(-95);
                }
                let State::Listener { pending, .. } = &mut s.state else {
                    return Err(-22);
                };
                let addr = AddressOut::capture(space, a[1], a[2])?;
                let accepted = pending.front().ok_or(-11i64)?;
                let remote = match accepted.borrow().state {
                    State::Connected { remote, .. } => remote,
                    _ => unreachable!("queued stream endpoint"),
                };
                AddressOut::write(space, addr, remote)?;
                let fd = self
                    .table
                    .open_limited(
                        pool,
                        Target::Socket(accepted.clone()),
                        2 | (flags & NONBLOCK),
                        flags & CLOEXEC != 0,
                        nofile,
                    )
                    .map_err(fd_error)?;
                pending.pop_front();
                Ok(fd as i64)
            }
            203 => {
                if socket.borrow().domain == 1 && a[2] >= 2 {
                    let mut fam = [0u8; 2];
                    space.copy_from_user(a[1], &mut fam).map_err(|_| -14)?;
                    if u16::from_le_bytes(fam) == 1 {
                        // AF_UNIX connect
                        let plen = a[2].min(110) - 2;
                        if plen == 0 {
                            return Err(-22);
                        }
                        let mut raw = alloc::vec![0u8; plen];
                        space.copy_from_user(a[1] + 2, &mut raw).map_err(|_| -14)?;
                        if raw[0] == 0 {
                            return Err(-111); // ECONNREFUSED for unbound abstract socket
                        }
                        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                        raw.truncate(end);
                        if raw.is_empty() {
                            return Err(-2);
                        }
                        let path = self.resolve_path(fs, raw, -100)?;
                        let filesystem = fs.as_deref_mut().ok_or(-19)?;
                        match filesystem.lookup(&path) {
                            Ok(_) => return Err(-111), // ECONNREFUSED
                            Err(e) => return Err(crate::file::fs_error_pub(e)),
                        }
                    }
                }
                if socket.borrow().datagram {
                    if a[2] < 2 {
                        return Err(-22);
                    }
                    let mut fam = [0u8; 2];
                    space.copy_from_user(a[1], &mut fam).map_err(|_| -14)?;
                    if u16::from_le_bytes(fam) == 0 {
                        // AF_UNSPEC dissolves a datagram socket association.
                        if let State::Datagram {
                            peer, cached_route, ..
                        } = &mut socket.borrow_mut().state
                        {
                            *peer = None;
                            *cached_route = None;
                        }
                        DATAGRAM_ROUTE_GEN.fetch_add(1, Ordering::Relaxed);
                        return Ok(0);
                    }
                    let destination = Address::read(space, a[1], a[2])?.routed();
                    if !destination.local() {
                        return Err(-101);
                    }
                    if destination.port == 0 {
                        return Err(-22);
                    }
                    {
                        let mut net = self.network.borrow_mut();
                        net.autobind(socket, destination.ip)?;
                        DATAGRAM_ROUTE_GEN.fetch_add(1, Ordering::Relaxed);
                    }
                    if let State::Datagram {
                        peer, cached_route, ..
                    } = &mut socket.borrow_mut().state
                    {
                        *peer = Some(destination);
                        *cached_route = None;
                    }
                    return Ok(0);
                }
                let destination = Address::read(space, a[1], a[2])?.routed();
                if !destination.local() {
                    return Err(-101);
                }
                match socket.borrow().state {
                    State::Fresh => {}
                    State::Connected { .. } => return Err(-106),
                    _ => return Err(-95),
                }
                let mut network = self.network.borrow_mut();
                let listener = network.find(destination, false).ok_or(-111i64)?;
                if Rc::ptr_eq(socket, &listener) {
                    return Err(-111);
                }
                {
                    let mut listener = listener.borrow_mut();
                    let State::Listener { backlog, pending } = &mut listener.state else {
                        return Err(-111);
                    };
                    if pending.len() >= *backlog {
                        return Err(-111);
                    }
                    pending.try_reserve(1).map_err(|_| -12)?;
                }
                let accepted = Socket::new(2, false)?;
                let local = network.autobind(socket, destination.ip)?;
                let stream_gen = STREAM_PEER_GEN.load(Ordering::Relaxed);
                {
                    let mut s = accepted.borrow_mut();
                    s.local = destination;
                    s.state = State::Connected {
                        remote: local,
                        peer: Rc::downgrade(socket),
                        peer_raw: Rc::as_ptr(socket),
                        peer_gen: stream_gen,
                        rx: StreamRing::new(),
                    };
                }
                socket.borrow_mut().state = State::Connected {
                    remote: destination,
                    peer: Rc::downgrade(&accepted),
                    peer_raw: Rc::as_ptr(&accepted),
                    peer_gen: stream_gen,
                    rx: StreamRing::new(),
                };
                let mut listener = listener.borrow_mut();
                let State::Listener { pending, .. } = &mut listener.state else {
                    unreachable!("checked listener");
                };
                pending.push_back(accepted);
                listener.notify_read_waiter();
                Ok(0)
            }
            204 | 205 => {
                if a[1] == 0 {
                    return Err(-14);
                }
                let addr = AddressOut::capture(space, a[1], a[2])?;
                let s = socket.borrow();
                let selected = if request.number == 204 {
                    s.local
                } else {
                    match s.state {
                        State::Connected { remote, .. } => remote,
                        State::Datagram {
                            peer: Some(remote), ..
                        } => remote,
                        _ => return Err(-107),
                    }
                };
                AddressOut::write(space, addr, selected)?;
                Ok(0)
            }
            206 | 64 => self.socket_send(space, socket, request),
            207 | 63 => Self::socket_recv(space, socket, request),
            208 => {
                let level = a[1] as i32;
                let opt = a[2] as i32;
                let val_ptr = a[3];
                let optlen = a[4];
                match (level, opt) {
                    (1, 20 | 66 | 21 | 67) => {
                        // asm-generic SO_RCVTIMEO/SO_SNDTIMEO use two LP64 timeval words.
                        if optlen < 16 {
                            return Err(-22);
                        }
                        let mut bytes = [0; 16];
                        space.copy_from_user(val_ptr, &mut bytes).map_err(|_| -14)?;
                        let sec = i64::from_le_bytes(bytes[..8].try_into().unwrap());
                        let usec = i64::from_le_bytes(bytes[8..].try_into().unwrap());
                        if !(0..1_000_000).contains(&usec) {
                            return Err(-33);
                        }
                        let t = gensokyo::time::Timespec::new(sec, usec * 1000).map_err(|_| -33)?;
                        if matches!(opt, 20 | 66) {
                            socket.borrow_mut().timeout = (sec != 0 || usec != 0).then_some(t);
                        }
                        Ok(0)
                    }
                    (1, 2 | 5 | 7 | 8 | 9 | 10 | 15 | 32 | 33) => {
                        if optlen < 4 {
                            return Err(-22);
                        }
                        let mut bytes = [0u8; 4];
                        space.copy_from_user(val_ptr, &mut bytes).map_err(|_| -14)?;
                        let v = i32::from_le_bytes(bytes);
                        let mut s = socket.borrow_mut();
                        match opt {
                            2 => s.reuse_addr = v != 0,
                            9 => s.keepalive = v != 0,
                            7 | 32 => {
                                let clamped = (v.max(1024) as u32).saturating_mul(2).min(262_144);
                                s.sndbuf = clamped;
                            }
                            8 | 33 => {
                                let clamped = (v.max(1024) as u32).saturating_mul(2).min(262_144);
                                s.rcvbuf = clamped;
                            }
                            _ => {}
                        }
                        Ok(0)
                    }
                    (1, 13) => {
                        // SO_LINGER: two i32 fields.
                        if optlen < 8 {
                            return Err(-22);
                        }
                        let mut bytes = [0u8; 8];
                        space.copy_from_user(val_ptr, &mut bytes).map_err(|_| -14)?;
                        Ok(0)
                    }
                    (6, 1..=6) => {
                        // IPPROTO_TCP options (TCP_NODELAY, TCP_MAXSEG, TCP_CORK, keepalive).
                        if optlen < 4 {
                            return Err(-22);
                        }
                        let mut bytes = [0u8; 4];
                        space.copy_from_user(val_ptr, &mut bytes).map_err(|_| -14)?;
                        if opt == 1 {
                            socket.borrow_mut().tcp_nodelay = i32::from_le_bytes(bytes) != 0;
                        } else if opt == 2 {
                            let val = i32::from_le_bytes(bytes);
                            if (536..=65495).contains(&val) {
                                socket.borrow_mut().tcp_maxseg = val as u32;
                            }
                        }
                        Ok(0)
                    }
                    (0, 1 | 2 | 10) => {
                        // IPPROTO_IP (IP_TOS, IP_TTL, IP_MTU_DISCOVER).
                        if optlen < 4 {
                            return Err(-22);
                        }
                        let mut bytes = [0u8; 4];
                        space.copy_from_user(val_ptr, &mut bytes).map_err(|_| -14)?;
                        Ok(0)
                    }
                    _ => Err(-92),
                }
            }
            209 => {
                let level = a[1] as i32;
                let opt = a[2] as i32;
                let val_ptr = a[3];
                let len_ptr = a[4];
                let mut len_bytes = [0u8; 4];
                space
                    .copy_from_user(len_ptr, &mut len_bytes)
                    .map_err(|_| -14)?;
                let user_len = usize::try_from(i32::from_le_bytes(len_bytes)).map_err(|_| -22)?;
                space.check_writable(len_ptr, 4).map_err(|_| -14)?;
                if user_len != 0 {
                    space
                        .check_writable(val_ptr, user_len.min(4))
                        .map_err(|_| -14)?;
                }
                let s = socket.borrow();
                let mut write_i32 = |v: i32| -> Result<i64, i64> {
                    let n = user_len.min(4);
                    if n != 0 {
                        space
                            .copy_to_user(val_ptr, &v.to_le_bytes()[..n])
                            .map_err(|_| -14)?;
                    }
                    space
                        .copy_to_user(len_ptr, &(n as u32).to_le_bytes())
                        .map_err(|_| -14)?;
                    Ok(0)
                };
                match (level, opt) {
                    (1, 2) => write_i32(i32::from(s.reuse_addr)),
                    (1, 3) => write_i32(if s.datagram { 2 } else { 1 }),
                    (1, 4) => write_i32(0),
                    (1, 7) => write_i32(s.sndbuf as i32),
                    (1, 8) => write_i32(s.rcvbuf as i32),
                    (1, 9) => write_i32(i32::from(s.keepalive)),
                    (1, 20 | 66) => {
                        let mut bytes = [0u8; 16];
                        if let Some(t) = s.timeout {
                            bytes[..8].copy_from_slice(&t.seconds().to_le_bytes());
                            bytes[8..].copy_from_slice(&(t.nanoseconds() / 1000).to_le_bytes());
                        }
                        let n = user_len.min(16);
                        if n != 0 {
                            space.copy_to_user(val_ptr, &bytes[..n]).map_err(|_| -14)?;
                        }
                        space
                            .copy_to_user(len_ptr, &(n as u32).to_le_bytes())
                            .map_err(|_| -14)?;
                        Ok(0)
                    }
                    (6, 1) => write_i32(i32::from(s.tcp_nodelay)),
                    (6, 2) => write_i32(s.tcp_maxseg as i32),
                    (6, 11) => {
                        // TCP_INFO: bounded zeroed snapshot.
                        let n = user_len.min(256);
                        let zeros = [0u8; 256];
                        if n != 0 {
                            space.copy_to_user(val_ptr, &zeros[..n]).map_err(|_| -14)?;
                        }
                        space
                            .copy_to_user(len_ptr, &(n as u32).to_le_bytes())
                            .map_err(|_| -14)?;
                        Ok(0)
                    }
                    (1 | 6 | 0, _) => Err(-92),
                    _ => Err(-95),
                }
            }
            210 => {
                let how = a[1] as i32;
                if !matches!(how, 0..=2) {
                    return Err(-22);
                }
                let mut s = socket.borrow_mut();
                match s.state {
                    State::Connected { .. } => {
                        if how == 0 || how == 2 {
                            s.shut_rd = true;
                        }
                        if how == 1 || how == 2 {
                            s.shut_wr = true;
                        }
                        Ok(0)
                    }
                    State::Datagram { .. } => Ok(0),
                    State::Fresh | State::Listener { .. } => Err(-107),
                }
            }
            211 => self.sendmsg_one(space, socket, a[1], a[2]),
            212 => Self::recvmsg_one(space, socket, a[1], a[2]),
            269 => {
                // sendmmsg(fd, msgvec, vlen, flags)
                let msgvec = a[1];
                let vlen = (a[2] as u32).min(1024) as usize;
                let flags = a[3];
                if vlen == 0 {
                    return Ok(0);
                }
                let mut sent = 0usize;
                for i in 0..vlen {
                    let entry = msgvec.checked_add(i * 64).ok_or(-14i64)?;
                    match self.sendmsg_one(space, socket, entry, flags) {
                        Ok(n) => {
                            space
                                .copy_to_user(entry + 56, &(n as u32).to_le_bytes())
                                .map_err(|_| -14)?;
                            sent += 1;
                        }
                        Err(e) => {
                            if sent > 0 {
                                break;
                            }
                            return Err(e);
                        }
                    }
                }
                Ok(sent as i64)
            }
            243 => {
                // recvmmsg(fd, msgvec, vlen, flags, timeout)
                let msgvec = a[1];
                let vlen = (a[2] as u32).min(1024) as usize;
                let mut flags = a[3];
                let timeout_ptr = a[4];
                if timeout_ptr != 0 {
                    crate::syscall::readiness_timeout(timeout_ptr, space)?;
                }
                if vlen == 0 {
                    return Ok(0);
                }
                let mut received = 0usize;
                for i in 0..vlen {
                    let entry = msgvec.checked_add(i * 64).ok_or(-14i64)?;
                    match Self::recvmsg_one(space, socket, entry, flags) {
                        Ok(n) => {
                            space
                                .copy_to_user(entry + 56, &(n as u32).to_le_bytes())
                                .map_err(|_| -14)?;
                            received += 1;
                            if flags & 0x10000 != 0 {
                                // MSG_WAITFORONE: switch to non-blocking after first message.
                                flags |= DONTWAIT;
                            }
                        }
                        Err(e) => {
                            if received > 0 {
                                break;
                            }
                            return Err(e);
                        }
                    }
                }
                Ok(received as i64)
            }
            _ => Err(-95),
        }
    }

    fn sendmsg_one(
        &self,
        space: &UserAddressSpace<'_, '_>,
        socket: &Endpoint,
        msg_ptr: usize,
        _flags: usize,
    ) -> Result<i64, i64> {
        let mut hdr = [0u8; 56];
        space.copy_from_user(msg_ptr, &mut hdr).map_err(|_| -14)?;
        let msg_name = usize::from_le_bytes(hdr[0..8].try_into().unwrap());
        let msg_namelen = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
        let msg_iov = usize::from_le_bytes(hdr[16..24].try_into().unwrap());
        let msg_iovlen = usize::from_le_bytes(hdr[24..32].try_into().unwrap());
        if (msg_namelen as i32) < 0 {
            return Err(-22);
        }
        if msg_iovlen > 1024 {
            return Err(-90);
        }
        let mut payload = Vec::new();
        for i in 0..msg_iovlen {
            let mut iov = [0u8; 16];
            let iov_addr = msg_iov.checked_add(i * 16).ok_or(-14i64)?;
            space.copy_from_user(iov_addr, &mut iov).map_err(|_| -14)?;
            let base = usize::from_le_bytes(iov[0..8].try_into().unwrap());
            let len = usize::from_le_bytes(iov[8..16].try_into().unwrap());
            if len > isize::MAX as usize {
                return Err(-22);
            }
            if len == 0 {
                continue;
            }
            let new_len = payload.len().checked_add(len).ok_or(-90i64)?;
            if new_len > STREAM_CAP {
                return Err(-90);
            }
            let start = payload.len();
            payload.try_reserve(len).map_err(|_| -12)?;
            payload.resize(new_len, 0);
            space
                .copy_from_user(base, &mut payload[start..])
                .map_err(|_| -14)?;
        }
        let s = socket.borrow();
        if s.datagram {
            let destination = if msg_name == 0 || msg_namelen == 0 {
                match s.state {
                    State::Datagram {
                        peer: Some(dest), ..
                    } => dest,
                    _ => return Err(-89),
                }
            } else {
                Address::read(space, msg_name, msg_namelen as usize)?.routed()
            };
            if !destination.local() {
                return Err(-101);
            }
            if destination.port == 0 {
                return Err(-22);
            }
            if payload.len() > 65507 {
                return Err(-90);
            }
            drop(s);
            let mut net = self.network.borrow_mut();
            let from = net.autobind(socket, destination.ip)?;
            let recv = net.find_datagram(destination, from);
            drop(net);
            let count = payload.len();
            if let Some(receiver) = recv {
                let mut receiver = receiver.borrow_mut();
                if let State::Datagram { rx, .. } = &mut receiver.state {
                    if rx.len() < QUEUE_CAP {
                        rx.try_reserve(1).map_err(|_| -12)?;
                        rx.push_back(Datagram::from_bytes(from, payload));
                        receiver.notify_read_waiter();
                    }
                }
            }
            return Ok(count as i64);
        }
        if s.shut_wr {
            return Err(-32);
        }
        let peer = match &s.state {
            State::Connected { peer, .. } => peer.upgrade().ok_or(-32i64)?,
            _ => return Err(-107),
        };
        drop(s);
        let mut peer = peer.borrow_mut();
        if peer.shut_rd {
            return Err(-32);
        }
        let State::Connected { rx, .. } = &mut peer.state else {
            return Err(-32);
        };
        if payload.is_empty() {
            return Ok(0);
        }
        if rx.has_cow() {
            rx.materialize_cow_to_bytes()?;
        }
        let count = payload
            .len()
            .min(rx.byte_capacity_limit().saturating_sub(rx.length));
        if count == 0 {
            return Err(-11);
        }
        rx.ensure_capacity(rx.len() + count)?;
        rx.push_slice(&payload[..count]);
        if count != 0 {
            peer.notify_read_waiter();
        }
        Ok(count as i64)
    }

    fn recvmsg_one(
        space: &mut UserAddressSpace<'_, '_>,
        socket: &Endpoint,
        msg_ptr: usize,
        flags: usize,
    ) -> Result<i64, i64> {
        // MSG_OOB (0x1) -> EINVAL; MSG_ERRQUEUE (0x2000) -> EAGAIN.
        if flags & 0x1 != 0 {
            return Err(-22);
        }
        if flags & 0x2000 != 0 {
            return Err(-11);
        }
        let mut hdr = [0u8; 56];
        space.copy_from_user(msg_ptr, &mut hdr).map_err(|_| -14)?;
        let msg_name = usize::from_le_bytes(hdr[0..8].try_into().unwrap());
        let msg_namelen = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
        let msg_iov = usize::from_le_bytes(hdr[16..24].try_into().unwrap());
        let msg_iovlen = usize::from_le_bytes(hdr[24..32].try_into().unwrap());
        if (msg_namelen as i32) < 0 {
            return Err(-22);
        }
        if msg_iovlen > 1024 {
            return Err(-90);
        }
        if msg_name != 0 && msg_namelen > 0 {
            let check_len = (msg_namelen as usize).min(16);
            space.check_writable(msg_name, check_len).map_err(|_| -14)?;
        }
        let mut iovecs: Vec<(usize, usize)> = Vec::new();
        iovecs.try_reserve(msg_iovlen).map_err(|_| -12)?;
        let mut total_cap = 0usize;
        for i in 0..msg_iovlen {
            let mut iov = [0u8; 16];
            let iov_addr = msg_iov.checked_add(i * 16).ok_or(-14i64)?;
            space.copy_from_user(iov_addr, &mut iov).map_err(|_| -14)?;
            let base = usize::from_le_bytes(iov[0..8].try_into().unwrap());
            let len = usize::from_le_bytes(iov[8..16].try_into().unwrap());
            if len > isize::MAX as usize {
                return Err(-22);
            }
            if len != 0 {
                space.check_writable(base, len).map_err(|_| -14)?;
                total_cap = total_cap.saturating_add(len);
            }
            iovecs.push((base, len));
        }
        let peek = flags & PEEK != 0;
        let mut s = socket.borrow_mut();
        let shut_rd = s.shut_rd;
        let (copied, from_addr) = match &mut s.state {
            State::Datagram {
                rx,
                free_bufs,
                free_cow_boxes,
                ..
            } => {
                let packet = rx.front().ok_or(-11i64)?;
                let pkt_len = packet.len();
                let mut pos = 0usize;
                for &(base, len) in &iovecs {
                    if pos >= pkt_len {
                        break;
                    }
                    let chunk = len.min(pkt_len - pos);
                    if chunk != 0 {
                        packet.copy_range_to_user(space, pos, chunk, base)?;
                        pos += chunk;
                    }
                }
                let from = packet.from;
                if !peek {
                    if let Some(pkt) = rx.pop_front() {
                        pkt.recycle(free_bufs, free_cow_boxes);
                    }
                }
                (pos, Some(from))
            }
            State::Connected {
                remote, peer, rx, ..
            } => {
                if total_cap == 0 {
                    (0, Some(*remote))
                } else if rx.is_empty() {
                    let peer_shut_wr = peer.upgrade().is_none_or(|p| p.borrow().shut_wr);
                    if shut_rd || peer_shut_wr {
                        (0, Some(*remote))
                    } else {
                        return Err(-11);
                    }
                } else {
                    if rx.has_cow() {
                        rx.materialize_cow_to_bytes()?;
                    }
                    let count = total_cap.min(rx.len());
                    let mut tmp = Vec::new();
                    tmp.try_reserve(count).map_err(|_| -12)?;
                    let (s1, s2) = rx.as_slices();
                    let n1 = count.min(s1.len());
                    tmp.extend_from_slice(&s1[..n1]);
                    if n1 < count {
                        tmp.extend_from_slice(&s2[..count - n1]);
                    }
                    let mut pos = 0usize;
                    for &(base, len) in &iovecs {
                        if pos >= count {
                            break;
                        }
                        let chunk = len.min(count - pos);
                        if chunk != 0 {
                            space
                                .copy_to_user(base, &tmp[pos..pos + chunk])
                                .map_err(|_| -14)?;
                            pos += chunk;
                        }
                    }
                    let rem = *remote;
                    if !peek {
                        rx.discard(count);
                    }
                    (count, Some(rem))
                }
            }
            _ => return Err(-107),
        };
        drop(s);
        if msg_name != 0 {
            if let Some(addr) = from_addr {
                let copy_len = (msg_namelen as usize).min(16);
                if copy_len != 0 {
                    space
                        .copy_to_user(msg_name, &addr.bytes()[..copy_len])
                        .map_err(|_| -14)?;
                }
                space
                    .copy_to_user(msg_ptr + 8, &16u32.to_le_bytes())
                    .map_err(|_| -14)?;
            }
        }
        // Zero msg_controllen (offset 40) and msg_flags (offset 48).
        space
            .copy_to_user(msg_ptr + 40, &0usize.to_le_bytes())
            .map_err(|_| -14)?;
        space
            .copy_to_user(msg_ptr + 48, &0i32.to_le_bytes())
            .map_err(|_| -14)?;
        Ok(copied as i64)
    }

    pub(super) fn socket_send(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        socket: &Endpoint,
        request: FileRequest,
    ) -> Result<i64, i64> {
        let a = request.args;
        if a[2] > isize::MAX as usize {
            return Err(-22);
        }
        let s = socket.borrow();
        if s.datagram {
            let destination = if request.number == 64 || a[4] == 0 {
                match s.state {
                    State::Datagram {
                        peer: Some(dest), ..
                    } => dest,
                    _ => return Err(-89),
                }
            } else {
                Address::read(space, a[4], a[5])?.routed()
            };
            if !destination.local() {
                return Err(-101);
            }
            if destination.port == 0 {
                return Err(-22);
            }
            if a[2] > 65507 {
                return Err(-90);
            }
            let cur_gen = DATAGRAM_ROUTE_GEN.load(Ordering::Relaxed);
            let cached = if s.local.port != 0 {
                let from = Address {
                    ip: if s.local.ip == 0 {
                        destination.ip
                    } else {
                        s.local.ip
                    },
                    port: s.local.port,
                };
                match &s.state {
                    State::Datagram {
                        cached_route: Some((dst, gen, weak, _)),
                        ..
                    } if *dst == destination && *gen == cur_gen => {
                        weak.upgrade().map(|recv| (from, recv))
                    }
                    _ => None,
                }
            } else {
                None
            };
            drop(s);
            let (from, receiver_opt) = if let Some((from, recv)) = cached {
                (from, Some(recv))
            } else {
                let mut net = self.network.borrow_mut();
                let from = net.autobind(socket, destination.ip)?;
                let recv = net.find_datagram(destination, from);
                let new_gen = DATAGRAM_ROUTE_GEN.load(Ordering::Relaxed);
                drop(net);
                if let Some(r) = &recv {
                    if let State::Datagram { cached_route, .. } = &mut socket.borrow_mut().state {
                        *cached_route =
                            Some((destination, new_gen, Rc::downgrade(r), Rc::as_ptr(r)));
                    }
                }
                (from, recv)
            };
            if let Some(receiver) = receiver_opt {
                let mut receiver = receiver.borrow_mut();
                let State::Datagram {
                    rx,
                    free_bufs,
                    free_cow_boxes,
                    ..
                } = &mut receiver.state
                else {
                    unreachable!("datagram state");
                };
                // UDP drops packets when the receive queue is full.
                if rx.len() < QUEUE_CAP {
                    // Zero-copy COW datagram path for bulk loopback UDP (>= 16 KiB):
                    // copy only the leading partial/first page (`head`) and trailing
                    // partial page (`tail`), borrowing all interior full pages as
                    // read-only COW frames so sender header writes at offset 0 never
                    // trigger COW faults and steady-state receivers perform zero copies.
                    if a[2] >= COW_MIN_BYTES {
                        let off = a[1] & (PAGE_SIZE - 1);
                        let head_len = if off == 0 { PAGE_SIZE } else { PAGE_SIZE - off };
                        let rem = a[2] - head_len;
                        let n_pages = rem / PAGE_SIZE;
                        if n_pages >= 3 {
                            let mid_va = a[1] + head_len;
                            let tail_len = rem - n_pages * PAGE_SIZE;
                            let tail_va = mid_va + n_pages * PAGE_SIZE;
                            let mut cow = match free_cow_boxes.pop() {
                                Some(mut b) => {
                                    b.pages.clear();
                                    b.head.clear();
                                    b.tail.clear();
                                    b
                                }
                                None => alloc::boxed::Box::try_new(CowDatagram {
                                    head: Vec::new(),
                                    pages: VecDeque::new(),
                                    tail: Vec::new(),
                                    total_len: 0,
                                    ram: space.identity_ram(),
                                })
                                .map_err(|_| -12i64)?,
                            };
                            // SAFETY: sockets live in `open_files` inside `process::run`,
                            // which drops strictly before the backing `FramePool` drops.
                            if let Ok(true) = unsafe {
                                space.try_borrow_cow_pages(mid_va, n_pages, &mut cow.pages)
                            } {
                                let copy_into_vec =
                                    |va: usize, len: usize, buf: &mut Vec<u8>| -> Result<(), i64> {
                                        if buf.capacity() < len {
                                            buf.clear();
                                            buf.try_reserve_exact(len).map_err(|_| -12i64)?;
                                        }
                                        // SAFETY: `buf.capacity() >= len`; copy initializes `0..len`.
                                        let ok = unsafe {
                                            buf.set_len(len);
                                            match space.try_with_private_read_slice(
                                                va,
                                                len,
                                                |src| {
                                                    phys::fast_copy_slice(buf, src);
                                                },
                                            ) {
                                                Ok(Some(())) => true,
                                                Ok(None) => space.copy_from_user(va, buf).is_ok(),
                                                Err(_) => false,
                                            }
                                        };
                                        if !ok {
                                            buf.clear();
                                            return Err(-14);
                                        }
                                        Ok(())
                                    };
                                if let Err(e) = copy_into_vec(a[1], head_len, &mut cow.head) {
                                    cow.pages.clear();
                                    if free_cow_boxes.len() < DATAGRAM_POOL_CAP
                                        && cow.pages.capacity() <= 32
                                    {
                                        free_cow_boxes.push(cow);
                                    }
                                    return Err(e);
                                }
                                if tail_len != 0 {
                                    if let Err(e) = copy_into_vec(tail_va, tail_len, &mut cow.tail)
                                    {
                                        cow.pages.clear();
                                        cow.head.clear();
                                        if free_cow_boxes.len() < DATAGRAM_POOL_CAP
                                            && cow.pages.capacity() <= 32
                                        {
                                            free_cow_boxes.push(cow);
                                        }
                                        return Err(e);
                                    }
                                }
                                cow.total_len = a[2];
                                cow.ram = space.identity_ram();
                                if rx.len() == rx.capacity() && rx.try_reserve(1).is_err() {
                                    Datagram {
                                        from,
                                        payload: DatagramPayload::Cow(cow),
                                    }
                                    .recycle(free_bufs, free_cow_boxes);
                                    return Err(-12);
                                }
                                rx.push_back(Datagram {
                                    from,
                                    payload: DatagramPayload::Cow(cow),
                                });
                                if rx.len() >= COW_UDP_YIELD_MARK {
                                    UDP_YIELD_HINT.store(true, Ordering::Relaxed);
                                }
                                receiver.notify_read_waiter();
                                return Ok(a[2] as i64);
                            }
                            if free_cow_boxes.len() < DATAGRAM_POOL_CAP
                                && cow.pages.capacity() <= 32
                            {
                                free_cow_boxes.push(cow);
                            }
                        }
                    }
                    let mut bytes = free_bufs.pop().unwrap_or_default();
                    if bytes.len() < a[2] {
                        let old_len = bytes.len();
                        if bytes.capacity() < a[2] {
                            bytes.try_reserve_exact(a[2] - old_len).map_err(|_| -12)?;
                        }
                        // SAFETY: `bytes.capacity() >= a[2]`; zero `[old_len..a[2])`
                        // via wide `fast_zero_bytes` before exposing `a[2]` bytes.
                        unsafe {
                            phys::fast_zero_bytes(bytes.as_mut_ptr().add(old_len), a[2] - old_len);
                            bytes.set_len(a[2]);
                        }
                    } else {
                        bytes.truncate(a[2]);
                    }
                    if a[2] != 0 {
                        let ok = if (a[1] & (PAGE_SIZE - 1)) + a[2] <= PAGE_SIZE {
                            match space.try_with_private_read_slice(a[1], a[2], |src| {
                                gensokyo::mm::phys::fast_copy_slice(&mut bytes, src);
                            }) {
                                Ok(Some(())) => true,
                                Ok(None) => space.copy_from_user(a[1], &mut bytes).is_ok(),
                                Err(_) => false,
                            }
                        } else {
                            space.copy_from_user(a[1], &mut bytes).is_ok()
                        };
                        if !ok {
                            if free_bufs.len() < DATAGRAM_POOL_CAP && bytes.capacity() <= 65536 {
                                free_bufs.push(bytes);
                            }
                            return Err(-14);
                        }
                    }
                    if rx.len() == rx.capacity() {
                        rx.try_reserve(1).map_err(|_| -12)?;
                    }
                    rx.push_back(Datagram::from_bytes(from, bytes));
                    if rx.len() >= QUEUE_CAP - 64 {
                        UDP_YIELD_HINT.store(true, Ordering::Relaxed);
                    }
                    receiver.notify_read_waiter();
                } else if a[2] != 0 {
                    space.check_readable(a[1], a[2]).map_err(|_| -14)?;
                }
            } else if a[2] != 0 {
                space.check_readable(a[1], a[2]).map_err(|_| -14)?;
            }
            return Ok(a[2] as i64);
        }
        if s.shut_wr {
            return Err(-32);
        }
        let State::Connected { peer, .. } = &s.state else {
            return Err(-107);
        };
        let peer = peer.upgrade().ok_or(-32i64)?;
        drop(s);
        let mut peer = peer.borrow_mut();
        if peer.shut_rd {
            return Err(-32);
        }
        let State::Connected { rx, .. } = &mut peer.state else {
            return Err(-32);
        };
        let want = a[2].min(STREAM_CAP - rx.len());
        if want == 0 {
            return if a[2] == 0 { Ok(0) } else { Err(-11) };
        }
        // Zero-copy COW page borrowing for page-aligned bulk loopback writes
        // (>= 16 KiB) when no unconsumed byte tail precedes us.
        if rx.byte_len() == 0 && (a[1] & (PAGE_SIZE - 1)) == 0 && want >= COW_MIN_BYTES {
            if let Some(sent) = Self::socket_send_cow(space, &mut peer, a[1], want) {
                return Ok(sent);
            }
        }
        let State::Connected { rx, .. } = &mut peer.state else {
            return Err(-32);
        };
        if rx.has_cow() {
            rx.materialize_cow_to_bytes()?;
        }
        let cap_limit = rx.byte_capacity_limit();
        let mut want = a[2].min(cap_limit.saturating_sub(rx.length));
        if want == 0 {
            return if a[2] == 0 { Ok(0) } else { Err(-11) };
        }
        if let Err(err) = rx.ensure_capacity(rx.length + want) {
            let avail = rx.bytes.len().saturating_sub(rx.length);
            if avail == 0 {
                return Err(err);
            }
            want = want.min(avail);
        }
        {
            let (s1, s2) = rx.spare_slices_mut(want);
            let copied_fast = (a[1] & (PAGE_SIZE - 1)) + want <= PAGE_SIZE
                && matches!(
                    space
                        .try_with_private_read_slice(a[1], want, |src| {
                            let n1 = s1.len();
                            gensokyo::mm::phys::fast_copy_slice(s1, &src[..n1]);
                            if !s2.is_empty() {
                                gensokyo::mm::phys::fast_copy_slice(s2, &src[n1..]);
                            }
                        })
                        .map_err(|_| -14i64)?,
                    Some(())
                );
            if !copied_fast {
                space.copy_from_user(a[1], s1).map_err(|_| -14)?;
                if !s2.is_empty() {
                    space.copy_from_user(a[1] + s1.len(), s2).map_err(|_| -14)?;
                }
            }
        }
        rx.advance_write(want);
        #[cfg(feature = "perf-profile")]
        crate::perf_prof::record_stream(crate::perf_prof::StreamBytes::Copied, want);
        if want != 0 {
            peer.notify_read_waiter();
        }
        Ok(want as i64)
    }

    pub(super) fn socket_recv(
        space: &mut UserAddressSpace<'_, '_>,
        socket: &Endpoint,
        request: FileRequest,
    ) -> Result<i64, i64> {
        let a = request.args;
        if a[2] > isize::MAX as usize {
            return Err(-22);
        }
        if request.number == 63 && a[2] == 0 {
            return Ok(0);
        }
        let address = if request.number == 207 {
            AddressOut::capture(space, a[4], a[5])?
        } else {
            None
        };
        let peek = request.number == 207 && a[3] & PEEK != 0;
        let mut s = socket.borrow_mut();
        match &mut s.state {
            State::Datagram {
                rx,
                free_bufs,
                free_cow_boxes,
                ..
            } => {
                let packet = rx.front().ok_or(-11i64)?;
                let count = a[2].min(packet.len());
                let from = packet.from;
                match &packet.payload {
                    DatagramPayload::Bytes(bytes) => {
                        if count != 0 {
                            if (a[1] & (PAGE_SIZE - 1)) + count <= PAGE_SIZE {
                                match space
                                    .try_with_private_write_slice(a[1], count, |dst| {
                                        phys::fast_copy_slice(dst, &bytes[..count]);
                                    })
                                    .map_err(|_| -14i64)?
                                {
                                    Some(()) => {}
                                    None => space
                                        .copy_to_user(a[1], &bytes[..count])
                                        .map_err(|_| -14i64)?,
                                }
                            } else {
                                space
                                    .copy_to_user(a[1], &bytes[..count])
                                    .map_err(|_| -14i64)?;
                            }
                        }
                    }
                    DatagramPayload::Cow(cow) => {
                        let CowDatagram {
                            head,
                            pages,
                            tail,
                            total_len,
                            ..
                        } = &**cow;
                        let mut installed_zero_copy = false;
                        if !peek
                            && count == *total_len
                            && ((a[1].wrapping_add(head.len())) & (PAGE_SIZE - 1)) == 0
                        {
                            let head_va = a[1];
                            let mid_va = head_va + head.len();
                            let tail_va = mid_va + pages.len() * PAGE_SIZE;
                            // Pre-validate `head` and `tail` writable before installing
                            // COW pages so EFAULT never leaves partial receiver state.
                            let head_ok = match space.try_with_private_write_slice(
                                head_va,
                                head.len(),
                                |_| {},
                            ) {
                                Ok(Some(())) => true,
                                Ok(None) => space.check_writable(head_va, head.len()).is_ok(),
                                Err(_) => false,
                            };
                            let tail_ok = if tail.is_empty() {
                                true
                            } else {
                                match space.try_with_private_write_slice(
                                    tail_va,
                                    tail.len(),
                                    |_| {},
                                ) {
                                    Ok(Some(())) => true,
                                    Ok(None) => space.check_writable(tail_va, tail.len()).is_ok(),
                                    Err(_) => false,
                                }
                            };
                            if !head_ok || !tail_ok {
                                return Err(-14);
                            }
                            // SAFETY: queued COW pages belong to the same family
                            // `FramePool` as `space` and outlive `space`.
                            if let Ok(true) =
                                unsafe { space.try_install_cow_pages(mid_va, pages, pages.len()) }
                            {
                                match space
                                    .try_with_private_write_slice(head_va, head.len(), |dst| {
                                        phys::fast_copy_slice(dst, head);
                                    })
                                    .map_err(|_| -14i64)?
                                {
                                    Some(()) => {}
                                    None => {
                                        space.copy_to_user(head_va, head).map_err(|_| -14i64)?
                                    }
                                }
                                if !tail.is_empty() {
                                    match space
                                        .try_with_private_write_slice(tail_va, tail.len(), |dst| {
                                            phys::fast_copy_slice(dst, tail);
                                        })
                                        .map_err(|_| -14i64)?
                                    {
                                        Some(()) => {}
                                        None => {
                                            space.copy_to_user(tail_va, tail).map_err(|_| -14i64)?
                                        }
                                    }
                                }
                                installed_zero_copy = true;
                            }
                        }
                        if !installed_zero_copy && count != 0 {
                            packet.copy_range_to_user(space, 0, count, a[1])?;
                        }
                    }
                }
                AddressOut::write(space, address, from)?;
                if !peek {
                    if let Some(pkt) = rx.pop_front() {
                        pkt.recycle(free_bufs, free_cow_boxes);
                    }
                }
                Ok(count as i64)
            }
            State::Connected {
                remote, peer, rx, ..
            } => {
                if a[2] == 0 {
                    return Ok(0);
                }
                if rx.is_empty() {
                    let peer_shut_wr = peer.upgrade().is_none_or(|p| p.borrow().shut_wr);
                    return if s.shut_rd || peer_shut_wr {
                        Ok(0)
                    } else {
                        Err(-11)
                    };
                }
                let count = a[2].min(rx.len());
                if rx.has_cow() {
                    return Self::socket_recv_cow(
                        space, rx, peer, *remote, address, a[1], count, peek,
                    );
                }
                let (s1, s2) = rx.as_slices();
                let n1 = count.min(s1.len());
                let copied_fast = (a[1] & (gensokyo::mm::paging::PAGE_SIZE - 1)) + count
                    <= gensokyo::mm::paging::PAGE_SIZE
                    && matches!(
                        space
                            .try_with_private_write_slice(a[1], count, |dst| {
                                gensokyo::mm::phys::fast_copy_slice(&mut dst[..n1], &s1[..n1]);
                                if n1 < count {
                                    let n2 = count - n1;
                                    gensokyo::mm::phys::fast_copy_slice(&mut dst[n1..], &s2[..n2]);
                                }
                            })
                            .map_err(|_| -14i64)?,
                        Some(())
                    );
                if !copied_fast {
                    if n1 == count {
                        space.copy_to_user(a[1], &s1[..n1]).map_err(|_| -14i64)?;
                    } else {
                        let n2 = count - n1;
                        space
                            .copy_to_user_pair(a[1], &s1[..n1], &s2[..n2])
                            .map_err(|_| -14i64)?;
                    }
                }
                AddressOut::write(space, address, *remote)?;
                if !peek {
                    rx.discard(count);
                    if count != 0 {
                        if let Some(peer_rc) = peer.upgrade() {
                            if let Ok(mut peer_ref) = peer_rc.try_borrow_mut() {
                                peer_ref.notify_write_waiter();
                            }
                        }
                    }
                }
                Ok(count as i64)
            }
            _ => Err(-107),
        }
    }

    #[inline(never)]
    fn socket_send_cow(
        space: &mut UserAddressSpace<'_, '_>,
        peer: &mut Socket,
        buf_addr: usize,
        want: usize,
    ) -> Option<i64> {
        let State::Connected { rx, .. } = &mut peer.state else {
            return None;
        };
        let page_bytes = want & !(PAGE_SIZE - 1);
        let n_pages = page_bytes / PAGE_SIZE;
        // SAFETY: sockets live in `open_files` inside `process::run`, which
        // drops strictly before the backing `FramePool` drops.
        if let Ok(true) =
            unsafe { space.try_borrow_cow_pages(buf_addr, n_pages, &mut rx.cow_pages) }
        {
            rx.cow_bytes += page_bytes;
            #[cfg(feature = "perf-profile")]
            crate::perf_prof::record_stream(crate::perf_prof::StreamBytes::Borrowed, page_bytes);
            rx.cow_ram = Some(space.identity_ram());
            peer.notify_read_waiter();
            return Some(page_bytes as i64);
        }
        None
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn socket_recv_cow(
        space: &mut UserAddressSpace<'_, '_>,
        rx: &mut StreamRing,
        peer: &Weak<RefCell<Socket>>,
        remote: Address,
        address: Option<AddressOut>,
        buf_addr: usize,
        count: usize,
        peek: bool,
    ) -> Result<i64, i64> {
        // Zero-copy COW receive when receiving >= 16 KiB into a page-aligned
        // writable private/COW/reserved user buffer.
        if !peek
            && rx.cow_head_off == 0
            && (buf_addr & (PAGE_SIZE - 1)) == 0
            && count >= COW_MIN_BYTES
        {
            let page_bytes = count & !(PAGE_SIZE - 1);
            let n_pages = page_bytes / PAGE_SIZE;
            // SAFETY: queued COW pages belong to the same family `FramePool` as
            // `space` and outlive `space`.
            if let Ok(true) =
                unsafe { space.try_install_cow_pages(buf_addr, &rx.cow_pages, n_pages) }
            {
                AddressOut::write(space, address, remote)?;
                for _ in 0..n_pages {
                    rx.cow_pages.pop_front();
                }
                rx.cow_bytes -= page_bytes;
                #[cfg(feature = "perf-profile")]
                crate::perf_prof::record_stream(
                    crate::perf_prof::StreamBytes::Installed,
                    page_bytes,
                );
                if let Some(peer_rc) = peer.upgrade() {
                    if let Ok(mut peer_ref) = peer_rc.try_borrow_mut() {
                        peer_ref.notify_write_waiter();
                    }
                }
                return Ok(page_bytes as i64);
            }
        }
        // General fallback (peek, unaligned/small buffer, mlock, etc.):
        // copy directly from queued COW frames to user space.
        let ram = rx.cow_ram.expect("cow_ram present when cow_bytes > 0");
        space.check_writable(buf_addr, count).map_err(|_| -14i64)?;
        let mut copied = 0usize;
        let mut page_idx = 0usize;
        let mut off = rx.cow_head_off;
        while copied < count {
            let chunk = (PAGE_SIZE - off).min(count - copied);
            let phys = gensokyo::mm::PhysAddr(rx.cow_pages[page_idx].address().0 + off);
            // SAFETY: owned live RAM frame vouchered by `ram`.
            let res = unsafe {
                phys::with_identity_slice(&ram, phys, chunk, |src| {
                    space.copy_to_user(buf_addr + copied, src)
                })
            };
            res.map_err(|_| -14i64)?;
            copied += chunk;
            off += chunk;
            if off == PAGE_SIZE {
                off = 0;
                page_idx += 1;
            }
        }
        AddressOut::write(space, address, remote)?;
        if !peek {
            for _ in 0..page_idx {
                rx.cow_pages.pop_front();
            }
            rx.cow_head_off = off;
            rx.cow_bytes -= count;
            #[cfg(feature = "perf-profile")]
            crate::perf_prof::record_stream(crate::perf_prof::StreamBytes::Fallback, count);
            if rx.cow_bytes == 0 {
                rx.cow_head_off = 0;
            }
            if count != 0 {
                if let Some(peer_rc) = peer.upgrade() {
                    if let Ok(mut peer_ref) = peer_rc.try_borrow_mut() {
                        peer_ref.notify_write_waiter();
                    }
                }
            }
        }
        Ok(count as i64)
    }
}
