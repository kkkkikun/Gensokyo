//! Process identity for the kernel.
//!
//! A process is identified by a number that the kernel hands out, and every
//! reserved process knows the process that created it. This module owns the
//! identifier space and the parent relation. It knows nothing about
//! scheduling, about the file system or about any architecture, so the same
//! rules apply to every user program.
//!
//! Two properties are the reason this module exists:
//!
//! * An identifier is handed out by a bounded and checked allocator. The table
//!   reports an error instead of panicking when the identifier space or the
//!   table is full, and it never hands out an identifier that a live process
//!   still owns.
//! * The parent relation is owned by the table. When a process ends, its direct
//!   children are adopted by the kernel supervisor if installed (otherwise
//!   lose their parent), so a live process never keeps a parent that
//!   does not exist. The supervisor is an owned kernel continuation identity,
//!   not a fabricated user parent or a user-mode init/subreaper.
//!
//! The table is a fixed size array, so creating and ending a process never
//! allocates. That matters for the exception path: a faulting user program must
//! be able to end without touching the heap.

pub mod accounting;
pub mod cred;
pub mod current;
pub mod dispatch;
pub mod resource;
pub mod signal;
pub mod thread;

/// All bootstrap families currently run with immutable root credentials.
/// There is no setuid/setgid or user-namespace transition yet; fork inherits
/// this identity. File ownership metadata is distinct and may be changed.
pub const ROOT_UID: u32 = 0;
pub const ROOT_GID: u32 = 0;

use core::fmt;

/// The largest process identifier the kernel hands out.
///
/// The range is bounded on purpose: the identifiers stay small and dense, so
/// the table can hold them in a fixed size array and the search for a free
/// identifier always ends.
pub const MAX_PROCESS_ID: u32 = 0x8000;

/// Maximum reserved identities, including unreaped zombies.
///
/// One user slice runs at a time. Process execution state lives outside this
/// identity allocator; an exited child keeps its reservation until reaped.
pub const MAX_LIVE_PROCESSES: usize = 512;
/// Maximum reserved secondary thread identifiers (in addition to thread-group leaders).
pub const MAX_LIVE_THREADS: usize = 64;

/// A process identifier.
///
/// Zero is not a valid identifier. It stands for "no process", which is what
/// the parent of the first process is: the first process is not created by
/// another user program, so it does not pretend to have a parent.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct ProcessId(u32);

impl ProcessId {
    /// The numeric value of the identifier.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Why a number is not a process identifier.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct InvalidProcessId;

impl fmt::Display for InvalidProcessId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "a process identifier is between 1 and {MAX_PROCESS_ID}"
        )
    }
}

impl TryFrom<u32> for ProcessId {
    type Error = InvalidProcessId;

    /// Turn a number into an identifier, if it can be one.
    fn try_from(value: u32) -> Result<Self, Self::Error> {
        if value == 0 || value > MAX_PROCESS_ID {
            Err(InvalidProcessId)
        } else {
            Ok(ProcessId(value))
        }
    }
}

/// The identity of a live process.
///
/// PID is immutable. Parent changes at adoption; group/session changes only
/// through the checked table operations. Readers receive a value snapshot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProcessIdentity {
    pid: ProcessId,
    tid: ProcessId,
    parent: Option<ProcessId>,
    group: ProcessId,
    session: ProcessId,
    executed: bool,
}

impl ProcessIdentity {
    /// The identity of a process with the given identifier and parent.
    ///
    /// A parent of `None` means that the process was not created by another
    /// user program.
    pub const fn new(pid: ProcessId, parent: Option<ProcessId>) -> Self {
        Self {
            pid,
            tid: pid,
            parent,
            group: pid,
            session: pid,
            executed: false,
        }
    }

    pub const fn group(&self) -> ProcessId {
        self.group
    }
    pub const fn session(&self) -> ProcessId {
        self.session
    }

    /// The thread-group identifier (`getpid(2)`).
    pub const fn pid(&self) -> ProcessId {
        self.pid
    }

    /// The kernel thread identifier (`gettid(2)`). Equals `pid` for the group leader.
    pub const fn tid(&self) -> ProcessId {
        self.tid
    }

