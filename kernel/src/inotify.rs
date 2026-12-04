//! Bounded family-scoped Linux `inotify` subsystem (`inotify_init1`,
//! `inotify_add_watch`, `inotify_rm_watch`).
//!
//! All instances register weak handles with a family-shared `InotifyHub` behind
//! `Rc<RefCell<_>>` on the sole-hart SIE=0 kernel boundary. Event serialization
//! follows Linux `struct inotify_event` (`wd: i32`, `mask: u32`, `cookie: u32`,
//! `len: u32`, followed by NUL-terminated name padded to 16-byte alignment).

use alloc::{
    collections::VecDeque,
    rc::{Rc, Weak},
    vec::Vec,
};
use core::cell::RefCell;

pub const IN_ACCESS: u32 = 0x0000_0001;
pub const IN_MODIFY: u32 = 0x0000_0002;
pub const IN_ATTRIB: u32 = 0x0000_0004;
pub const IN_CLOSE_WRITE: u32 = 0x0000_0008;
pub const IN_CLOSE_NOWRITE: u32 = 0x0000_0010;
pub const IN_OPEN: u32 = 0x0000_0020;
pub const IN_MOVED_FROM: u32 = 0x0000_0040;
pub const IN_MOVED_TO: u32 = 0x0000_0080;
pub const IN_CREATE: u32 = 0x0000_0100;
pub const IN_DELETE: u32 = 0x0000_0200;
pub const IN_DELETE_SELF: u32 = 0x0000_0400;
pub const IN_MOVE_SELF: u32 = 0x0000_0800;
pub const IN_Q_OVERFLOW: u32 = 0x0000_4000;
pub const IN_IGNORED: u32 = 0x0000_8000;
pub const IN_ONLYDIR: u32 = 0x0100_0000;
pub const IN_DONT_FOLLOW: u32 = 0x0200_0000;
pub const IN_MASK_CREATE: u32 = 0x1000_0000;
pub const IN_MASK_ADD: u32 = 0x2000_0000;
pub const IN_ISDIR: u32 = 0x4000_0000;
pub const IN_ONESHOT: u32 = 0x8000_0000;

pub const IN_ALL_EVENTS: u32 = 0x0000_0fff;
pub const IN_NONBLOCK: u32 = 0x800;
pub const IN_CLOEXEC: u32 = 0x8_0000;

const HEADER_BYTES: usize = 16;
const MAX_WATCHES: usize = 128;
const MAX_EVENTS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InotifyEvent {
    pub wd: i32,
    pub mask: u32,
    pub cookie: u32,
    pub name: Vec<u8>,
}

impl InotifyEvent {
    pub fn padded_name_len(&self) -> usize {
        if self.name.is_empty() {
            0
        } else {
            (self.name.len() + 1 + 15) & !15
        }
    }

    pub fn encoded_len(&self) -> usize {
        HEADER_BYTES + self.padded_name_len()
    }

    pub fn encode(&self, out: &mut [u8]) -> usize {
        let name_len = self.padded_name_len();
        let total = HEADER_BYTES + name_len;
        out[0..4].copy_from_slice(&self.wd.to_le_bytes());
        out[4..8].copy_from_slice(&self.mask.to_le_bytes());
        out[8..12].copy_from_slice(&self.cookie.to_le_bytes());
        out[12..16].copy_from_slice(&(name_len as u32).to_le_bytes());
        if name_len > 0 {
            out[HEADER_BYTES..total].fill(0);
            out[HEADER_BYTES..HEADER_BYTES + self.name.len()].copy_from_slice(&self.name);
        }
        total
    }
}

struct Watch {
    wd: i32,
    dev: u64,
    ino: u64,
    mask: u32,
}

pub struct InotifyInstance {
    watches: Vec<Watch>,
    events: VecDeque<InotifyEvent>,
    next_wd: i32,
}

impl Default for InotifyInstance {
    fn default() -> Self {
        Self::new()
    }
}

impl InotifyInstance {
    pub fn new() -> Self {
        Self {
            watches: Vec::new(),
            events: VecDeque::new(),
            next_wd: 1,
        }
    }

    pub fn add_watch(&mut self, dev: u64, ino: u64, mask: u32) -> Result<i32, i64> {
        if mask & IN_ALL_EVENTS == 0 {
            return Err(-22);
        }
        if mask & IN_MASK_ADD != 0 && mask & IN_MASK_CREATE != 0 {
            return Err(-22);
        }
        if let Some(existing) = self
            .watches
            .iter_mut()
            .find(|w| w.dev == dev && w.ino == ino)
        {
            if mask & IN_MASK_CREATE != 0 {
                return Err(-17); // EEXIST
            }
            if mask & IN_MASK_ADD != 0 {
                existing.mask |= mask;
            } else {
                existing.mask = mask;
            }
            return Ok(existing.wd);
        }
        if self.watches.len() >= MAX_WATCHES {
            return Err(-28); // ENOSPC
        }
        let wd = self.next_wd;
        self.next_wd = self.next_wd.checked_add(1).ok_or(-28i64)?;
        self.watches.try_reserve(1).map_err(|_| -12i64)?;
        self.watches.push(Watch { wd, dev, ino, mask });
        Ok(wd)
    }

    pub fn rm_watch(&mut self, wd: i32) -> Result<(), i64> {
        let pos = self.watches.iter().position(|w| w.wd == wd).ok_or(-22i64)?;
        self.watches.swap_remove(pos);
        self.push_event(wd, IN_IGNORED, 0, &[]);
        Ok(())
    }

