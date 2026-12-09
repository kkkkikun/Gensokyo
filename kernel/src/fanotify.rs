//! Bounded family-scoped Linux `fanotify` subsystem (`fanotify_init`,
//! `fanotify_mark`, `read`, `poll`).
//!
//! All instances register weak handles with a family-shared `FanotifyHub`
//! behind `Rc<RefCell<_>>` on the sole-hart SIE=0 kernel boundary. Event
//! serialization follows Linux `struct fanotify_event_metadata` (24 bytes,
//! version 3).

use alloc::{
    collections::VecDeque,
    rc::{Rc, Weak},
    vec::Vec,
};
use core::cell::RefCell;

pub const FAN_ACCESS: u64 = 0x0000_0001;
pub const FAN_MODIFY: u64 = 0x0000_0002;
pub const FAN_ATTRIB: u64 = 0x0000_0004;
pub const FAN_CLOSE_WRITE: u64 = 0x0000_0008;
pub const FAN_CLOSE_NOWRITE: u64 = 0x0000_0010;
pub const FAN_OPEN: u64 = 0x0000_0020;
pub const FAN_MOVED_FROM: u64 = 0x0000_0040;
pub const FAN_MOVED_TO: u64 = 0x0000_0080;
pub const FAN_CREATE: u64 = 0x0000_0100;
pub const FAN_DELETE: u64 = 0x0000_0200;
pub const FAN_DELETE_SELF: u64 = 0x0000_0400;
pub const FAN_MOVE_SELF: u64 = 0x0000_0800;
pub const FAN_OPEN_EXEC: u64 = 0x0000_1000;
pub const FAN_Q_OVERFLOW: u64 = 0x0000_4000;
pub const FAN_EVENT_ON_CHILD: u64 = 0x0800_0000;
pub const FAN_RENAME: u64 = 0x1000_0000;
pub const FAN_ONDIR: u64 = 0x4000_0000;

pub const FAN_CLOEXEC: u32 = 0x0000_0001;
pub const FAN_NONBLOCK: u32 = 0x0000_0002;
pub const FAN_CLASS_NOTIF: u32 = 0x0000_0000;
pub const FAN_CLASS_CONTENT: u32 = 0x0000_0004;
pub const FAN_CLASS_PRE_CONTENT: u32 = 0x0000_0008;
pub const FAN_UNLIMITED_QUEUE: u32 = 0x0000_0010;
pub const FAN_UNLIMITED_MARKS: u32 = 0x0000_0020;
pub const FAN_REPORT_PIDFD: u32 = 0x0000_0080;
pub const FAN_REPORT_TID: u32 = 0x0000_0100;
pub const FAN_REPORT_FID: u32 = 0x0000_0200;
pub const FAN_REPORT_DIR_FID: u32 = 0x0000_0400;
pub const FAN_REPORT_NAME: u32 = 0x0000_0800;
pub const FAN_REPORT_TARGET_FID: u32 = 0x0000_1000;

pub const FAN_MARK_ADD: u32 = 0x0000_0001;
pub const FAN_MARK_REMOVE: u32 = 0x0000_0002;
pub const FAN_MARK_DONT_FOLLOW: u32 = 0x0000_0004;
pub const FAN_MARK_ONLYDIR: u32 = 0x0000_0008;
pub const FAN_MARK_MOUNT: u32 = 0x0000_0010;
pub const FAN_MARK_IGNORED_MASK: u32 = 0x0000_0020;
pub const FAN_MARK_IGNORED_SURV_MODIFY: u32 = 0x0000_0040;
pub const FAN_MARK_FLUSH: u32 = 0x0000_0080;
pub const FAN_MARK_FILESYSTEM: u32 = 0x0000_0100;
pub const FAN_MARK_IGNORE: u32 = 0x0000_0400;

pub const FANOTIFY_METADATA_VERSION: u8 = 3;
pub const FAN_EVENT_METADATA_LEN: usize = 24;
pub const FAN_NOFD: i32 = -1;

const MAX_MARKS: usize = 128;
const MAX_EVENTS: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MarkScope {
    Inode { dev: u64, ino: u64 },
    Mount { dev: u64 },
    Filesystem { dev: u64 },
}

#[derive(Clone, Copy)]
struct Mark {
    scope: MarkScope,
    mask: u64,
    ignored_mask: u64,
    surv_modify: bool,
}