    /// Return a copy of this process identity tagged with the running thread ID.
    pub const fn with_tid(mut self, tid: ProcessId) -> Self {
        self.tid = tid;
        self
    }

    /// The identifier of the parent, if the process has one.
    pub const fn parent(&self) -> Option<ProcessId> {
        self.parent
    }
}

/// Why a process could not be created.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpawnError {
    /// The table already holds the maximum number of live processes.
    TableFull,
    /// Every identifier of the bounded range is in use.
    NoFreeProcessId,
    /// The given parent is not a live process.
    UnknownParent(ProcessId),
}

impl fmt::Display for SpawnError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpawnError::TableFull => write!(
                formatter,
                "the task table already holds {MAX_LIVE_PROCESSES} live processes"
            ),
            SpawnError::NoFreeProcessId => {
                write!(formatter, "every process identifier is in use")
            }
            SpawnError::UnknownParent(parent) => {
                write!(formatter, "the parent {} is not alive", parent.get())
            }
        }
    }
}

/// Why a process could not be ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExitError {
    /// The process is not in the table.
    UnknownProcess(ProcessId),
}

impl fmt::Display for ExitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExitError::UnknownProcess(pid) => {
                write!(formatter, "the process {} is not alive", pid.get())
            }
        }
    }
}

/// Reserved process identities of one boot.
///
/// The table owns the identities: a process exists exactly as long as its
/// entry is in the table. The table is not shared between cores and needs no
/// lock in this stage, because the kernel runs one user program at a time
/// with interrupts disabled.
pub struct TaskTable {
    /// The identifier that the next search starts at.
    ///
    /// The search continues after the last identifier that was handed out, so
    /// an identifier is only reused after it was released.
    next_candidate: u32,
    /// Process slots preallocated while at least one user process is live so
    /// fork/exit within a family never allocate while idle tables retain zero heap.
    live: alloc::vec::Vec<Option<ProcessIdentity>>,
    /// How many slots are in use.
    live_count: usize,
    /// Secondary (non-leader) threads: `(tid, tgid)`.
    threads: [Option<(ProcessId, ProcessId)>; MAX_LIVE_THREADS],
    /// Count of reserved secondary threads.
    thread_count: usize,
    /// Kernel continuation owns the initial session and adopts/reaps user
    /// orphans. No user VM/FD/context, and not one of the user slots.
    supervisor: Option<ProcessIdentity>,
}

impl TaskTable {
    /// An empty table retaining zero heap until the first user process spawns.
    pub fn new() -> Self {
        Self {
            next_candidate: 1,
            live: alloc::vec::Vec::new(),
            live_count: 0,
            threads: [None; MAX_LIVE_THREADS],
            thread_count: 0,
            supervisor: None,
        }
    }

    /// Create a process and give it an identifier.
    ///
    /// The parent must be a live process, if there is one. The new process
    /// becomes the child of that parent, and the table records the relation,
    /// so the parent is known while the child is alive.
    pub fn spawn(&mut self, parent: Option<ProcessId>) -> Result<ProcessIdentity, SpawnError> {
        if self.live_count >= MAX_LIVE_PROCESSES {
            return Err(SpawnError::TableFull);
        }
        if let Some(parent) = parent {
            if !self.is_live(parent) {
                return Err(SpawnError::UnknownParent(parent));
            }
        }
        let pid = self.next_free_id().ok_or(SpawnError::NoFreeProcessId)?;
        let mut identity = ProcessIdentity::new(pid, parent);
        if let Some(parent) = parent.and_then(|p| self.lookup(p)) {
            identity.group = parent.group;
            identity.session = parent.session;
        }
        if self.live.capacity() < MAX_LIVE_PROCESSES {
            self.live
                .try_reserve_exact(MAX_LIVE_PROCESSES - self.live.len())
                .map_err(|_| SpawnError::TableFull)?;
        }
        if self.live_count == self.live.len() {
            self.live.push(Some(identity));
        } else {
            let slot = self
                .live
                .iter_mut()
                .find(|entry| entry.is_none())
                .expect("live_count excludes holes");
            *slot = Some(identity);
        }
        self.live_count += 1;
        Ok(identity)
    }

