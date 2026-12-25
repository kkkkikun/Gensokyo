//! Per-task Linux thread-exit registrations, independent of scheduling.
//!
//! Memory is frozen and private on the sole hart during cleanup, so checked
//! user copies implement the owner comparison/update without a racing CAS.
//! Shared mm/PI wait queues need their own synchronization before enabling
//! CLONE_VM or shared mappings. No user address becomes a kernel reference.

pub const ROBUST_HEAD_BYTES: usize = 24;
pub const ROBUST_LIMIT: usize = 2048;
pub const WAITERS: u32 = 0x8000_0000;
pub const OWNER_DIED: u32 = 0x4000_0000;
pub const TID_MASK: u32 = 0x3fff_ffff;

pub trait UserMemory {
    fn read_u64(&self, address: usize) -> Option<u64>;
    fn read_u32(&self, address: usize) -> Option<u32>;
    fn write_u32(&mut self, address: usize, value: u32) -> bool;
}

impl UserMemory for crate::mm::user::UserAddressSpace<'_, '_> {
    fn read_u64(&self, address: usize) -> Option<u64> {
        let mut b = [0; 8];
        self.copy_from_user(address, &mut b).ok()?;
        Some(u64::from_le_bytes(b))
    }
    fn read_u32(&self, address: usize) -> Option<u32> {
        let mut b = [0; 4];
        self.copy_from_user(address, &mut b).ok()?;
        Some(u32::from_le_bytes(b))
    }
    fn write_u32(&mut self, address: usize, value: u32) -> bool {
        self.copy_to_user(address, &value.to_le_bytes()).is_ok()
    }
}

#[derive(Debug, Default)]
pub struct ThreadState {
    clear_tid: usize,
    robust_head: usize,
}
#[derive(Debug, Default, Clone, Copy)]
pub struct Cleanup {
    pub visited: usize,
    pub owner_died: usize,
    /// Wake requests only. The supported private single-thread mm has no
    /// futex waiters; this count never claims anyone was actually woken.
    pub wake_requests: usize,
    pub faults: usize,
    pub limit_hit: bool,
    pub clear_tid_written: bool,
    pub pi_entries: usize,
}

impl ThreadState {
    pub const fn new() -> Self {
        Self {
            clear_tid: 0,
            robust_head: 0,
        }
    }
    pub fn set_tid_address(&mut self, address: usize) {
        self.clear_tid = address;
    }
    pub fn set_robust_list(&mut self, address: usize, length: usize) -> bool {
        if length != ROBUST_HEAD_BYTES {
            return false;
        }
        self.robust_head = address;
        true
    }
    pub fn robust_head(&self) -> usize {
        self.robust_head
    }
    #[inline(always)]
    pub fn clear_tid(&self) -> usize {
        self.clear_tid
    }
    /// Revoke both registrations before walking. Errors are best-effort user
    /// cleanup, never a reason to retain the dead task or panic. Linux clears
    /// child_tid only with mm_users>1; production currently always passes false.
    /// A shared-mm caller must implement the reported wake requests before it
    /// can claim shared futex/thread support. This helper owns no wait queues.
    pub fn cleanup(&mut self, memory: &mut impl UserMemory, tid: u32, shared_mm: bool) -> Cleanup {
        self.cleanup_with_wake(memory, tid, shared_mm, |_| {})
    }

    /// Walk robust futexes and clear `child_tid` (when `shared_mm == true`),
    /// emitting each user address whose waiters must be woken.
    pub fn cleanup_with_wake(
        &mut self,
        memory: &mut impl UserMemory,
        tid: u32,
        shared_mm: bool,
        mut wake: impl FnMut(usize),
    ) -> Cleanup {
        let head = core::mem::take(&mut self.robust_head);
        let clear = core::mem::take(&mut self.clear_tid);
        let mut report = Cleanup::default();
        if head != 0 {
            walk(memory, head, tid, &mut report, &mut wake);
        }
        if shared_mm && clear != 0 {
            report.clear_tid_written = memory.write_u32(clear, 0);
            if report.clear_tid_written {
                report.wake_requests += 1;
                wake(clear);
            } else {
                report.faults += 1;
            }
        }
        report
    }
}