#[derive(Clone)]
pub struct PendingEvent {
    pub dev: u64,
    pub ino: u64,
    pub mask: u64,
    pub pid: i32,
    pub path: Vec<u8>,
}

pub struct FanotifyInstance {
    pub init_flags: u32,
    pub event_f_flags: u32,
    marks: Vec<Mark>,
    events: VecDeque<PendingEvent>,
}

impl FanotifyInstance {
    pub fn new(init_flags: u32, event_f_flags: u32) -> Self {
        Self {
            init_flags,
            event_f_flags,
            marks: Vec::new(),
            events: VecDeque::new(),
        }
    }

    pub fn mark(
        &mut self,
        flags: u32,
        mask: u64,
        scope: MarkScope,
        is_dir: bool,
    ) -> Result<(), i64> {
        let action = flags & (FAN_MARK_ADD | FAN_MARK_REMOVE | FAN_MARK_FLUSH);
        if action.count_ones() != 1 {
            return Err(-22);
        }
        if action == FAN_MARK_FLUSH {
            match scope {
                MarkScope::Mount { .. } => {
                    self.marks
                        .retain(|m| !matches!(m.scope, MarkScope::Mount { .. }));
                }
                MarkScope::Filesystem { .. } => {
                    self.marks
                        .retain(|m| !matches!(m.scope, MarkScope::Filesystem { .. }));
                }
                MarkScope::Inode { .. } => {
                    self.marks
                        .retain(|m| !matches!(m.scope, MarkScope::Inode { .. }));
                }
            }
            return Ok(());
        }
        let is_ignore = (flags & (FAN_MARK_IGNORED_MASK | FAN_MARK_IGNORE)) != 0;
        let is_new_ignore = (flags & FAN_MARK_IGNORE) != 0;
        let surv_modify = (flags & FAN_MARK_IGNORED_SURV_MODIFY) != 0;
        const INODE_FID_EVENTS: u64 = FAN_ATTRIB
            | FAN_CREATE
            | FAN_DELETE
            | FAN_DELETE_SELF
            | FAN_MOVED_FROM
            | FAN_MOVED_TO
            | FAN_MOVE_SELF
            | FAN_RENAME;
        const DIR_ONLY_EVENTS: u64 = FAN_CREATE
            | FAN_DELETE
            | FAN_MOVED_FROM
            | FAN_MOVED_TO
            | FAN_RENAME
            | FAN_ONDIR
            | FAN_EVENT_ON_CHILD;
        if action == FAN_MARK_ADD {
            if (mask & FAN_RENAME != 0)
                && (self.init_flags & (FAN_REPORT_DIR_FID | FAN_REPORT_NAME)
                    != (FAN_REPORT_DIR_FID | FAN_REPORT_NAME))
            {
                return Err(-22);
            }
            if !is_ignore
                && (mask & INODE_FID_EVENTS != 0)
                && (self.init_flags & (FAN_REPORT_FID | FAN_REPORT_DIR_FID) == 0)
            {
                return Err(-22);
            }
            if matches!(scope, MarkScope::Mount { .. }) && (mask & INODE_FID_EVENTS != 0) {
                return Err(-22);
            }
            if is_new_ignore && !surv_modify {
                if matches!(
                    scope,
                    MarkScope::Mount { .. } | MarkScope::Filesystem { .. }
                ) {
                    return Err(-22);
                }
                if is_dir {
                    return Err(-21);
                }
            }
            if matches!(scope, MarkScope::Inode { .. }) && !is_dir && (mask & DIR_ONLY_EVENTS != 0)
            {
                return Err(-20);
            }
        }
        if action == FAN_MARK_ADD {
            if let Some(existing) = self.marks.iter_mut().find(|m| m.scope == scope) {
                if is_ignore {
                    existing.ignored_mask |= mask;
                    if surv_modify {
                        existing.surv_modify = true;
                    }
                } else {
                    existing.mask |= mask;
                    if surv_modify {
                        existing.surv_modify = true;
                    }
                }
                return Ok(());
            }
            if self.marks.len() >= MAX_MARKS {
                return Err(-28);
            }
            self.marks.push(Mark {
                scope,
                mask: if is_ignore { 0 } else { mask },
                ignored_mask: if is_ignore { mask } else { 0 },
                surv_modify,
            });
            return Ok(());
        }
        // FAN_MARK_REMOVE
        if let Some(pos) = self.marks.iter().position(|m| m.scope == scope) {
            if is_ignore {
                self.marks[pos].ignored_mask &= !mask;
            } else {
                self.marks[pos].mask &= !mask;
            }
            if self.marks[pos].mask == 0 && self.marks[pos].ignored_mask == 0 {
                self.marks.swap_remove(pos);
            }
            Ok(())
        } else {
            Err(-2)
        }
    }