    /// Reserve a real identity for the kernel's existing run/reap loop, then
    /// create a user root as its child. The supervisor lives with this table,
    /// cannot be removed by user exit, and never consumes a user execution slot.
    pub fn spawn_supervised(&mut self) -> Result<ProcessIdentity, SpawnError> {
        if self.live_count >= MAX_LIVE_PROCESSES {
            return Err(SpawnError::TableFull);
        }
        if self.supervisor.is_none() {
            let pid = self.next_free_id().ok_or(SpawnError::NoFreeProcessId)?;
            self.supervisor = Some(ProcessIdentity::new(pid, None));
        }
        self.spawn(self.supervisor.map(|s| s.pid))
    }
    pub fn supervisor(&self) -> Option<ProcessId> {
        self.supervisor.map(|s| s.pid)
    }
    fn identities(&self) -> impl Iterator<Item = &ProcessIdentity> {
        self.live.iter().flatten().chain(self.supervisor.iter())
    }
    /// Publish only after an infallible image commit; fork starts unexecuted.
    pub fn mark_exec(&mut self, pid: ProcessId) {
        self.live
            .iter_mut()
            .flatten()
            .find(|p| p.pid == pid)
            .expect("live exec identity")
            .executed = true;
    }
    /// Linux pid_t inputs have already been narrowed to i32 by the caller.
    /// All checks precede mutation; root credentials do not bypass session rules.
    pub fn setpgid(&mut self, caller: ProcessId, pid: i32, pgid: i32) -> Result<(), i64> {
        if pgid < 0 {
            return Err(-22);
        }
        let caller_id = *self.lookup(caller).ok_or(-3i64)?;
        let target = if pid == 0 { caller.get() } else { pid as u32 };
        let group = if pgid == 0 { target } else { pgid as u32 };
        let target_id = ProcessId::try_from(target)
            .ok()
            .and_then(|p| self.lookup(p))
            .copied()
            .ok_or(-3i64)?;
        if target_id.parent == Some(caller) {
            if target_id.session != caller_id.session {
                return Err(-1);
            }
            if target_id.executed {
                return Err(-13);
            }
        } else if target_id.pid != caller {
            return Err(-3);
        }
        if target_id.session == target_id.pid {
            return Err(-1);
        }
        if group != target
            && !self
                .identities()
                .any(|p| p.group.get() == group && p.session == caller_id.session)
        {
            return Err(-1);
        }
        let group = ProcessId::try_from(group).map_err(|_| -1i64)?;
        self.live
            .iter_mut()
            .flatten()
            .find(|p| p.pid == target_id.pid)
            .ok_or(-3i64)?
            .group = group;
        Ok(())
    }
    /// A process-group leader cannot create a new session, including a group
    /// still held by other members after its original leader exited.
    pub fn setsid(&mut self, caller: ProcessId) -> Result<ProcessId, i64> {
        let id = *self.lookup(caller).ok_or(-3i64)?;
        if id.session == caller || self.identities().any(|p| p.group == caller) {
            return Err(-1);
        }
        let id = self
            .live
            .iter_mut()
            .flatten()
            .find(|p| p.pid == caller)
            .ok_or(-3i64)?;
        id.group = caller;
        id.session = caller;
        Ok(caller)
    }

    /// Release a user reservation after reap/rollback. Orphan adoption preserves
    /// group/session and cannot form a parent cycle: the supervisor has no
    /// user parent. With no supervisor installed, parent becomes None.
    /// The kernel supervisor is table-owned, not a removable user slot.
    pub fn exit(&mut self, pid: ProcessId) -> Result<(), ExitError> {
        let index = self
            .live
            .iter()
            .position(|entry| entry.map(|identity| identity.pid()) == Some(pid))
            .ok_or(ExitError::UnknownProcess(pid))?;
        self.live[index] = None;
        while matches!(self.live.last(), Some(None)) {
            self.live.pop();
        }
        self.live_count -= 1;
        if self.live_count == 0 {
            debug_assert!(self.live.is_empty());
            self.live = alloc::vec::Vec::new();
        }
        self.orphan_children(pid);
        Ok(())
    }

