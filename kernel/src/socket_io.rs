use super::{fd_error, FileOutcome, Files, Target};
use crate::syscall::FileRequest;
use alloc::{
    collections::VecDeque,
    rc::{Rc, Weak},
    vec::Vec,
};
use core::cell::RefCell;
use gensokyo::{fd, mm::user::UserAddressSpace};

const NONBLOCK: u32 = 0x800;
const CLOEXEC: u32 = 0x80000;
const DONTWAIT: usize = 0x40;
const LOOPBACK: u32 = 0x7f000001;
const STREAM_CAP: usize = 16384;
const QUEUE_CAP: usize = 16;
type Endpoint = Rc<RefCell<Socket>>;

#[derive(Clone, Copy, Default)]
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
        space.copy_from_user(ptr, &mut bytes).map_err(|_| -14)?;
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
        space: &UserAddressSpace<'_, '_>,
        ptr: usize,
        len_ptr: usize,
    ) -> Result<Option<Self>, i64> {
        if ptr == 0 {
            return Ok(None);
        }
        let mut b = [0; 4];
        space.copy_from_user(len_ptr, &mut b).map_err(|_| -14)?;
        let len = usize::try_from(i32::from_le_bytes(b))
            .map_err(|_| -22i64)?
            .min(16);
        if len != 0 {
            space.check_writable(ptr, len).map_err(|_| -14)?;
        }
        space.check_writable(len_ptr, 4).map_err(|_| -14)?;
        Ok(Some(Self { ptr, len_ptr, len }))
    }
    fn write(
        space: &UserAddressSpace<'_, '_>,
        dest: Option<Self>,
        addr: Address,
    ) -> Result<(), i64> {
        if let Some(out) = dest {
            if out.len != 0 {
                space
                    .copy_to_user(out.ptr, &addr.bytes()[..out.len])
                    .map_err(|_| -14)?;
            }
            space
                .copy_to_user(out.len_ptr, &16u32.to_le_bytes())
                .map_err(|_| -14)?;
        }
        Ok(())
    }
}

struct Datagram {
    from: Address,
    bytes: Vec<u8>,
}
enum State {
    Datagram(VecDeque<Datagram>),
    Fresh,
    Listener {
        backlog: usize,
        pending: VecDeque<Endpoint>,
    },
    Connected {
        remote: Address,
        peer: Weak<RefCell<Socket>>,
        rx: VecDeque<u8>,
    },
}

pub(crate) struct Socket {
    local: Address,
    datagram: bool,
    timeout: Option<gensokyo::time::Timespec>,
    state: State,
}

