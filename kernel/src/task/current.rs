//! The identity of the process that is currently running.
//!
//! The runner publishes the identity of the user program it starts and clears
//! it when the program stops. The system call path reads the published copy,
//! so a call always answers with the identity of the context that raised it,
//! without the trap handler needing a pointer into the task table.
//!
//! The holder is a set of atomics instead of a lock, because this stage runs
//! one user program per CPU at a time with interrupts disabled. That
//! execution model, and not the atomics, is what keeps the identity consistent:
//! the publisher and the reader cannot interleave, so a reader sees the
//! PID, parent, group and session that belong together. These atomics are not a
//! general consistent snapshot, and this holder would need a real lock or a
//! single word once more than one core can publish or read it.
//!
//! The parent is written before the identifier, and the identifier is read
//! with an acquire load, so a reader that sees an identifier also sees a
//! parent that was written before it.

use core::sync::atomic::{AtomicU32, Ordering};

use super::{ProcessId, ProcessIdentity};

// The identifier of the running process, or zero if no process runs.
static CURRENT_PID: crate::boot::CpuLocal<AtomicU32> = crate::cpu_local!(AtomicU32::new(0));
static CURRENT_TID: crate::boot::CpuLocal<AtomicU32> = crate::cpu_local!(AtomicU32::new(0));

// The identifier of the parent of the running process, or zero if it has none.
static CURRENT_PARENT: crate::boot::CpuLocal<AtomicU32> = crate::cpu_local!(AtomicU32::new(0));
static CURRENT_GROUP: crate::boot::CpuLocal<AtomicU32> = crate::cpu_local!(AtomicU32::new(0));
static CURRENT_SESSION: crate::boot::CpuLocal<AtomicU32> = crate::cpu_local!(AtomicU32::new(0));

/// Publish the identity of the process that starts running.
pub fn publish(identity: ProcessIdentity) {
    // The parent is published first: a reader that sees the identifier also
    // sees the parent that belongs to it.
    CURRENT_PARENT.store(
        identity.parent().map_or(0, ProcessId::get),
        Ordering::Relaxed,
    );
    CURRENT_GROUP.store(identity.group().get(), Ordering::Relaxed);
    CURRENT_SESSION.store(identity.session().get(), Ordering::Relaxed);
    CURRENT_TID.store(identity.tid().get(), Ordering::Relaxed);
    CURRENT_PID.store(identity.pid().get(), Ordering::Release);
}

/// Clear the published identity.
///
/// The identifier is cleared first, so a reader never mistakes a stale parent
/// for the parent of a running process.
pub fn clear() {
    CURRENT_PID.store(0, Ordering::Release);
    CURRENT_TID.store(0, Ordering::Relaxed);
    CURRENT_PARENT.store(0, Ordering::Relaxed);
    CURRENT_GROUP.store(0, Ordering::Relaxed);
    CURRENT_SESSION.store(0, Ordering::Relaxed);
}

/// The identity of the running process, if one is running.
pub fn identity() -> Option<ProcessIdentity> {
    let pid = CURRENT_PID.load(Ordering::Acquire);
    if pid == 0 {
        return None;
    }
    let pid = ProcessId::try_from(pid).ok()?;
    let tid = ProcessId::try_from(CURRENT_TID.load(Ordering::Relaxed)).unwrap_or(pid);
    let parent = ProcessId::try_from(CURRENT_PARENT.load(Ordering::Relaxed)).ok();
    let group = ProcessId::try_from(CURRENT_GROUP.load(Ordering::Relaxed)).ok()?;
    let session = ProcessId::try_from(CURRENT_SESSION.load(Ordering::Relaxed)).ok()?;
    Some(ProcessIdentity {
        pid,
        tid,
        parent,
        group,
        session,
        executed: false, // Trap snapshot does not authorize parent setpgid.
    })
}