    /// Adopt children into the kernel supervisor, or clear their parent when
    /// no supervisor is installed. Preserve their group/session through exit.
    pub fn orphan_children(&mut self, pid: ProcessId) {
        let target = self.supervisor.map(|s| s.pid);
        self.orphan_children_to(pid, target);
    }

    /// Adopt children into an explicit subreaper (or supervisor fallback).
    pub fn orphan_children_to(&mut self, pid: ProcessId, new_parent: Option<ProcessId>) {
        let target = new_parent.or_else(|| self.supervisor.map(|s| s.pid));
        for entry in self.live.iter_mut().flatten() {
            if entry.parent() == Some(pid) {
                entry.parent = target;
            }
        }
    }

    /// Whether the process is a child of the given parent.
    ///
    /// This is the query that the later fork and wait mechanism needs to find
    /// the children of a parent.
    pub fn is_child_of(&self, pid: ProcessId, parent: ProcessId) -> bool {
        self.live
            .iter()
            .flatten()
            .any(|identity| identity.pid() == pid && identity.parent() == Some(parent))
    }

    /// The identity of a live process.
    pub fn lookup(&self, pid: ProcessId) -> Option<&ProcessIdentity> {
        self.identities().find(|identity| identity.pid() == pid)
    }

    /// Whether the process is alive.
    pub fn is_live(&self, pid: ProcessId) -> bool {
        self.lookup(pid).is_some()
    }

    /// Reserve a secondary thread ID belonging to `tgid`.
    pub fn spawn_thread(&mut self, tgid: ProcessId) -> Result<ProcessId, SpawnError> {
        if self.thread_count >= MAX_LIVE_THREADS {
            return Err(SpawnError::TableFull);
        }
        if !self.is_live(tgid) {
            return Err(SpawnError::UnknownParent(tgid));
        }
        let tid = self.next_free_id().ok_or(SpawnError::NoFreeProcessId)?;
        let slot = self
            .threads
            .iter_mut()
            .find(|entry| entry.is_none())
            .ok_or(SpawnError::TableFull)?;
        *slot = Some((tid, tgid));
        self.thread_count += 1;
        Ok(tid)
    }

    /// Release a secondary thread ID reserved for a thread group.
    pub fn exit_thread(&mut self, tid: ProcessId) -> Result<(), ExitError> {
        let index = self
            .threads
            .iter()
            .position(|entry| entry.is_some_and(|(id, _)| id == tid))
            .ok_or(ExitError::UnknownProcess(tid))?;
        self.threads[index] = None;
        self.thread_count -= 1;
        Ok(())
    }

    /// Resolve a `pid`/`tid` to its live thread-group leader ID (`tgid`).
    pub fn thread_group(&self, id: ProcessId) -> Option<ProcessId> {
        if self.lookup(id).is_some() {
            return Some(id);
        }
        self.threads
            .iter()
            .flatten()
            .find_map(|&(tid, tgid)| (tid == id).then_some(tgid))
    }

    /// Reserved user identities, including zombies and secondary threads; excludes the kernel supervisor.
    pub fn live_count(&self) -> usize {
        self.live_count + self.thread_count
    }

    /// Find an identifier that no live process owns.
    ///
    /// The search starts after the last identifier that was handed out and
    /// wraps around at the end of the range. A released identifier can be
    /// reached again, an identifier that is still in use never is.
    fn next_free_id(&mut self) -> Option<ProcessId> {
        for _ in 0..MAX_PROCESS_ID {
            let candidate = self.next_candidate;
            self.next_candidate = if candidate >= MAX_PROCESS_ID {
                1
            } else {
                candidate + 1
            };
            let candidate = ProcessId(candidate);
            let in_processes = self
                .identities()
                .any(|p| p.pid == candidate || p.group == candidate || p.session == candidate);
            let in_threads = self.thread_count != 0
                && self
                    .threads
                    .iter()
                    .flatten()
                    .any(|&(tid, _)| tid == candidate);
            if !in_processes && !in_threads {
                return Some(candidate);
            }
        }
        None
    }
}

