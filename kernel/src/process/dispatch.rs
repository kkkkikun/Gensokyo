//! One user slice and its return to the exclusive family runner.
//! This module does not own a run queue. Handlers may resume a different
//! thread, so the caller reconciles DirectSwitchState before classification.

use super::{user_identity_clear, Entry, Family, FamilyResult, State, UserContext, UserEvent};
use gensokyo::{mm::user::UserAddressSpace, task::dispatch as policy};

/// # Safety
/// The calling hart has interrupts masked, owns the live family, and
/// has published the slice guards for this exact space and context.
/// The entry registers are used only for the root's initial dispatch.
/// A direct handoff can mutate the suspended family through its guard.
/// Do not keep a mutable reference to the family across the transition.
#[inline(always)]
pub(super) unsafe fn enter(
    family: *mut Family<'_, '_, '_, '_>,
    space: *mut UserAddressSpace<'_, '_>,
    context: *mut UserContext,
    fresh: bool,
    entry: &Entry<'_>,
) -> UserEvent {
    // SAFETY: the runner pins the slots and guards until the active
    // user borrow has ended. Only the active roots are needed on entry.
    unsafe {
        if !fresh {
            (*family).resumptions = (*family).resumptions.saturating_add(1);
            (*family).active_roots.resume_user(space, context)
        } else {
            (*family)
                .active_roots
                .enter_user_slice(space, context, entry.pc, entry.stack, 0)
        }
    }
}

#[inline(always)]
pub(super) fn profile(event: &UserEvent) -> (Option<crate::perf_prof::EventKind>, Option<usize>) {
    match event {
        UserEvent::File { request, .. } => (
            Some(crate::perf_prof::EventKind::File),
            Some(request.number),
        ),
        UserEvent::Memory { request, .. } => (
            Some(crate::perf_prof::EventKind::Memory),
            Some(request.number),
        ),
        UserEvent::PageFault { .. } => (Some(crate::perf_prof::EventKind::PageFaultOther), None),
        UserEvent::Fork { .. } => (Some(crate::perf_prof::EventKind::Fork), Some(220)),
        UserEvent::Wait { .. } => (Some(crate::perf_prof::EventKind::Wait), Some(260)),
        UserEvent::Process { request, .. } => (
            Some(crate::perf_prof::EventKind::Process),
            Some(request.number),
        ),
        UserEvent::Thread { request, .. } => (
            Some(crate::perf_prof::EventKind::Thread),
            Some(request.number),
        ),
        UserEvent::Signal { request, .. } => (
            Some(crate::perf_prof::EventKind::Signal),
            Some(request.number),
        ),
        UserEvent::Yielded => (Some(crate::perf_prof::EventKind::Yielded), Some(124)),
        UserEvent::Stopped(_) | UserEvent::ExitThread(_) => (None, None),
    }
}

pub(super) struct ReturnPolicy {
    pub fast_continue_event: bool,
    pub keep_identity_on_self_resume: bool,
    pub keep_slice_cursor: bool,
    pub reset_background: bool,
}

#[inline(always)]
pub(super) fn classify(event: &UserEvent, thread_high: usize) -> ReturnPolicy {
    let fast_continue_event = matches!(
        event,
        UserEvent::File { .. } | UserEvent::Memory { .. } | UserEvent::PageFault { .. }
    );
    let keep_identity_on_self_resume = fast_continue_event
        || matches!(
            event,
            UserEvent::Thread { request } if request.number == crate::syscall::SYS_FUTEX
        )
        || matches!(
            event,
            UserEvent::Fork { flags, .. } if flags & crate::syscall::CLONE_THREAD != 0
        );
    // `nanosleep`/`clock_nanosleep` only parks the caller and never alters
    // `rt_slots`, zombies, or pipe/socket waiters; keep `other_fast_turns`
    // so RT wakeups do not force a ~150 us O(N) full scan every cycle.
    let reset_background = !fast_continue_event
        && !matches!(event, UserEvent::Yielded)
        && !matches!(
            event,
            UserEvent::Thread { request }
                if matches!(
                    request.number,
                    crate::syscall::SYS_NANOSLEEP | crate::syscall::SYS_CLOCK_NANOSLEEP
                )
        );
    // Under heavy contention a thread creator keeps only the remainder of
    // its existing quantum so spawned RT setup threads and RT wakeups run
    // promptly; on lightly loaded workloads keep normal clone scheduling.
    let keep_slice_cursor = matches!(event, UserEvent::Fork { flags, .. }
        if flags & crate::syscall::CLONE_THREAD != 0 && thread_high > 32)
        || fast_continue_event
        || matches!(
            event,
            UserEvent::Process { .. } | UserEvent::Thread { .. } | UserEvent::Signal { .. }
        );

    ReturnPolicy {
        fast_continue_event,
        keep_identity_on_self_resume,
        keep_slice_cursor,
        reset_background,
    }
}

