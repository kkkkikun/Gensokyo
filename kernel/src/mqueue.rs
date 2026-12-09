//! Bounded POSIX message queues (`mq_open`, `mq_unlink`, `mq_timedsend`,
//! `mq_timedreceive`, `mq_notify`, `mq_getsetattr`).
//!
//! All queues live in a family-scoped table behind `Rc<RefCell<_>>` on the
//! sole-hart SIE=0 kernel boundary. Layout matches Linux LP64 `struct mq_attr`
//! (64 bytes: 4 active `i64` fields + 4 reserved `i64` fields).

use alloc::{collections::VecDeque, rc::Rc, vec::Vec};
use core::cell::RefCell;

pub const DEFAULT_MAXMSG: i64 = 10;
pub const DEFAULT_MSGSIZE: i64 = 8192;
pub const HARD_MAXMSG: i64 = 64;
pub const HARD_MSGSIZE: i64 = 65536;
pub const MQ_PRIO_MAX: u32 = 32768;
pub const MQ_ATTR_BYTES: usize = 64;
const MAX_QUEUES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MqAttr {
    pub flags: i64,
    pub maxmsg: i64,
    pub msgsize: i64,
    pub curmsgs: i64,
}

impl MqAttr {
    pub fn from_bytes(raw: &[u8; MQ_ATTR_BYTES]) -> Self {
        Self {
            flags: i64::from_le_bytes(raw[0..8].try_into().unwrap()),
            maxmsg: i64::from_le_bytes(raw[8..16].try_into().unwrap()),
            msgsize: i64::from_le_bytes(raw[16..24].try_into().unwrap()),
            curmsgs: i64::from_le_bytes(raw[24..32].try_into().unwrap()),
        }
    }

    pub fn to_bytes(self) -> [u8; MQ_ATTR_BYTES] {
        let mut out = [0u8; MQ_ATTR_BYTES];
        out[0..8].copy_from_slice(&self.flags.to_le_bytes());
        out[8..16].copy_from_slice(&self.maxmsg.to_le_bytes());
        out[16..24].copy_from_slice(&self.msgsize.to_le_bytes());
        out[24..32].copy_from_slice(&self.curmsgs.to_le_bytes());
        out
    }
}

pub struct Message {
    pub prio: u32,
    pub data: Vec<u8>,
}

pub struct Mqueue {
    pub maxmsg: usize,
    pub msgsize: usize,
    pub msgs: VecDeque<Message>,
    pub notify_owner: Option<(u32, u8)>, // (pid, signo; 0 = SIGEV_NONE)
    pub owner_uid: u32,
    pub mode: u32,
}

impl Mqueue {
    pub fn new(maxmsg: i64, msgsize: i64) -> Result<Self, i64> {
        if maxmsg <= 0 || maxmsg > HARD_MAXMSG || msgsize <= 0 || msgsize > HARD_MSGSIZE {
            return Err(-22);
        }
        Ok(Self {
            maxmsg: maxmsg as usize,
            msgsize: msgsize as usize,
            msgs: VecDeque::new(),
            notify_owner: None,
            owner_uid: 0,
            mode: 0o666,
        })
    }

    pub fn attr(&self, nonblock: bool) -> MqAttr {
        MqAttr {
            flags: if nonblock { 0x800 } else { 0 },
            maxmsg: self.maxmsg as i64,
            msgsize: self.msgsize as i64,
            curmsgs: self.msgs.len() as i64,
        }
    }

    pub fn send(&mut self, data: &[u8], prio: u32) -> Result<Option<(u32, u8)>, i64> {
        if prio >= MQ_PRIO_MAX {
            return Err(-22);
        }
        if data.len() > self.msgsize {
            return Err(-90); // EMSGSIZE
        }
        if self.msgs.len() >= self.maxmsg {
            return Err(-11); // EAGAIN
        }
        let mut buf = Vec::new();
        buf.try_reserve_exact(data.len()).map_err(|_| -12i64)?;
        buf.extend_from_slice(data);
        let was_empty = self.msgs.is_empty();
        // Insert after all messages with priority >= prio (higher priority first, FIFO within equal).
        let pos = self
            .msgs
            .iter()
            .position(|m| m.prio < prio)
            .unwrap_or(self.msgs.len());
        self.msgs.try_reserve(1).map_err(|_| -12i64)?;
        self.msgs.insert(pos, Message { prio, data: buf });
        Ok(if was_empty {
            self.notify_owner.take()
        } else {
            None
        })
    }

    pub fn receive(&mut self, buf_len: usize) -> Result<Message, i64> {
        if buf_len < self.msgsize {
            return Err(-90); // EMSGSIZE
        }
        self.msgs.pop_front().ok_or(-11)
    }

    pub fn poll_events(&self) -> u16 {
        let mut ev = 0u16;
        if !self.msgs.is_empty() {
            ev |= 0x001 | 0x040; // POLLIN | POLLRDNORM
        }
        if self.msgs.len() < self.maxmsg {
            ev |= 0x004 | 0x100; // POLLOUT | POLLWRNORM
        }
        ev
    }
}

