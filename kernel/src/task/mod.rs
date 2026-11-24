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
//!   children lose their parent, so a live process never keeps a parent that
//!   does not exist. This stage has no init and no subreaper, so no other
//!   process takes the children over; that rule belongs to the mechanism that
//!   later implements a real init, and guessing it here would create cycles.
//!
//! The table is a fixed size array, so creating and ending a process never
//! allocates. That matters for the exception path: a faulting user program must
//! be able to end without touching the heap.

pub mod current;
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
pub const MAX_LIVE_PROCESSES: usize = 64;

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
/// The identity is immutable: a process keeps the same identifier for its
/// whole life, and its parent only changes when the parent ends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProcessIdentity {
    pid: ProcessId,
    parent: Option<ProcessId>,
}

impl ProcessIdentity {
    /// The identity of a process with the given identifier and parent.
    ///
    /// A parent of `None` means that the process was not created by another
    /// user program.
    pub const fn new(pid: ProcessId, parent: Option<ProcessId>) -> Self {
        Self { pid, parent }
    }

    /// The identifier of the process.
    pub const fn pid(&self) -> ProcessId {
        self.pid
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
    /// The live processes. The slot order does not matter.
    live: [Option<ProcessIdentity>; MAX_LIVE_PROCESSES],
    /// How many slots are in use.
    live_count: usize,
}

impl TaskTable {
    /// An empty table.
    pub const fn new() -> Self {
        Self {
            next_candidate: 1,
            live: [None; MAX_LIVE_PROCESSES],
            live_count: 0,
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
        let identity = ProcessIdentity::new(pid, parent);
        let slot = self
            .live
            .iter_mut()
            .find(|entry| entry.is_none())
            .ok_or(SpawnError::TableFull)?;
        *slot = Some(identity);
        self.live_count += 1;
        Ok(identity)
    }

    /// End a process and release its identifier.
    ///
    /// The direct children of the process lose their parent: this stage has
    /// no init and no subreaper, so there is no process that is entitled to
    /// take them over. Picking another live process instead would be
    /// arbitrary, and on a chain of three processes it would even close a
    /// cycle, so the children are left without a parent.
    ///
    /// The rule for adopting orphans belongs to the mechanism that later
    /// implements a real init. It is not guessed here.
    pub fn exit(&mut self, pid: ProcessId) -> Result<(), ExitError> {
        let index = self
            .live
            .iter()
            .position(|entry| entry.map(|identity| identity.pid()) == Some(pid))
            .ok_or(ExitError::UnknownProcess(pid))?;
        self.live[index] = None;
        self.live_count -= 1;
        self.orphan_children(pid);
        Ok(())
    }

    /// Remove parent links at process exit while retaining the zombie's PID
    /// until its parent reaps it. No init/subreaper exists yet.
    pub fn orphan_children(&mut self, pid: ProcessId) {
        for entry in self.live.iter_mut().flatten() {
            if entry.parent() == Some(pid) {
                *entry = ProcessIdentity::new(entry.pid(), None);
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
        self.live
            .iter()
            .flatten()
            .find(|identity| identity.pid() == pid)
    }

    /// Whether the process is alive.
    pub fn is_live(&self, pid: ProcessId) -> bool {
        self.lookup(pid).is_some()
    }

    /// How many processes are alive.
    pub fn live_count(&self) -> usize {
        self.live_count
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
            if !self.is_live(candidate) {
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
        let identity = table.spawn(None).expect("the first process");
        current::publish(identity);
        let observed = current::identity().expect("the identity is published");
        assert_eq!(observed.pid(), identity.pid());
        assert_eq!(observed.parent(), identity.parent());
        current::clear();
        assert_eq!(current::identity(), None);
    }
}