impl Socket {
    fn new(datagram: bool) -> Result<Endpoint, i64> {
        Rc::try_new(RefCell::new(Self {
            local: Address::default(),
            datagram,
            timeout: None,
            state: if datagram {
                State::Datagram(VecDeque::new())
            } else {
                State::Fresh
            },
        }))
        .map_err(|_| -12)
    }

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
        let State::Connected { peer, .. } = &self.state else {
            return Err(-107);
        };
        let peer = peer.upgrade().ok_or(-32i64)?;
        let mut peer = peer.borrow_mut();
        let State::Connected { rx, .. } = &mut peer.state else {
            return Err(-32);
        };
        let count = buffer.len().min(STREAM_CAP - rx.len());
        if count == 0 {
            return if buffer.is_empty() { Ok(0) } else { Err(-11) };
        }
        let filled = fill(&mut buffer[..count])?;
        if filled > count {
            return Err(-5);
        }
        rx.try_reserve(filled).map_err(|_| -12)?;
        rx.extend(buffer[..filled].iter().copied());
        Ok(filled)
    }

    pub(super) fn events(&self) -> u16 {
        use crate::poll::{HUP, IN, OUT, RDNORM, WRNORM};
        let (read, write, hup) = match &self.state {
            State::Datagram(rx) => (!rx.is_empty(), true, false),
            State::Listener { pending, .. } => (!pending.is_empty(), false, false),
            State::Connected { peer, rx, .. } => match peer.upgrade() {
                Some(peer) => {
                    let writable = matches!(&peer.borrow().state, State::Connected { rx, .. } if rx.len() < STREAM_CAP);
                    (!rx.is_empty(), writable, false)
                }
                None => (true, true, true),
            },
            State::Fresh => (false, false, false),
        };
        (if read { IN | RDNORM } else { 0 })
            | (if write { OUT | WRNORM } else { 0 })
            | if hup { HUP } else { 0 }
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
    fn bind(&mut self, socket: &Endpoint, mut addr: Address) -> Result<Address, i64> {
        let datagram = socket.borrow().datagram;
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
        } else if self.find(addr, datagram).is_some() {
            return Err(-98);
        }
        self.bound.try_reserve(1).map_err(|_| -12)?;
        self.bound.push(Rc::downgrade(socket));
        socket.borrow_mut().local = addr;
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
        pool: &'a fd::OpenFiles<Target>,
        space: &UserAddressSpace<'_, '_>,
        request: FileRequest,
        nofile: usize,
    ) -> Option<FileOutcome> {
        let a = request.args;
        let nr = request.number;
        if nr == 198 {
            let result = (|| {
                if a[0] as i32 != 2 {
                    return Err(-97);
                }
                let ty = a[1] as u32;
                let datagram = match ty & !(CLOEXEC | NONBLOCK) {
                    1 if matches!(a[2] as i32, 0 | 6) => false,
                    2 if matches!(a[2] as i32, 0 | 17) => true,
                    1 | 2 => return Err(-93),
                    _ => return Err(-22),
                };
                self.table
                    .check_open_capacity_limited(pool, nofile)
                    .map_err(fd_error)?;
                self.table
                    .open_limited(
                        pool,
                        Target::Socket(Socket::new(datagram)?),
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
                if a[0] as i32 != 1 {
                    return Err(-97);
                }
                let ty = a[1] as u32;
                if ty & !(CLOEXEC | NONBLOCK) != 1 {
                    return Err(-22);
                }
                if a[2] as i32 != 0 {
                    return Err(-93);
                }
                space.check_writable(a[3], 8).map_err(|_| -14)?;
                self.table
                    .check_open_capacity_n_limited(pool, 2, nofile)
                    .map_err(fd_error)?;
                let left = Socket::new(false)?;
                let right = Socket::new(false)?;
                left.borrow_mut().state = State::Connected {
                    remote: Address::default(),
                    peer: Rc::downgrade(&right),
                    rx: VecDeque::new(),
                };
                right.borrow_mut().state = State::Connected {
                    remote: Address::default(),
                    peer: Rc::downgrade(&left),
                    rx: VecDeque::new(),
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
        let dedicated = matches!(nr, 200..=208 | 242);
        if !dedicated && !matches!(nr, 63 | 64) {
            return None;
        }
        let (socket, nonblock) = match self.table.description(a[0] as i32 as usize) {
            Ok(desc) => match &desc.object {
                Target::Socket(socket) => (socket.clone(), desc.status_flags & NONBLOCK != 0),
                _ if dedicated => return Some(FileOutcome::Return(-88)),
                _ => return None,
            },
            Err(err) if dedicated => return Some(FileOutcome::Return(fd_error(err))),
            Err(_) => return None,
        };
        let flags = if matches!(nr, 206 | 207) { a[3] } else { 0 };
        if flags & !(DONTWAIT | if nr == 206 { 0x4000 } else { 0 }) != 0 {
            return Some(FileOutcome::Return(-95));
        }
        let result = self.socket_request(pool, space, &socket, request, nofile);
        Some(match result {
            Err(-11)
                if !nonblock
                    && flags & DONTWAIT == 0
                    && matches!(nr, 63 | 64 | 202 | 206 | 207 | 242) =>
            {
                let timeout = socket.borrow().timeout;
                if let Some(timeout) = timeout.filter(|_| matches!(nr, 63 | 202 | 207 | 242)) {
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
        pool: &'a fd::OpenFiles<Target>,
        space: &UserAddressSpace<'_, '_>,
        socket: &Endpoint,
        request: FileRequest,
        nofile: usize,
    ) -> Result<i64, i64> {
        let a = request.args;
        match request.number {
            200 => {
                self.network
                    .borrow_mut()
                    .bind(socket, Address::read(space, a[1], a[2])?)?;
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
                let addr = AddressOut::capture(space, a[1], a[2])?;
                let mut s = socket.borrow_mut();
                let State::Listener { pending, .. } = &mut s.state else {
                    return Err(-22);
                };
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
                let accepted = Socket::new(false)?;
                let local = network.autobind(socket, destination.ip)?;
                {
                    let mut s = accepted.borrow_mut();
                    s.local = destination;
                    s.state = State::Connected {
                        remote: local,
                        peer: Rc::downgrade(socket),
                        rx: VecDeque::new(),
                    };
                }
                socket.borrow_mut().state = State::Connected {
                    remote: destination,
                    peer: Rc::downgrade(&accepted),
                    rx: VecDeque::new(),
                };
                let mut listener = listener.borrow_mut();
                let State::Listener { pending, .. } = &mut listener.state else {
                    unreachable!("checked listener");
                };
                pending.push_back(accepted);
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
                        _ => return Err(-107),
                    }
                };
                AddressOut::write(space, addr, selected)?;
                Ok(0)
            }
            206 | 64 => self.socket_send(space, socket, request),
            207 | 63 => Self::socket_recv(space, socket, request),
            208 => {
                // asm-generic SO_RCVTIMEO_OLD uses two LP64 timeval words.
                if a[1] as i32 != 1 || !matches!(a[2] as i32, 20 | 66) {
                    return Err(-92);
                }
                if a[4] < 16 {
                    return Err(-22);
                }
                let mut bytes = [0; 16];
                space.copy_from_user(a[3], &mut bytes).map_err(|_| -14)?;
                let sec = i64::from_le_bytes(bytes[..8].try_into().unwrap());
                let usec = i64::from_le_bytes(bytes[8..].try_into().unwrap());
                if !(0..1_000_000).contains(&usec) {
                    return Err(-33);
                }
                let t = gensokyo::time::Timespec::new(sec, usec * 1000).map_err(|_| -33)?;
                socket.borrow_mut().timeout = (sec != 0 || usec != 0).then_some(t);
                Ok(0)
            }
            _ => Err(-95),
        }
    }

    fn socket_send(
        &self,
        space: &UserAddressSpace<'_, '_>,
        socket: &Endpoint,
        request: FileRequest,
    ) -> Result<i64, i64> {
        let a = request.args;
        if a[2] > isize::MAX as usize {
            return Err(-22);
        }
        let s = socket.borrow();
        if s.datagram {
            if request.number == 64 || a[4] == 0 {
                return Err(-89);
            }
            let destination = Address::read(space, a[4], a[5])?.routed();
            if !destination.local() {
                return Err(-101);
            }
            if destination.port == 0 {
                return Err(-22);
            }
            if a[2] > 65507 {
                return Err(-90);
            }
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(a[2]).map_err(|_| -12)?;
            bytes.resize(a[2], 0);
            if !bytes.is_empty() {
                space.copy_from_user(a[1], &mut bytes).map_err(|_| -14)?;
            }
            drop(s);
            let mut net = self.network.borrow_mut();
            let from = net.autobind(socket, destination.ip)?;
            if let Some(receiver) = net.find(destination, true) {
                let mut receiver = receiver.borrow_mut();
                let State::Datagram(rx) = &mut receiver.state else {
                    unreachable!("datagram state");
                };
                // UDP drops packets when the receive queue is full.
                if rx.len() < QUEUE_CAP {
                    rx.try_reserve(1).map_err(|_| -12)?;
                    rx.push_back(Datagram { from, bytes });
                }
            }
            return Ok(a[2] as i64);
        }
        let State::Connected { peer, .. } = &s.state else {
            return Err(-107);
        };
        let peer = peer.upgrade().ok_or(-32i64)?;
        let mut peer = peer.borrow_mut();
        let State::Connected { rx, .. } = &mut peer.state else {
            return Err(-32);
        };
        let count = a[2].min(4096).min(STREAM_CAP - rx.len());
        if count == 0 {
            return if a[2] == 0 { Ok(0) } else { Err(-11) };
        }
        let mut buffer = [0; 4096];
        space
            .copy_from_user(a[1], &mut buffer[..count])
            .map_err(|_| -14)?;
        rx.try_reserve(count).map_err(|_| -12)?;
        rx.extend(buffer[..count].iter().copied());
        Ok(count as i64)
    }

    fn socket_recv(
        space: &UserAddressSpace<'_, '_>,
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
        let mut s = socket.borrow_mut();
        match &mut s.state {
            State::Datagram(rx) => {
                let packet = rx.front().ok_or(-11i64)?;
                let count = a[2].min(packet.bytes.len());
                if count != 0 {
                    space
                        .copy_to_user(a[1], &packet.bytes[..count])
                        .map_err(|_| -14)?;
                }
                AddressOut::write(space, address, packet.from)?;
                rx.pop_front();
                Ok(count as i64)
            }
            State::Connected { remote, peer, rx } => {
                if a[2] == 0 {
                    return Ok(0);
                }
                if rx.is_empty() {
                    return if peer.strong_count() == 0 {
                        Ok(0)
                    } else {
                        Err(-11)
                    };
                }
                let count = a[2].min(rx.len()).min(4096);
                let mut bytes = [0; 4096];
                for (to, from) in bytes[..count].iter_mut().zip(rx.iter()) {
                    *to = *from;
                }
                space.copy_to_user(a[1], &bytes[..count]).map_err(|_| -14)?;
                AddressOut::write(space, address, *remote)?;
                rx.drain(..count);
                Ok(count as i64)
            }
            _ => Err(-107),
        }
    }
}
