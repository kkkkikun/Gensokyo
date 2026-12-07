//! Family-scoped POSIX (`F_GETLK`/`F_SETLK`/`F_SETLKW`) and OFD
//! (`F_OFD_GETLK`/`F_OFD_SETLK`/`F_OFD_SETLKW`) advisory byte-range record locks.
//!
//! Layout follows Linux v6.12 LP64 `struct flock` (32 bytes, shared by RV64 and
//! LA64): `{ i16 l_type; i16 l_whence; i32 _pad; i64 l_start; i64 l_len; i32 l_pid; i32 _pad2 }`.

use alloc::vec::Vec;

pub const F_RDLCK: i16 = 0;
pub const F_WRLCK: i16 = 1;
pub const F_UNLCK: i16 = 2;

pub const F_GETLK: i32 = 5;
pub const F_SETLK: i32 = 6;
pub const F_SETLKW: i32 = 7;
pub const F_OFD_GETLK: i32 = 36;
pub const F_OFD_SETLK: i32 = 37;
pub const F_OFD_SETLKW: i32 = 38;

pub const FLOCK_SIZE: usize = 32;
const MAX_LOCKS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockKind {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockOwner {
    PosixPid(u32),
    Ofd(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LockEntry {
    dev: u64,
    ino: u64,
    owner: LockOwner,
    kind: LockKind,
    /// Inclusive byte start.
    start: u64,
    /// Inclusive byte end (`u64::MAX` means to EOF).
    end: u64,
}

impl LockEntry {
    fn overlaps(&self, start: u64, end: u64) -> bool {
        self.start <= end && start <= self.end
    }

    fn conflicts(&self, owner: LockOwner, kind: LockKind, start: u64, end: u64) -> bool {
        self.owner != owner
            && self.overlaps(start, end)
            && (kind == LockKind::Write || self.kind == LockKind::Write)
    }
}

/// Decoded `struct flock` request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlockSpec {
    pub l_type: i16,
    pub l_whence: i16,
    pub l_start: i64,
    pub l_len: i64,
    pub l_pid: i32,
}

impl FlockSpec {
    pub fn from_bytes(raw: &[u8; FLOCK_SIZE]) -> Self {
        Self {
            l_type: i16::from_le_bytes(raw[0..2].try_into().unwrap()),
            l_whence: i16::from_le_bytes(raw[2..4].try_into().unwrap()),
            l_start: i64::from_le_bytes(raw[8..16].try_into().unwrap()),
            l_len: i64::from_le_bytes(raw[16..24].try_into().unwrap()),
            l_pid: i32::from_le_bytes(raw[24..28].try_into().unwrap()),
        }
    }

    pub fn to_bytes(self) -> [u8; FLOCK_SIZE] {
        let mut out = [0u8; FLOCK_SIZE];
        out[0..2].copy_from_slice(&self.l_type.to_le_bytes());
        out[2..4].copy_from_slice(&self.l_whence.to_le_bytes());
        out[8..16].copy_from_slice(&self.l_start.to_le_bytes());
        out[16..24].copy_from_slice(&self.l_len.to_le_bytes());
        out[24..28].copy_from_slice(&self.l_pid.to_le_bytes());
        out
    }

    /// Resolve `(l_whence, l_start, l_len)` into inclusive `[start, end]`.
    pub fn resolve_range(self, cur_offset: u64, file_size: u64) -> Result<(u64, u64), i64> {
        let base: i128 = match self.l_whence {
            0 => 0,
            1 => i128::from(cur_offset),
            2 => i128::from(file_size),
            _ => return Err(-22),
        };
        let origin = base + i128::from(self.l_start);
        if self.l_len == 0 {
            if origin < 0 {
                return Err(-22);
            }
            let start = u64::try_from(origin).map_err(|_| -75i64)?;
            Ok((start, u64::MAX))
        } else if self.l_len > 0 {
            if origin < 0 {
                return Err(-22);
            }
            let end_i = origin + i128::from(self.l_len) - 1;
            if end_i > i128::from(i64::MAX) {
                return Err(-75); // EOVERFLOW
            }
            Ok((origin as u64, end_i as u64))
        } else {
            // Negative l_len: [origin + l_len, origin - 1]
            let start_i = origin + i128::from(self.l_len);
            let end_i = origin - 1;
            if start_i < 0 || end_i < 0 {
                return Err(-22);
            }
            if end_i > i128::from(i64::MAX) {
                return Err(-75);
            }
            Ok((start_i as u64, end_i as u64))
        }
    }
}

#[derive(Default)]
pub struct LockTable {
    locks: Vec<LockEntry>,
}

impl LockTable {
    pub fn new() -> Self {
        Self { locks: Vec::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.locks.is_empty()
    }

    /// Query first conflicting lock. Returns `Some(FlockSpec)` on conflict, `None` if free.
    pub fn getlk(
        &self,
        dev: u64,
        ino: u64,
        owner: LockOwner,
        kind: LockKind,
        start: u64,
        end: u64,
    ) -> Option<FlockSpec> {
        let entry = self
            .locks
            .iter()
            .find(|l| l.dev == dev && l.ino == ino && l.conflicts(owner, kind, start, end))?;
        let l_len = if entry.end == u64::MAX {
            0
        } else {
            (entry.end - entry.start + 1) as i64
        };
        let l_pid = match entry.owner {
            LockOwner::PosixPid(pid) => pid as i32,
            LockOwner::Ofd(_) => -1,
        };
        Some(FlockSpec {
            l_type: match entry.kind {
                LockKind::Read => F_RDLCK,
                LockKind::Write => F_WRLCK,
            },
            l_whence: 0,
            l_start: entry.start as i64,
            l_len,
            l_pid,
        })
    }

    /// Apply `F_RDLCK`, `F_WRLCK`, or `F_UNLCK`. Returns `Err(-11)` (`EAGAIN`) if blocked.
    pub fn setlk(
        &mut self,
        dev: u64,
        ino: u64,
        owner: LockOwner,
        l_type: i16,
        start: u64,
        end: u64,
    ) -> Result<(), i64> {
        let new_kind = match l_type {
            F_RDLCK => Some(LockKind::Read),
            F_WRLCK => Some(LockKind::Write),
            F_UNLCK => None,
            _ => return Err(-22),
        };
        if let Some(kind) = new_kind {
            if self
                .locks
                .iter()
                .any(|l| l.dev == dev && l.ino == ino && l.conflicts(owner, kind, start, end))
            {
                return Err(-11); // EAGAIN
            }
        }
        // Carve out [start, end] from existing locks of the same owner on (dev, ino).
        let mut next = Vec::new();
        next.try_reserve(self.locks.len() + 2).map_err(|_| -12i64)?;
        for entry in &self.locks {
            if entry.dev != dev
                || entry.ino != ino
                || entry.owner != owner
                || !entry.overlaps(start, end)
            {
                next.push(*entry);
                continue;
            }
            if entry.start < start {
                next.push(LockEntry {
                    end: start - 1,
                    ..*entry
                });
            }
            if entry.end > end {
                next.push(LockEntry {
                    start: end + 1,
                    ..*entry
                });
            }
        }
        if let Some(kind) = new_kind {
            if next.len() >= MAX_LOCKS {
                return Err(-37); // ENOLCK
            }
            next.push(LockEntry {
                dev,
                ino,
                owner,
                kind,
                start,
                end,
            });
        }
        // Coalesce adjacent same-owner, same-kind locks on (dev, ino).
        next.sort_by_key(|l| (l.dev, l.ino, l.start));
        let mut merged: Vec<LockEntry> = Vec::new();
        merged.try_reserve(next.len()).map_err(|_| -12i64)?;
        for entry in next {
            if let Some(last) = merged.last_mut() {
                if last.dev == entry.dev
                    && last.ino == entry.ino
                    && last.owner == entry.owner
                    && last.kind == entry.kind
                    && last.end != u64::MAX
                    && last.end + 1 >= entry.start
                {
                    last.end = last.end.max(entry.end);
                    continue;
                }
            }
            merged.push(entry);
        }
        self.locks = merged;
        Ok(())
    }

    pub fn release_pid(&mut self, pid: u32) {
        self.locks.retain(|l| l.owner != LockOwner::PosixPid(pid));
    }

    pub fn release_pid_inode(&mut self, pid: u32, dev: u64, ino: u64) {
        self.locks
            .retain(|l| !(l.owner == LockOwner::PosixPid(pid) && l.dev == dev && l.ino == ino));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_record_locks_split_merge_and_conflict() {
        let mut t = LockTable::new();
        let p1 = LockOwner::PosixPid(10);
        let p2 = LockOwner::PosixPid(20);
        assert_eq!(t.setlk(1, 5, p1, F_WRLCK, 0, 99), Ok(()));
        assert_eq!(t.setlk(1, 5, p2, F_RDLCK, 50, 60), Err(-11));
        let hit = t.getlk(1, 5, p2, LockKind::Read, 50, 60).unwrap();
        assert_eq!(
            (hit.l_type, hit.l_start, hit.l_len, hit.l_pid),
            (F_WRLCK, 0, 100, 10)
        );
        // Punch a hole [20, 79]
        assert_eq!(t.setlk(1, 5, p1, F_UNLCK, 20, 79), Ok(()));
        assert!(t.getlk(1, 5, p2, LockKind::Write, 20, 79).is_none());
        assert_eq!(t.setlk(1, 5, p2, F_WRLCK, 20, 79), Ok(()));
        // Release p1
        t.release_pid(10);
        assert!(t.getlk(1, 5, p2, LockKind::Write, 0, 19).is_none());
    }
}