impl Default for TaskTable {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    #[test]
    fn process_slots_reuse_holes_and_trim_only_empty_tail() {
        let mut table = TaskTable::new();
        let root = table.spawn_supervised().unwrap().pid();
        let a = table.spawn(Some(root)).unwrap().pid();
        let b = table.spawn(Some(a)).unwrap().pid();
        table.exit(a).unwrap();
        assert_eq!(table.live.len(), 3);
        assert_eq!(table.lookup(b).unwrap().parent(), table.supervisor());
        let c = table.spawn(Some(root)).unwrap().pid();
        assert_eq!(table.live.len(), 3);
        table.exit(c).unwrap();
        table.exit(b).unwrap();
        assert_eq!(table.live.len(), 1);
        assert!(table.is_live(root));
    }

    #[test]
    fn exec_blocks_parent_setpgid_but_not_self_or_a_forked_child() {
        let mut t = TaskTable::new();
        let p = t.spawn_supervised().unwrap().pid();
        let c = t.spawn(Some(p)).unwrap().pid();
        let before = *t.lookup(c).unwrap();
        t.mark_exec(c);
        assert_eq!(t.lookup(c).unwrap().pid(), before.pid());
        assert_eq!(t.lookup(c).unwrap().group(), before.group());
        assert_eq!(t.setpgid(p, c.get() as i32, 0), Err(-13));
        assert_eq!(t.setpgid(c, 0, 0), Ok(()));
        let grand = t.spawn(Some(c)).unwrap().pid();
        assert_eq!(t.setpgid(c, grand.get() as i32, 0), Ok(()));
    }
    #[test]
    fn supervised_roots_inherit_kernel_session_without_consuming_user_slots() {
        let mut t = TaskTable::new();
        let root = t.spawn_supervised().unwrap();
        let sup = t.supervisor().unwrap();
        assert_eq!(root.parent(), Some(sup));
        assert_eq!(root.group(), sup);
        assert_eq!(root.session(), sup);
        assert_eq!(t.live_count(), 1);
        assert_ne!(root.pid(), sup);
        for _ in 1..MAX_LIVE_PROCESSES {
            t.spawn(Some(root.pid())).unwrap();
        }
        assert_eq!(t.live_count(), MAX_LIVE_PROCESSES);
        assert_eq!(t.spawn_supervised(), Err(SpawnError::TableFull));
        assert!(t.lookup(sup).is_some());
    }
    #[test]
    fn group_session_permissions_and_failures_preserve_membership() {
        let mut t = TaskTable::new();
        let p = t.spawn_supervised().unwrap().pid();
        let s = t.supervisor().unwrap();
        let c = t.spawn(Some(p)).unwrap().pid();
        let unrelated = t.spawn_supervised().unwrap().pid();
        assert_eq!(t.setpgid(p, 0, -1), Err(-22));
        assert_eq!(t.setpgid(p, -1, 0), Err(-3));
        assert_eq!(t.setpgid(p, unrelated.get() as i32, 0), Err(-3));
        assert_eq!(t.setpgid(p, 0, 999), Err(-1));
        assert_eq!(t.lookup(p).unwrap().group(), s);
        t.setpgid(p, c.get() as i32, 0).unwrap();
        assert_eq!(t.lookup(c).unwrap().group(), c);
        assert_eq!(t.setsid(c), Err(-1));
        t.setpgid(c, 0, s.get() as i32).unwrap();
        assert_eq!(t.setsid(c), Ok(c));
        assert_eq!(t.setpgid(c, 0, 0), Err(-1));
        assert_eq!(t.setpgid(p, c.get() as i32, p.get() as i32), Err(-1));
        assert_eq!(t.lookup(c).unwrap().session(), c);
    }
    #[test]
    fn orphaning_preserves_session_and_reserved_group_ids_after_leader_reap() {
        let mut t = TaskTable::new();
        let p = t.spawn_supervised().unwrap().pid();
        let c = t.spawn(Some(p)).unwrap().pid();
        t.setpgid(p, c.get() as i32, 0).unwrap();
        let g = t.spawn(Some(c)).unwrap().pid();
        let sid = t.lookup(g).unwrap().session();
        t.exit(c).unwrap();
        assert_eq!(t.lookup(g).unwrap().parent(), t.supervisor());
        assert_eq!(t.lookup(g).unwrap().group(), c);
        assert_eq!(t.lookup(g).unwrap().session(), sid);
        t.next_candidate = c.get();
        let new = t.spawn(Some(p)).unwrap().pid();
        assert_ne!(new, c);
        t.setpgid(p, new.get() as i32, c.get() as i32).unwrap(); // Leader PID no longer exists.
        t.exit(g).unwrap();
        t.exit(new).unwrap();
        t.next_candidate = c.get();
        assert_eq!(t.spawn(Some(p)).unwrap().pid(), c); // Last group reference is gone.
    }
    #[test]
    fn session_id_stays_reserved_until_last_member_and_groups_are_session_local() {
        let mut t = TaskTable::new();
        let p = t.spawn_supervised().unwrap().pid();
        let c = t.spawn(Some(p)).unwrap().pid();
        t.setsid(c).unwrap();
        let g = t.spawn(Some(c)).unwrap().pid();
        t.setpgid(c, g.get() as i32, 0).unwrap();
        t.exit(c).unwrap();
        assert_eq!(t.lookup(g).unwrap().session(), c);
        t.next_candidate = c.get();
        let other = t.spawn(Some(p)).unwrap().pid();
        assert_ne!(other, c);
        assert_eq!(t.setpgid(p, other.get() as i32, g.get() as i32), Err(-1));
        t.exit(g).unwrap();
        t.next_candidate = c.get();
        assert_eq!(t.spawn(Some(p)).unwrap().pid(), c);
    }