/// Charge the returning thread, which may have exited during the event.
/// A direct handoff has already sampled the boundary clock.
#[inline(always)]
pub(super) fn retire(
    family: &mut Family<'_, '_, '_, '_>,
    index: usize,
    proc_idx: usize,
    next: Option<usize>,
    retained: bool,
    active: &mut bool,
    stamp: Option<u64>,
) {
    let (clear, finish) = policy::retire(index, next, retained, *active);
    if clear {
        user_identity_clear();
    }
    if finish {
        let delta = if let Some(at) = stamp {
            crate::cpu::finish_at(at)
        } else {
            crate::cpu::finish()
        };
        *active = false;
        if let Some(thread) = family.threads[index].as_mut() {
            thread.own_cpu.add(delta);
        }
        if let Some(process) = family.processes[proc_idx].as_mut() {
            process.usage.own.add(delta);
        }
    }
}

/// On normal completion consume the family before the caller audits
/// descriptors and task IDs. Early exits still use Family::drop.
#[inline(always)]
pub(super) fn reap(family: Family<'_, '_, '_, '_>) -> FamilyResult {
    let result = family.result(family.root_end.expect("family root ended"));
    drop(family);
    result
}

/// Scratch index of the runner's most recent real-time scan. Entries are
/// hints, not references or ownership grants. All consumers must check
/// slot liveness before use. Overflow disables the reduced scan.
pub(super) struct RealtimeIndex {
    workers: [u16; 64],
    len: usize,
    overflow: bool,
    siblings: [u16; 32],
    sibling_len: usize,
    sibling_ready: bool,
}

pub(super) struct Selected {
    pub index: usize,
    pub best_prio: i32,
    pub ready_count: usize,
    pub rt_waiter: bool,
    #[cfg(feature = "disk-suite")]
    pub waiter_earliest: Option<u64>,
}

impl RealtimeIndex {
    pub(super) const fn new() -> Self {
        Self {
            workers: [0; 64],
            len: 0,
            overflow: false,
            siblings: [0; 32],
            sibling_len: 0,
            sibling_ready: false,
        }
    }

    #[inline(always)]
    pub(super) fn workers(&self) -> &[u16] {
        &self.workers[..self.len]
    }