struct Walk<'a, M, W> {
    memory: &'a mut M,
    offset: i64,
    tid: u32,
    report: &'a mut Cleanup,
    wake: &'a mut W,
}

impl<M: UserMemory, W: FnMut(usize)> Walk<'_, M, W> {
    fn death(&mut self, entry: usize, pi: bool, pending: bool) -> bool {
        if pi {
            self.report.pi_entries += 1;
        }
        let Some(address) = entry.checked_add_signed(self.offset as isize) else {
            self.report.faults += 1;
            return false;
        };
        if address & 3 != 0 {
            self.report.faults += 1;
            return false;
        }
        let Some(value) = self.memory.read_u32(address) else {
            self.report.faults += 1;
            return false;
        };
        let owner = value & TID_MASK;
        if pending && !pi && owner == 0 {
            self.report.wake_requests += 1;
            (self.wake)(address);
            return true;
        }
        if owner != self.tid {
            return true;
        }
        if !self
            .memory
            .write_u32(address, (value & WAITERS) | OWNER_DIED)
        {
            self.report.faults += 1;
            return false;
        }
        self.report.owner_died += 1;
        if !pi && value & WAITERS != 0 {
            self.report.wake_requests += 1;
            (self.wake)(address);
        }
        true
    }
}

fn walk(
    memory: &mut impl UserMemory,
    head: usize,
    tid: u32,
    report: &mut Cleanup,
    wake: &mut impl FnMut(usize),
) {
    let Some(next) = memory.read_u64(head) else {
        report.faults += 1;
        return;
    };
    let Some(offset) = head.checked_add(8).and_then(|p| memory.read_u64(p)) else {
        report.faults += 1;
        return;
    };
    let Some(pending) = head.checked_add(16).and_then(|p| memory.read_u64(p)) else {
        report.faults += 1;
        return;
    };
    let mut entry = next as usize & !1;
    let mut pi = next & 1 != 0;
    let pending_address = pending as usize & !1;
    let mut remaining = ROBUST_LIMIT;
    let mut ctx = Walk {
        memory,
        offset: offset as i64,
        tid,
        report,
        wake,
    };
    while entry != head {
        let following = ctx.memory.read_u64(entry);
        ctx.report.visited += 1;
        if entry != pending_address && !ctx.death(entry, pi, false) {
            return;
        }
        let Some(following) = following else {
            ctx.report.faults += 1;
            return;
        };
        entry = following as usize & !1;
        pi = following & 1 != 0;
        remaining -= 1;
        if remaining == 0 {
            ctx.report.limit_hit = true;
            break;
        }
    }
    if pending_address != 0 {
        ctx.death(pending_address, pending & 1 != 0, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Memory {
        bytes: [u8; 512],
        readonly: bool,
    }
    impl Memory {
        fn new() -> Self {
            Self {
                bytes: [0; 512],
                readonly: false,
            }
        }
        fn word(&mut self, p: usize, v: u64) {
            self.bytes[p..p + 8].copy_from_slice(&v.to_le_bytes());
        }
        fn int(&mut self, p: usize, v: u32) {
            self.bytes[p..p + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    impl UserMemory for Memory {
        fn read_u64(&self, p: usize) -> Option<u64> {
            Some(u64::from_le_bytes(
                self.bytes.get(p..p.checked_add(8)?)?.try_into().ok()?,
            ))
        }
        fn read_u32(&self, p: usize) -> Option<u32> {
            Some(u32::from_le_bytes(
                self.bytes.get(p..p.checked_add(4)?)?.try_into().ok()?,
            ))
        }
        fn write_u32(&mut self, p: usize, v: u32) -> bool {
            if self.readonly {
                return false;
            }
            let Some(end) = p.checked_add(4) else {
                return false;
            };
            let Some(out) = self.bytes.get_mut(p..end) else {
                return false;
            };
            out.copy_from_slice(&v.to_le_bytes());
            true
        }
    }
    #[test]
    fn real_owner_pending_and_private_clear_tid_rules() {
        let mut m = Memory::new();
        let mut s = ThreadState::new();
        let head = 32;
        let first = 128;
        let pending = 192;
        m.word(head, first as u64);
        m.word(head + 8, (-8i64) as u64);
        m.word(head + 16, pending as u64);
        m.word(first, pending as u64);
        m.word(pending, head as u64);
        m.int(first - 8, 17 | WAITERS);
        m.int(pending - 8, 17);
        m.int(256, 99);
        assert!(s.set_robust_list(head, 24));
        s.set_tid_address(256);
        let r = s.cleanup(&mut m, 17, false);
        assert_eq!(
            (r.visited, r.owner_died, r.faults, r.wake_requests),
            (2, 2, 0, 1)
        );
        assert_eq!(m.read_u32(first - 8), Some(WAITERS | OWNER_DIED));
        assert_eq!(m.read_u32(pending - 8), Some(OWNER_DIED));
        assert_eq!(m.read_u32(256), Some(99));
        assert!(!r.clear_tid_written);
        assert_eq!(s.robust_head(), 0);
        assert_eq!(s.cleanup(&mut m, 17, false).visited, 0);
    }
    #[test]
    fn wrong_owner_and_pending_unlocked_are_not_corrupted() {
        let mut m = Memory::new();
        let mut s = ThreadState::new();
        m.word(32, 128);
        m.word(40, 8);
        m.word(48, 192);
        m.word(128, 32);
        m.int(136, 8);
        m.int(200, WAITERS);
        s.set_robust_list(32, 24);
        let r = s.cleanup(&mut m, 7, false);
        assert_eq!(r.owner_died, 0);
        assert_eq!(r.wake_requests, 1);
        assert_eq!(m.read_u32(136), Some(8));
        assert_eq!(m.read_u32(200), Some(WAITERS));
    }
    #[test]
    fn bad_length_faults_overflow_and_cycle_are_bounded() {
        let mut m = Memory::new();
        let mut s = ThreadState::new();
        assert!(s.set_robust_list(32, 24));
        assert!(!s.set_robust_list(64, 23));
        assert_eq!(s.robust_head(), 32);
        m.word(32, 128);
        m.word(40, 8);
        m.word(128, 128);
        m.int(136, 1);
        let r = s.cleanup(&mut m, 1, false);
        assert_eq!(r.visited, ROBUST_LIMIT);
        assert!(r.limit_hit);
        s.set_robust_list(usize::MAX, 24);
        assert_eq!(s.cleanup(&mut m, 1, false).faults, 1);
        s.set_robust_list(32, 24);
        m.word(40, (-129i64) as u64);
        assert_eq!(s.cleanup(&mut m, 1, false).faults, 1);
        s.set_robust_list(32, 24);
        m.word(40, 8);
        m.int(136, 1);
        m.readonly = true;
        assert_eq!(s.cleanup(&mut m, 1, false).faults, 1);
    }
    #[test]
    fn shared_clear_is_only_a_simulated_memory_write_not_a_wake_claim() {
        let mut m = Memory::new();
        let mut s = ThreadState::new();
        m.int(128, 9);
        s.set_tid_address(128);
        let r = s.cleanup(&mut m, 1, true);
        assert!(r.clear_tid_written);
        assert_eq!(r.wake_requests, 1);
        assert_eq!(m.read_u32(128), Some(0));
    }

    #[test]
    fn shared_cleanup_reports_robust_and_clear_tid_wake_addresses() {
        let mut m = Memory::new();
        let mut s = ThreadState::new();
        m.word(32, 128);
        m.word(40, 8);
        m.word(128, 32);
        m.int(136, 7 | WAITERS);
        m.int(200, 7);
        assert!(s.set_robust_list(32, 24));
        s.set_tid_address(200);
        let mut wakes = [0usize; 4];
        let mut count = 0usize;
        let r = s.cleanup_with_wake(&mut m, 7, true, |addr| {
            wakes[count] = addr;
            count += 1;
        });
        assert_eq!((r.owner_died, r.wake_requests, count), (1, 2, 2));
        assert_eq!(&wakes[..2], &[136, 200]);
        assert_eq!(m.read_u32(200), Some(0));
    }
}