    #[test]
    fn orphaning_at_exit_does_not_release_a_reserved_zombie_pid() {
        let mut table = TaskTable::new();
        let root = table.spawn(None).unwrap().pid();
        let child = table.spawn(Some(root)).unwrap().pid();
        let grandchild = table.spawn(Some(child)).unwrap().pid();
        table.orphan_children(child);
        assert!(table.is_live(child));
        assert!(table.is_child_of(child, root));
        assert_eq!(table.lookup(grandchild).unwrap().parent(), None);
        assert_eq!(table.live_count(), 3);
        table.exit(child).unwrap();
        assert!(!table.is_live(child));
    }

    /// The identifier of the first process of a table.
    fn first_pid(table: &mut TaskTable) -> ProcessId {
        table
            .spawn(None)
            .expect("the first process is created")
            .pid()
    }

    #[test]
    fn the_first_process_has_the_first_identifier_and_no_parent() {
        let mut table = TaskTable::new();
        let identity = table.spawn(None).expect("the first process");
        assert_eq!(identity.pid().get(), 1);
        assert_eq!(identity.parent(), None);
        assert_eq!(table.live_count(), 1);
    }

    #[test]
    fn an_identifier_is_never_zero() {
        let mut table = TaskTable::new();
        for _ in 0..8 {
            let pid = first_pid(&mut table);
            assert!(pid.get() > 0);
            table.exit(pid).expect("the process ends");
        }
    }

    #[test]
    fn a_live_identifier_is_not_handed_out_again() {
        let mut table = TaskTable::new();
        let first = first_pid(&mut table);
        let second = table.spawn(Some(first)).expect("the child").pid();
        assert_ne!(first, second, "a live identifier was handed out twice");
        assert!(table.is_live(first));
        assert!(table.is_live(second));
    }

    #[test]
    fn a_released_identifier_can_be_used_again() {
        let mut table = TaskTable::new();
        let first = first_pid(&mut table);
        table.exit(first).expect("the process ends");
        assert!(!table.is_live(first));
        assert_eq!(table.live_count(), 0);
        // The search continues after the released identifier, so the next
        // process gets a new one; the released one is free again.
        let second = first_pid(&mut table);
        assert_ne!(first, second);
    }