    fn push_event(&mut self, wd: i32, mask: u32, cookie: u32, name: &[u8]) {
        if let Some(last) = self.events.back() {
            if last.wd == wd && last.mask == mask && last.cookie == cookie && last.name == name {
                return; // Linux coalesces identical consecutive events.
            }
        }
        if self.events.len() >= MAX_EVENTS {
            if self.events.back().is_none_or(|e| e.mask != IN_Q_OVERFLOW) {
                let _ = self.events.try_reserve(1);
                self.events.push_back(InotifyEvent {
                    wd: -1,
                    mask: IN_Q_OVERFLOW,
                    cookie: 0,
                    name: Vec::new(),
                });
            }
            return;
        }
        let mut owned = Vec::new();
        if !name.is_empty() {
            if owned.try_reserve_exact(name.len()).is_err() {
                return;
            }
            owned.extend_from_slice(name);
        }
        if self.events.try_reserve(1).is_ok() {
            self.events.push_back(InotifyEvent {
                wd,
                mask,
                cookie,
                name: owned,
            });
        }
    }

    pub fn notify(&mut self, dev: u64, ino: u64, mask: u32, cookie: u32, name: &[u8]) {
        let mut idx = 0;
        while idx < self.watches.len() {
            if self.watches[idx].dev == dev && self.watches[idx].ino == ino {
                let wd = self.watches[idx].wd;
                let wmask = self.watches[idx].mask;
                let event_bits = mask & IN_ALL_EVENTS;
                if wmask & event_bits != 0 {
                    self.push_event(wd, mask, cookie, name);
                    if wmask & IN_ONESHOT != 0 {
                        self.watches.swap_remove(idx);
                        self.push_event(wd, IN_IGNORED, 0, &[]);
                        continue;
                    }
                }
                if mask & IN_DELETE_SELF != 0 {
                    self.watches.swap_remove(idx);
                    self.push_event(wd, IN_IGNORED, 0, &[]);
                    continue;
                }
            }
            idx += 1;
        }
    }

    pub fn read_events(&mut self, out: &mut [u8]) -> Result<usize, i64> {
        let Some(front) = self.events.front() else {
            return Err(-11); // EAGAIN
        };
        if out.len() < front.encoded_len() {
            return Err(-22); // EINVAL
        }
        let mut written = 0usize;
        while let Some(front) = self.events.front() {
            let need = front.encoded_len();
            if written + need > out.len() {
                break;
            }
            let ev = self.events.pop_front().expect("checked front");
            written += ev.encode(&mut out[written..written + need]);
        }
        Ok(written)
    }

    pub fn readable_bytes(&self) -> usize {
        self.events.iter().map(InotifyEvent::encoded_len).sum()
    }

    pub fn poll_events(&self) -> u16 {
        if !self.events.is_empty() {
            0x001 | 0x040 // POLLIN | POLLRDNORM
        } else {
            0
        }
    }
}

#[derive(Default)]
pub struct InotifyHub {
    instances: Vec<Weak<RefCell<InotifyInstance>>>,
    next_cookie: u32,
}

impl InotifyHub {
    pub fn register(&mut self, inst: &Rc<RefCell<InotifyInstance>>) -> Result<(), i64> {
        self.instances.retain(|w| w.strong_count() > 0);
        self.instances.try_reserve(1).map_err(|_| -12i64)?;
        self.instances.push(Rc::downgrade(inst));
        Ok(())
    }

    /// Fast O(1) check used on VFS write/open/close hot paths to skip metadata
    /// and parent-directory lookups when no inotify watches are active.
    pub fn has_watches(&self) -> bool {
        !self.instances.is_empty()
            && self
                .instances
                .iter()
                .any(|w| w.upgrade().is_some_and(|i| !i.borrow().watches.is_empty()))
    }

    pub fn next_cookie(&mut self) -> u32 {
        self.next_cookie = self.next_cookie.wrapping_add(1).max(1);
        self.next_cookie
    }

    pub fn notify(&mut self, dev: u64, ino: u64, mask: u32, cookie: u32, name: &[u8]) {
        if self.instances.is_empty() {
            return;
        }
        let mut live = false;
        for weak in &self.instances {
            if let Some(rc) = weak.upgrade() {
                live = true;
                rc.borrow_mut().notify(dev, ino, mask, cookie, name);
            }
        }
        if !live {
            self.instances.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_notify_read_and_rm_watch_ignored() {
        let mut hub = InotifyHub::default();
        let inst = Rc::new(RefCell::new(InotifyInstance::new()));
        hub.register(&inst).unwrap();
        let wd = inst
            .borrow_mut()
            .add_watch(1, 42, IN_CREATE | IN_MODIFY)
            .unwrap();
        assert_eq!(wd, 1);
        hub.notify(1, 42, IN_CREATE, 0, b"hello");
        assert!(inst.borrow().readable_bytes() == 32);
        let mut buf = [0u8; 64];
        assert_eq!(inst.borrow_mut().read_events(&mut buf[..16]), Err(-22));
        let n = inst.borrow_mut().read_events(&mut buf).unwrap();
        assert_eq!(n, 32);
        assert_eq!(i32::from_le_bytes(buf[0..4].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(buf[4..8].try_into().unwrap()), IN_CREATE);
        assert_eq!(&buf[16..21], b"hello");
        inst.borrow_mut().rm_watch(wd).unwrap();
        let n2 = inst.borrow_mut().read_events(&mut buf).unwrap();
        assert_eq!(n2, 16);
        assert_eq!(
            u32::from_le_bytes(buf[4..8].try_into().unwrap()),
            IN_IGNORED
        );
    }
}