pub fn validate_name(name: &[u8]) -> Result<&[u8], i64> {
    if name.is_empty() {
        return Err(-22);
    }
    let stripped = name.strip_prefix(b"/").unwrap_or(name);
    if stripped.is_empty() || stripped == b"." || stripped == b".." || stripped.contains(&b'/') {
        return Err(-22);
    }
    if stripped.len() > 255 {
        return Err(-36); // ENAMETOOLONG
    }
    Ok(stripped)
}

#[derive(Default)]
pub struct MqueueTable {
    entries: Vec<(Vec<u8>, Rc<RefCell<Mqueue>>)>,
}

impl MqueueTable {
    pub fn open(
        &mut self,
        raw_name: &[u8],
        oflag: u32,
        attr: Option<MqAttr>,
    ) -> Result<Rc<RefCell<Mqueue>>, i64> {
        self.open_with_uid(raw_name, oflag, attr, 0, 0o666)
    }

    pub fn open_with_uid(
        &mut self,
        raw_name: &[u8],
        oflag: u32,
        attr: Option<MqAttr>,
        euid: u32,
        mode: u32,
    ) -> Result<Rc<RefCell<Mqueue>>, i64> {
        let name = validate_name(raw_name)?;
        let creat = oflag & 0x40 != 0;
        let excl = oflag & 0x80 != 0;
        if let Some((_, q)) = self.entries.iter().find(|(n, _)| n.as_slice() == name) {
            if creat && excl {
                return Err(-17); // EEXIST
            }
            if euid != 0 {
                let qb = q.borrow();
                let perm = if euid == qb.owner_uid {
                    (qb.mode >> 6) & 7
                } else {
                    qb.mode & 7
                };
                let acc = oflag & 3;
                let need = match acc {
                    0 => 4,
                    1 => 2,
                    2 => 6,
                    _ => 0,
                };
                if (perm & need) != need {
                    return Err(-13); // EACCES
                }
            }
            return Ok(q.clone());
        }
        if !creat {
            return Err(-2); // ENOENT
        }
        if self.entries.len() >= MAX_QUEUES || self.entries.len() >= crate::fs::procfs::queues_max()
        {
            return Err(-28); // ENOSPC
        }
        let (maxmsg, msgsize) = match attr {
            Some(a) => (a.maxmsg, a.msgsize),
            None => (DEFAULT_MAXMSG, DEFAULT_MSGSIZE),
        };
        let mut mq = Mqueue::new(maxmsg, msgsize)?;
        mq.owner_uid = euid;
        mq.mode = mode & 0o777;
        let rc = Rc::try_new(RefCell::new(mq)).map_err(|_| -12i64)?;
        let mut key = Vec::new();
        key.try_reserve_exact(name.len()).map_err(|_| -12i64)?;
        key.extend_from_slice(name);
        self.entries.try_reserve(1).map_err(|_| -12i64)?;
        self.entries.push((key, rc.clone()));
        Ok(rc)
    }

    pub fn unlink(&mut self, raw_name: &[u8]) -> Result<(), i64> {
        self.unlink_with_uid(raw_name, 0)
    }

    pub fn unlink_with_uid(&mut self, raw_name: &[u8], euid: u32) -> Result<(), i64> {
        let name = validate_name(raw_name)?;
        let pos = self
            .entries
            .iter()
            .position(|(n, _)| n.as_slice() == name)
            .ok_or(-2i64)?;
        if euid != 0 && self.entries[pos].1.borrow().owner_uid != euid {
            return Err(-13); // EACCES
        }
        self.entries.swap_remove(pos);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_order_and_unlink_semantics() {
        let mut table = MqueueTable::default();
        assert_eq!(table.open(b"/bad/name", 0x40, None).err(), Some(-22));
        assert_eq!(table.open(b"/missing", 0, None).err(), Some(-2));
        let q = table
            .open(
                b"/q1",
                0x40 | 0x80,
                Some(MqAttr {
                    flags: 0,
                    maxmsg: 3,
                    msgsize: 16,
                    curmsgs: 0,
                }),
            )
            .unwrap();
        assert_eq!(table.open(b"/q1", 0x40 | 0x80, None).err(), Some(-17));
        q.borrow_mut().send(b"low", 1).unwrap();
        q.borrow_mut().send(b"high1", 10).unwrap();
        q.borrow_mut().send(b"high2", 10).unwrap();
        assert_eq!(q.borrow_mut().send(b"full", 5).err(), Some(-11));
        assert_eq!(q.borrow_mut().receive(8).err(), Some(-90));
        let m1 = q.borrow_mut().receive(16).unwrap();
        assert_eq!((m1.prio, m1.data.as_slice()), (10, b"high1".as_slice()));
        let m2 = q.borrow_mut().receive(16).unwrap();
        assert_eq!((m2.prio, m2.data.as_slice()), (10, b"high2".as_slice()));
        let m3 = q.borrow_mut().receive(16).unwrap();
        assert_eq!((m3.prio, m3.data.as_slice()), (1, b"low".as_slice()));
        table.unlink(b"/q1").unwrap();
        assert_eq!(table.unlink(b"/q1").err(), Some(-2));
    }
}