    #[inline(always)]
    pub(super) fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline(always)]
    pub(super) fn complete(&self) -> bool {
        !self.overflow
    }

    #[inline(always)]
    pub(super) fn siblings(&self) -> &[u16] {
        &self.siblings[..self.sibling_len]
    }

    #[inline(always)]
    pub(super) fn sibling_ready(&self) -> bool {
        self.sibling_ready
    }

    /// A new child invalidates the assumption that no helper is ready.
    #[inline(always)]
    pub(super) fn note_fork(&mut self) {
        self.sibling_ready = true;
    }

    /// Updates outside a full scan may name the same slot repeatedly.
    /// Losing a real-time slot requires falling back to a full scan.
    #[inline(always)]
    pub(super) fn note_worker(&mut self, slot: u16) {
        if !self.workers().contains(&slot) {
            if self.len < self.workers.len() {
                self.workers[self.len] = slot;
                self.len += 1;
            } else {
                self.overflow = true;
            }
        }
    }

    /// Ordinary siblings are optional hints; the full scan still sees them.
    #[inline(always)]
    pub(super) fn note_sibling(&mut self, slot: u16) {
        if self.sibling_len < self.siblings.len() && !self.siblings().contains(&slot) {
            self.siblings[self.sibling_len] = slot;
            self.sibling_len += 1;
        }
    }

    /// Only call with a complete index and no due process timer. Recheck
    /// priority, signals and stop state against the live slots. The only
    /// permitted state change here is waking an expired clock sleeper.
    #[inline(always)]
    pub(super) fn poll_workers(
        &self,
        family: &mut Family<'_, '_, '_, '_>,
        now: u64,
    ) -> (Option<usize>, Option<u64>, bool) {
        let mut fast_rt_selected = None;
        let mut rt_dl_min: Option<u64> = None;
        let mut best_rt_prio = 0i32;
        let mut has_rt_sleep = false;
        for &slot in self.workers() {
            let ridx = slot as usize;
            let Some(t) = family.threads[ridx].as_mut() else {
                continue;
            };
            if t.sched_priority <= 0 {
                continue;
            }
            if let State::ClockSleeping(sleep) = t.state {
                if now >= sleep.deadline {
                    t.state = State::Ready;
                } else {
                    has_rt_sleep = true;
                    rt_dl_min = Some(rt_dl_min.map_or(sleep.deadline, |d| d.min(sleep.deadline)));
                }
            } else if !matches!(t.state, State::Ready) {
                has_rt_sleep = true;
            }
            if matches!(t.state, State::Ready) && t.sched_priority > best_rt_prio {
                if let Some(p) = family.processes[t.proc_idx].as_ref() {
                    if p.stopped_signal.is_none()
                        && p.signals.pending_mask() == 0
                        && t.signals.pending_mask() == 0
                    {
                        best_rt_prio = t.sched_priority;
                        fast_rt_selected = Some(ridx);
                    }
                }
            }
        }

        (fast_rt_selected, rt_dl_min, has_rt_sleep)
    }

    /// Called after timer, signal and wakeup processing. Only the index
    /// changes here. The family remains borrowed read-only throughout.
    /// A direct wake is admissible only if the caller ruled out competing
    /// work and deadlines. Ready counts still include stopped processes
    /// for historical budget accounting, but they cannot win selection.
    #[inline(always)]
    pub(super) fn select(
        &mut self,
        family: &Family<'_, '_, '_, '_>,
        cursor: usize,
        startup_turns: usize,
        rt_procs: &[u16],
        direct_handoff: Option<usize>,
    ) -> Option<Selected> {
        let bound = family.thread_high;
        // A fatal signal may retire the last thread after orphan reaping
        // while a zombie still occupies a process slot.
        if bound == 0 {
            return None;
        }
        let start = cursor % bound;
        let mut ready_count = 0usize;
        let mut rt_waiter = false;
        #[cfg(feature = "disk-suite")]
        let mut waiter_earliest: Option<u64> = None;
        let mut choice = policy::Choice::new(direct_handoff);
        if direct_handoff.is_some() {
            ready_count = 1;
            self.sibling_len = 0;
            self.sibling_ready = false;
        } else {
            self.len = 0;
            self.overflow = false;
            self.sibling_len = 0;
            self.sibling_ready = false;
            for offset in 0..bound {
                let idx = policy::circular_slot(start, offset, bound);
                let Some(thread) = family.threads[idx].as_ref() else {
                    continue;
                };
                let in_rt_proc =
                    !rt_procs.is_empty() && rt_procs.contains(&(thread.proc_idx as u16));
                if thread.sched_priority > 0 {
                    if self.len < self.workers.len() {
                        self.workers[self.len] = idx as u16;
                        self.len += 1;
                    } else {
                        self.overflow = true;
                    }
                } else if in_rt_proc && self.sibling_len < self.siblings.len() {
                    self.siblings[self.sibling_len] = idx as u16;
                    self.sibling_len += 1;
                }
                if matches!(thread.state, State::Ready) {
                    ready_count += 1;
                    if in_rt_proc && thread.sched_priority == 0 {
                        self.sibling_ready = true;
                    }
                    choice.consider(
                        idx,
                        policy::priority(
                            thread.sched_priority,
                            in_rt_proc,
                            thread.started,
                            startup_turns,
                        ),
                        family.processes[thread.proc_idx]
                            .as_ref()
                            .is_some_and(|p| p.stopped_signal.is_none()),
                    );
                } else {
                    if thread.sched_priority > 0 {
                        rt_waiter = true;
                    }
                    #[cfg(feature = "disk-suite")]
                    {
                        let dl = match thread.state {
                            State::ClockSleeping(sleep) => Some(sleep.deadline),
                            State::SignalWaiting(wait) => wait.deadline,
                            State::FileWaiting(_, deadline) => deadline,
                            State::IpcWaiting(_, deadline) => deadline,
                            State::FutexWaiting {
                                deadline: Some(deadline),
                                ..
                            } => Some(deadline),
                            State::Polling {
                                timeout: Some(timeout),
                                ..
                            } => Some(timeout.deadline),
                            _ => None,
                        };
                        if let Some(d) = dl {
                            waiter_earliest = Some(waiter_earliest.map_or(d, |cur| cur.min(d)));
                        }
                    }
                }
            }
        }
        let policy::Choice {
            index: selected,
            priority: best_prio,
        } = choice;

        Some(Selected {
            index: selected?,
            best_prio,
            ready_count,
            rt_waiter,
            #[cfg(feature = "disk-suite")]
            waiter_earliest,
        })
    }
}