    pub fn has_marks(&self) -> bool {
        !self.marks.is_empty()
    }

    pub fn has_events(&self) -> bool {
        !self.events.is_empty()
    }

    pub fn poll_events(&self) -> u16 {
        if self.events.is_empty() {
            0
        } else {
            0x0001 | 0x0040 // POLLIN | POLLRDNORM
        }
    }

    pub fn pop_event(&mut self) -> Option<PendingEvent> {
        self.events.pop_front()
    }

    pub fn push_front(&mut self, ev: PendingEvent) {
        self.events.push_front(ev);
    }

    fn deliver(&mut self, dev: u64, ino: u64, is_dir: bool, mask: u64, pid: i32, path: &[u8]) {
        if self.marks.is_empty() || mask == 0 {
            return;
        }
        let mut matched_mask = 0u64;
        let mut ignored_mask = 0u64;
        let is_modify = (mask & FAN_MODIFY) != 0;
        for m in &mut self.marks {
            let hit = match m.scope {
                MarkScope::Inode { dev: md, ino: mi } => md == dev && mi == ino,
                MarkScope::Mount { dev: md } | MarkScope::Filesystem { dev: md } => md == dev,
            };
            if !hit {
                continue;
            }
            if is_dir && (m.mask & FAN_ONDIR) == 0 && (m.ignored_mask & FAN_ONDIR) == 0 {
                // Non-ONDIR marks ignore directory events in Linux fanotify.
                continue;
            }
            matched_mask |= m.mask;
            ignored_mask |= m.ignored_mask;
            if is_modify && !m.surv_modify {
                m.ignored_mask = 0;
            }
        }
        let effective = (mask & matched_mask) & !ignored_mask;
        if effective == 0 {
            return;
        }
        // Coalesce consecutive events on the same inode and pid.
        if let Some(last) = self.events.back_mut() {
            if last.dev == dev && last.ino == ino && last.pid == pid {
                last.mask |= effective;
                return;
            }
        }
        if self.events.len() >= MAX_EVENTS {
            return;
        }
        self.events.push_back(PendingEvent {
            dev,
            ino,
            mask: effective,
            pid,
            path: path.to_vec(),
        });
    }
}

pub fn encode_metadata(mask: u64, fd: i32, pid: i32) -> [u8; FAN_EVENT_METADATA_LEN] {
    let mut out = [0u8; FAN_EVENT_METADATA_LEN];
    out[0..4].copy_from_slice(&(FAN_EVENT_METADATA_LEN as u32).to_le_bytes());
    out[4] = FANOTIFY_METADATA_VERSION;
    out[5] = 0;
    out[6..8].copy_from_slice(&(FAN_EVENT_METADATA_LEN as u16).to_le_bytes());
    out[8..16].copy_from_slice(&mask.to_le_bytes());
    out[16..20].copy_from_slice(&fd.to_le_bytes());
    out[20..24].copy_from_slice(&pid.to_le_bytes());
    out
}

#[derive(Default)]
pub struct FanotifyHub {
    instances: Vec<Weak<RefCell<FanotifyInstance>>>,
}

impl FanotifyHub {
    pub fn register(&mut self, inst: &Rc<RefCell<FanotifyInstance>>) {
        self.instances.retain(|w| w.strong_count() > 0);
        if self.instances.len() < 32 {
            self.instances.push(Rc::downgrade(inst));
        }
    }

    pub fn has_marks(&self) -> bool {
        self.instances
            .iter()
            .filter_map(Weak::upgrade)
            .any(|i| i.borrow().has_marks())
    }

    pub fn notify(&mut self, dev: u64, ino: u64, is_dir: bool, mask: u64, pid: i32, path: &[u8]) {
        self.instances.retain(|w| w.strong_count() > 0);
        for weak in &self.instances {
            if let Some(inst) = weak.upgrade() {
                inst.borrow_mut().deliver(dev, ino, is_dir, mask, pid, path);
            }
        }
    }
}