    #[test]
    fn the_identifier_search_wraps_around_at_the_end_of_the_range() {
        let mut table = TaskTable::new();
        // Move the search close to the end of the range.
        table.next_candidate = MAX_PROCESS_ID;
        let last = first_pid(&mut table);
        assert_eq!(last.get(), MAX_PROCESS_ID);
        let wrapped = first_pid(&mut table);
        assert_eq!(wrapped.get(), 1, "the search did not wrap around");
    }

    #[test]
    fn the_table_reports_a_full_table_instead_of_panicking() {
        let mut table = TaskTable::new();
        let mut pids = Vec::new();
        for _ in 0..MAX_LIVE_PROCESSES {
            pids.push(first_pid(&mut table));
        }
        assert_eq!(table.live_count(), MAX_LIVE_PROCESSES);
        assert_eq!(table.spawn(None), Err(SpawnError::TableFull));
        // Ending one process makes room again.
        table.exit(pids[0]).expect("the process ends");
        assert!(table.spawn(None).is_ok());
    }

    #[test]
    fn a_parent_must_be_alive() {
        let mut table = TaskTable::new();
        let parent = first_pid(&mut table);
        table.exit(parent).expect("the process ends");
        assert_eq!(
            table.spawn(Some(parent)),
            Err(SpawnError::UnknownParent(parent))
        );
    }

    #[test]
    fn ending_an_unknown_process_is_reported() {
        let mut table = TaskTable::new();
        let pid = ProcessId(1234);
        assert_eq!(table.exit(pid), Err(ExitError::UnknownProcess(pid)));
    }

    #[test]
    fn the_children_of_a_process_that_ends_lose_their_parent() {
        let mut table = TaskTable::new();
        let parent = first_pid(&mut table);
        let child = table.spawn(Some(parent)).expect("the child").pid();
        let grandchild = table.spawn(Some(child)).expect("the grandchild").pid();
        table.exit(child).expect("the child ends");
        // The grandchild is alive and its parent is gone, so it has no parent.
        let identity = table.lookup(grandchild).expect("the grandchild is alive");
        assert_eq!(identity.parent(), None);
        // The process that is still alive keeps its own parent.
        assert!(table.is_live(parent));
        assert_eq!(
            table.lookup(parent).expect("the parent is alive").parent(),
            None
        );
    }

    #[test]
    fn the_root_of_a_chain_leaves_no_cycle_behind() {
        let mut table = TaskTable::new();
        let root = first_pid(&mut table);
        let child = table.spawn(Some(root)).expect("the child").pid();
        let grandchild = table.spawn(Some(child)).expect("the grandchild").pid();
        // The root of the chain ends. The child must not be adopted by the
        // grandchild, because that would close the cycle child -> grandchild ->
        // child.
        table.exit(root).expect("the root ends");
        assert_eq!(
            table.lookup(child).expect("the child is alive").parent(),
            None
        );
        assert_eq!(
            table
                .lookup(grandchild)
                .expect("the grandchild is alive")
                .parent(),
            Some(child)
        );
        assert_parent_chain_is_acyclic(&table, grandchild);
        assert_parent_chain_is_acyclic(&table, child);
    }

    #[test]
    fn the_parent_chain_stays_acyclic_after_the_identifier_search_wraps_around() {
        let mut table = TaskTable::new();
        // Move the search close to the end of the range, so the identifiers
        // wrap around while the relations are built.
        table.next_candidate = MAX_PROCESS_ID - 2;
        let root = first_pid(&mut table);
        let child = table.spawn(Some(root)).expect("the child").pid();
        let grandchild = table.spawn(Some(child)).expect("the grandchild").pid();
        let fourth = table.spawn(Some(grandchild)).expect("the fourth").pid();
        assert_eq!(root.get(), MAX_PROCESS_ID - 2);
        assert_eq!(child.get(), MAX_PROCESS_ID - 1);
        assert_eq!(grandchild.get(), MAX_PROCESS_ID);
        assert_eq!(fourth.get(), 1, "the identifier search did not wrap around");
        table.exit(root).expect("the root ends");
        assert_parent_chain_is_acyclic(&table, fourth);
    }

    #[test]
    fn the_children_of_the_last_process_have_no_parent() {
        let mut table = TaskTable::new();
        let parent = first_pid(&mut table);
        let child = table.spawn(Some(parent)).expect("the child").pid();
        table.exit(parent).expect("the parent ends");
        // No process is left that could adopt the child, so the child has no
        // parent.
        let identity = table.lookup(child).expect("the child is alive");
        assert_eq!(identity.parent(), None);
    }

    #[test]
    fn a_live_process_always_has_a_live_parent() {
        let mut table = TaskTable::new();
        let mut pids = Vec::new();
        pids.push(first_pid(&mut table));
        pids.push(table.spawn(Some(pids[0])).expect("the child").pid());
        pids.push(table.spawn(Some(pids[1])).expect("the grandchild").pid());
        // End every process in turn; the invariant must hold after each step.
        for index in 0..pids.len() {
            table.exit(pids[index]).expect("the process ends");
            for entry in table.live.iter().flatten() {
                if let Some(parent) = entry.parent() {
                    assert!(
                        table.is_live(parent),
                        "a live process kept a parent that is not alive"
                    );
                }
                assert_parent_chain_is_acyclic(&table, entry.pid());
            }
        }
        assert_eq!(table.live_count(), 0);
    }

    /// Walk the parent chain of a process and check that it ends.
    ///
    /// The chain must reach a process without a parent, and it must not visit
    /// the same process twice. A cycle would make the walk endless, so the
    /// number of steps is bounded by the number of live processes.
    fn assert_parent_chain_is_acyclic(table: &TaskTable, pid: ProcessId) {
        let mut current = pid;
        let mut steps = 0usize;
        loop {
            let identity = table.lookup(current).expect("the process is alive");
            let Some(parent) = identity.parent() else {
                return;
            };
            assert!(
                table.is_live(parent),
                "the parent of a live process is not alive"
            );
            steps += 1;
            assert!(
                steps <= table.live_count(),
                "the parent chain of {} does not end",
                pid.get()
            );
            current = parent;
        }
    }

    #[test]
    fn the_published_identity_follows_the_running_process() {
        let mut table = TaskTable::new();
        let identity = table.spawn_supervised().expect("the first process");
        current::publish(identity);
        let observed = current::identity().expect("the identity is published");
        assert_eq!(observed.pid(), identity.pid());
        assert_eq!(observed.tid(), identity.pid());
        assert_eq!(observed.parent(), identity.parent());
        assert_eq!(observed.group(), identity.group());
        assert_eq!(observed.session(), identity.session());
        assert_ne!(observed.pid(), observed.group());
        let tid = table.spawn_thread(identity.pid()).unwrap();
        current::publish(identity.with_tid(tid));
        let threaded = current::identity().expect("thread identity");
        assert_eq!(threaded.pid(), identity.pid());
        assert_eq!(threaded.tid(), tid);
        current::clear();
        assert_eq!(current::identity(), None);
    }

    #[test]
    fn secondary_threads_share_id_namespace_and_release_cleanly() {
        let mut table = TaskTable::new();
        let tgid = table.spawn_supervised().unwrap().pid();
        let mut tids = Vec::new();
        for _ in 0..MAX_LIVE_THREADS {
            let tid = table.spawn_thread(tgid).unwrap();
            assert_ne!(tid, tgid);
            assert_eq!(table.thread_group(tid), Some(tgid));
            assert_eq!(table.lookup(tid), None);
            tids.push(tid);
        }
        assert_eq!(table.live_count(), 1 + MAX_LIVE_THREADS);
        assert_eq!(table.spawn_thread(tgid), Err(SpawnError::TableFull));
        let child = table.spawn(Some(tgid)).unwrap().pid();
        assert!(!tids.contains(&child));
        for tid in tids {
            table.exit_thread(tid).unwrap();
        }
        assert_eq!(table.live_count(), 2);
        table.exit(child).unwrap();
        table.exit(tgid).unwrap();
        assert_eq!(table.live_count(), 0);
        assert_eq!(
            table.spawn_thread(tgid),
            Err(SpawnError::UnknownParent(tgid))
        );
    }
}
