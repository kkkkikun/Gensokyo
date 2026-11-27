//! Bounded cooperative process family, run by the bootstrap on one hart.
//!
//! All queue, address-space copying and wait writes happen after a slice has
//! restored kernel roots and cleared the active-space borrow. Each task owns
//! its full user register context and distinct user memory. Zombie PIDs remain
//! reserved until reaped; user pages are dropped at exit, never while active.

use alloc::vec::Vec;

use gensokyo::fs::procfs::{ProcComm, ProcKey, ProcState, ProcTask, ReadOnlyProc};
use gensokyo::mm::user::UserAddressSpace;
use gensokyo::task::{
    signal::{SIGINT, SIGPIPE, SIGSEGV},
    ProcessId, TaskTable, MAX_LIVE_PROCESSES,
};

use crate::arch::user::UserContext;
use crate::paging::KernelPaging;
use crate::user::{self, UserEnd, UserEvent};

#[derive(Clone, Copy)]
enum WaitTarget {
    Any,
    Pid(u32),
    Group(u32),
}
#[derive(Clone, Copy)]
struct Wait {
    target: WaitTarget,
    status: usize,
    rusage: usize,
    nohang: bool,
}

enum State {
    Ready,
    Waiting(Wait),
    FileWaiting(crate::syscall::FileRequest),
    RandomWaiting(crate::syscall::ThreadRequest),
    ClockSleeping(crate::syscall::ClockSleep),
    FutexWaiting {
        key: gensokyo::futex::Key,
        bitset: u32,
        deadline: Option<u64>,
        sequence: u64,
    },
    Polling {
        fds: crate::poll::ReadyFds,
        timeout: Option<crate::syscall::ClockSleep>,
        saved_mask: Option<u64>,
    },
    Zombie(i32),
}

struct Task<'pool, 'storage, 'files> {
    pid: ProcessId,
    incarnation: usize,
    comm: ProcComm,
    space: Option<UserAddressSpace<'pool, 'storage>>,
    context: Option<UserContext>,
    started: bool,
    state: State,
    files: Option<crate::file::Files<'files>>,
    thread: gensokyo::task::thread::ThreadState,
    signals: gensokyo::task::signal::SignalState,
    /// Bounds nested delivery and ties sigreturn to this task's live frames.
    /// Zero is a vacant slot, never a valid user frame address.
    signal_frames: [usize; 4],
    #[cfg(feature = "disk-suite")]
    real_timer: crate::itimer::RealTimer,
    nofile: gensokyo::task::resource::NoFile,
    usage: gensokyo::task::accounting::Usage,
}

impl Task<'_, '_, '_> {
    fn start_poll(&mut self, request: crate::syscall::FileRequest) -> Result<(), i64> {
        let args = request.args;
        let space = self.space.as_mut().expect("poll caller space");
        let select = request.number == crate::syscall::SYS_PSELECT6;
        let (timeout_address, mask_address, mask_size) = if select {
            let (pointer, size) = crate::poll::SelectFds::mask_argument(space, args[5])?;
            (args[4], pointer, size)
        } else {
            (args[2], args[3], args[4])
        };
        let timeout = crate::syscall::readiness_timeout(timeout_address, space)?;
        let fds = if select {
            crate::poll::ReadyFds::Select(crate::poll::SelectFds::capture(
                space,
                args[0] as i32,
                [args[1], args[2], args[3]],
            )?)
        } else {
            crate::poll::ReadyFds::Poll(crate::poll::PollFds::capture(
                space,
                args[0],
                args[1] as u32 as usize,
                self.nofile.soft(),
            )?)
        };
        let saved_mask = if mask_address == 0 {
            None
        } else {
            let old = self.signals.mask();
            let result = self.signals.rt_sigprocmask(
                space,
                gensokyo::task::signal::SIG_SETMASK,
                mask_address,
                0,
                mask_size,
            );
            if result != 0 {
                return Err(result);
            }
            Some(old)
        };
        self.state = State::Polling {
            fds,
            timeout,
            saved_mask,
        };
        Ok(())
    }

    fn check_poll_ready(&mut self, now: u64) {
        let State::Polling { fds, .. } = &mut self.state else {
            return;
        };
        let files = self.files.as_ref().expect("polling files");
        let result = fds.scan(files);
        if result != Ok(0) {
            self.finish_poll(result, now);
        }
    }

    fn finish_poll(&mut self, result: Result<usize, i64>, now: u64) {
        let State::Polling {
            fds,
            timeout,
            saved_mask,
        } = core::mem::replace(&mut self.state, State::Ready)
        else {
            unreachable!("finishing a nonpoll state");
        };
        let space = self.space.as_ref().expect("pending poll space");
        let value = result
            .and_then(|count| fds.write_result(space).map(|()| count as i64))
            .unwrap_or_else(|error| error);
        // Linux poll_select_finish preserves the result when the timeout
        // writeback cannot be completed.
        if let Some(timeout) = timeout {
            let _ = timeout.write_remaining(now, space);
        }
        if let Some(mask) = saved_mask {
            self.signals.restore_mask(mask);
        }
        self.context
            .as_mut()
            .expect("poll continuation")
            .set_return(value as usize);
    }

    fn deliver_pending(&mut self, now: u64) -> Option<u8> {
        self.signals
            .take_default_fatal()
            .or_else(|| self.deliver_caught(now).err().map(|()| SIGSEGV))
    }

    fn deliver_caught(&mut self, now: u64) -> Result<(), ()> {
        let Some((signal, action, sender)) = self.signals.caught() else {
            return Ok(());
        };
        let slot = self
            .signal_frames
            .iter_mut()
            .find(|base| **base == 0)
            .ok_or(())?;
        let mut context = self.context.ok_or(())?;
        let space = self.space.as_mut().ok_or(())?;
        let mut frame_mask = self.signals.mask();
        // Past deadlines already completed at the scheduler boundary.
        // Discard an interrupted continuation before exposing the handler.
        let result = match &self.state {
            State::Ready => None,
            State::ClockSleeping(sleep) => Some(sleep.interrupt(now, space)),
            State::Polling {
                fds,
                timeout,
                saved_mask,
            } => {
                if let Some(timeout) = timeout {
                    let _ = timeout.write_remaining(now, space);
                }
                // Enter under the temporary mask, but sigreturn restores
                // the mask from before the readiness wait.
                frame_mask = saved_mask.unwrap_or(frame_mask);
                Some(
                    fds.write_interrupted(space)
                        .map_or_else(|error| error, |()| -4),
                )
            }
            State::Waiting(_)
            | State::FileWaiting(_)
            | State::RandomWaiting(_)
            | State::FutexWaiting { .. } => Some(-4),
            State::Zombie(_) => unreachable!("caught signal on zombie"),
        };
        if let Some(value) = result {
            context.set_return(value as usize);
        }
        let (base, handler) = crate::signal_frame::enter(
            space,
            context,
            action.handler as usize,
            signal,
            sender,
            frame_mask,
        )
        .ok_or(())?;
        *slot = base;
        self.context = Some(handler);
        self.state = State::Ready;
        self.signals.enter_handler(signal, action);
        Ok(())
    }

    fn sigreturn(&mut self, sp: usize) -> Result<(), ()> {
        let top = self
            .signal_frames
            .iter_mut()
            .rfind(|base| **base != 0)
            .ok_or(())?;
        if *top != sp {
            return Err(());
        }
        let (context, mask) =
            crate::signal_frame::restore(self.space.as_ref().ok_or(())?, sp).ok_or(())?;
        *top = 0;
        self.signals.restore_mask(mask);
        self.context = Some(context);
        Ok(())
    }

    fn finish_thread(&mut self) {
        if let Some(space) = self.space.as_mut() {
            // CLONE_VM is rejected. MAP_SHARED pages do not share an mm, so mm_users is
            // exactly one and no futex waiter can exist in this private mm.
            // Linux's exclusive-mm path revokes clear_tid without a store.
            let _ = self.thread.cleanup(space, self.pid.get(), false);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ForkFailures {
    pub signal: usize,
    pub files: usize,
    pub data_frames: usize,
    pub table_frames: usize,
    pub vm_metadata: usize,
    pub table_metadata: usize,
    pub capacity: usize,
    pub tid_fault: usize,
    pub last_fail_free: usize,
    pub last_fail_largest: usize,
    pub last_fail_frames: usize,
}

/// Samples taken after successful child publication, with the parent frozen.
#[derive(Clone, Copy, Default)]
pub struct ForkFrames {
    pub max_child_charge: usize,
    pub min_free_after_publication: Option<usize>,
}

impl ForkFrames {
    fn record(&mut self, before: usize, after: usize) {
        self.max_child_charge = self.max_child_charge.max(before.saturating_sub(after));
        self.min_free_after_publication = Some(
            self.min_free_after_publication
                .map_or(after, |previous| previous.min(after)),
        );
    }
}

pub struct FamilyResult {
    pub end: UserEnd,
    pub resumptions: usize,
    pub refused_breaks: usize,
    pub children: usize,
    pub reaped: usize,
    pub file_blocks: usize,
    pub fork_failures: ForkFailures,
    pub fork_frames: ForkFrames,
}

struct Family<'pool, 'storage, 'table, 'files> {
    table: &'table mut TaskTable,
    pool: &'pool gensokyo::mm::owned::FramePool<'storage>,
    slots: Vec<Option<Task<'pool, 'storage, 'files>>>,
    root: ProcessId,
    root_end: Option<UserEnd>,
    resumptions: usize,
    refused_breaks: usize,
    children: usize,
    reaped: usize,
    file_blocks: usize,
    futex_seq: u64,
    fork_failures: ForkFailures,
    fork_frames: ForkFrames,
}

impl Drop for Family<'_, '_, '_, '_> {
    fn drop(&mut self) {
        user_identity_clear();
        for mut task in self.slots.iter_mut().filter_map(Option::take) {
            // Every caller reaches this scope with the kernel root restored.
            // Dropping space first cannot invalidate active user translations.
            task.finish_thread();
            drop(task.space);
            if self.table.is_live(task.pid) {
                self.table.exit(task.pid).expect("owned process identity");
            }
        }
        // Covers failure to allocate the initial vector before root insertion.
        if self.table.is_live(self.root) {
            self.table.exit(self.root).expect("owned root identity");
        }
    }
}

fn user_identity_clear() {
    gensokyo::task::current::clear();
}

#[derive(Clone, Copy)]
enum ForkFailKind {
    Signal,
    Files,
    DataFrames,
    TableFrames,
    VmMetadata,
    TableMetadata,
    Capacity,
    TidFault,
}

impl<'pool, 'storage, 'table, 'files> Family<'pool, 'storage, 'table, 'files> {
    fn refresh_proc(&self, filesystem: &mut Option<&mut ReadOnlyProc<'_>>) {
        if let Some(proc) = filesystem.as_deref_mut() {
            proc.refresh_memory(gensokyo::fs::procfs::MemInfo::from_pool(self.pool));
            proc.refresh_tasks(self.slots.iter().flatten().map(|task| {
                let identity = self.table.lookup(task.pid).expect("proc task identity");
                ProcTask {
                    key: ProcKey {
                        pid: task.pid.get(),
                        incarnation: task.incarnation,
                    },
                    comm: task.comm,
                    state: match task.state {
                        State::Ready => ProcState::Runnable,
                        State::Waiting(_)
                        | State::FileWaiting(_)
                        | State::RandomWaiting(_)
                        | State::ClockSleeping(_)
                        | State::FutexWaiting { .. }
                        | State::Polling { .. } => ProcState::Sleeping,
                        State::Zombie(_) => ProcState::Zombie,
                    },
                    parent: identity.parent().map_or(0, ProcessId::get),
                    group: identity.group().get(),
                    session: identity.session().get(),
                }
            }));
        }
    }

    fn record_fork_failure(&mut self, kind: ForkFailKind, free_frames: usize) {
        match kind {
            ForkFailKind::Signal => self.fork_failures.signal += 1,
            ForkFailKind::Files => self.fork_failures.files += 1,
            ForkFailKind::DataFrames => self.fork_failures.data_frames += 1,
            ForkFailKind::TableFrames => self.fork_failures.table_frames += 1,
            ForkFailKind::VmMetadata => self.fork_failures.vm_metadata += 1,
            ForkFailKind::TableMetadata => self.fork_failures.table_metadata += 1,
            ForkFailKind::Capacity => self.fork_failures.capacity += 1,
            ForkFailKind::TidFault => self.fork_failures.tid_fault += 1,
        }
        let stats = crate::heap::stats();
        self.fork_failures.last_fail_free = stats.free;
        self.fork_failures.last_fail_largest = stats.largest_free;
        self.fork_failures.last_fail_frames = free_frames;
    }
    fn result(&self, end: UserEnd) -> FamilyResult {
        // Remaining tasks are synchronously reclaimed by Drop before this
        // result reaches the loader, including budget-aborted descendants.
        let pending = self.slots.iter().flatten().count();
        let refused = self
            .slots
            .iter()
            .flatten()
            .filter_map(|task| task.space.as_ref())
            .fold(self.refused_breaks, |total, space| {
                total.saturating_add(space.refused_breaks())
            });
        FamilyResult {
            end,
            resumptions: self.resumptions,
            refused_breaks: refused,
            children: self.children,
            reaped: self.reaped.saturating_add(pending),
            file_blocks: self.file_blocks,
            fork_failures: self.fork_failures,
            fork_frames: self.fork_frames,
        }
    }
    fn reap(&mut self, index: usize) {
        let task = self.slots[index].take().expect("zombie slot");
        assert!(matches!(task.state, State::Zombie(_)) && task.space.is_none());
        self.table.exit(task.pid).expect("reserved zombie identity");
        self.reaped += 1;
    }

    fn service_file(
        &mut self,
        index: usize,
        pool: &'files gensokyo::fd::OpenFiles<crate::file::Target>,
        filesystem: &mut Option<&mut ReadOnlyProc<'_>>,
        request: crate::syscall::FileRequest,
        context: Option<UserContext>,
    ) {
        self.refresh_proc(filesystem);
        let mut view = filesystem_view(filesystem);
        let outcome = {
            let task = self.slots[index].as_mut().expect("live file caller");
            if let Some(context) = context {
                task.context = Some(context);
            }
            task.files.as_mut().expect("live file state").dispatch(
                pool,
                &mut view,
                task.space.as_mut().expect("live space"),
                request,
                task.nofile.soft(),
            )
        };
        match outcome {
            crate::file::FileOutcome::Return(value) => {
                let task = self.slots[index].as_mut().unwrap();
                task.context
                    .as_mut()
                    .expect("saved file continuation")
                    .set_return(value as usize);
                task.state = State::Ready;
            }
            crate::file::FileOutcome::Wait => {
                let task = self.slots[index].as_mut().unwrap();
                if !matches!(task.state, State::FileWaiting(_)) {
                    self.file_blocks = self.file_blocks.saturating_add(1);
                }
                task.state = State::FileWaiting(request);
            }
            crate::file::FileOutcome::Signal(signal) => {
                let task = self.slots[index].as_mut().unwrap();
                if signal == SIGPIPE {
                    let _ = task.signals.raise_pipe();
                    if let Some(fatal) = task.signals.take_default_pipe() {
                        self.stop(index, UserEnd::Signaled(fatal));
                    } else {
                        task.context
                            .as_mut()
                            .expect("saved signal continuation")
                            .set_return((-32i64) as usize);
                        task.state = State::Ready;
                    }
                } else {
                    self.stop(index, UserEnd::Signaled(signal));
                }
            }
        }
    }

    /// Resolve user targets before changing the family. SIGKILL tears down
    /// immediately; accepted SIGINT/SIGTERM use per-task pending dispositions
    /// and are inspected before the next user entry. Group calls succeed when
    /// at least one selected user accepts the signal.
    fn kill(&mut self, caller: ProcessId, selector: i32, signal: i32) -> i64 {
        use gensokyo::task::signal::{SIGKILL, SIGTERM};
        if !(0..=64).contains(&signal) {
            return -22;
        }
        let signal = signal as u8;
        let group = self.table.lookup(caller).expect("kill caller").group();
        let selects = |id: &gensokyo::task::ProcessIdentity| match selector {
            0 => id.group() == group,
            -1 => id.pid() != caller && Some(id.pid()) != self.table.supervisor(),
            n if n < -1 => i64::from(id.group().get()) == -i64::from(n),
            n => i64::from(id.pid().get()) == i64::from(n),
        };
        let mut targets = [false; MAX_LIVE_PROCESSES];
        for (index, task) in self.slots.iter().enumerate() {
            targets[index] = task
                .as_ref()
                .and_then(|t| self.table.lookup(t.pid))
                .is_some_and(selects);
        }
        let user_found = targets.iter().any(|&yes| yes);
        let supervisor_found = self
            .table
            .supervisor()
            .and_then(|p| self.table.lookup(p))
            .is_some_and(selects);
        if !user_found && !supervisor_found {
            return -3;
        }
        if signal == 0 {
            return 0;
        }
        if !user_found {
            return -1;
        } // A user cannot stop the kernel supervisor.
        if !matches!(signal, SIGKILL | SIGINT | SIGTERM | SIGPIPE) {
            return -95;
        }
        let mut accepted = false;
        for (index, selected) in targets.into_iter().enumerate() {
            if !selected {
                continue;
            }
            let target = self.slots[index].as_mut().expect("selected user target");
            // A zombie retains its PID for existence and successful signal
            // sends, but no continuation or signal state can survive there.
            if matches!(target.state, State::Zombie(_)) {
                accepted = true;
            } else if signal == SIGKILL {
                self.stop(index, UserEnd::Signaled(signal));
                accepted = true;
            } else {
                accepted |= target
                    .signals
                    .queue_termination(signal, caller.get())
                    .is_ok();
            }
        }
        if accepted {
            0
        } else {
            -95
        }
    }

    /// Linux applies a valid new limit before copying the old value out.
    /// EFAULT on old_ptr therefore retains the new setting; validation/copyin
    /// errors leave it unchanged. Copy-only snapshots survive target mutation.
    fn rlimit(&mut self, caller: usize, request: crate::syscall::ThreadRequest) -> Result<(), i64> {
        use gensokyo::task::resource::Limit;
        let a = request.args;
        let (pid, resource, new_ptr, old_ptr, read_new, write_old) = match request.number {
            163 => (0, a[0] as u32, 0, a[1], false, true),
            164 => (0, a[0] as u32, a[1], 0, true, false),
            261 => (
                a[0] as u32 as i32,
                a[1] as u32,
                a[2],
                a[3],
                a[2] != 0,
                a[3] != 0,
            ),
            _ => unreachable!("rlimit ABI"),
        };
        // Copy input first, including when old/new overlap or pid is missing.
        let next = if read_new {
            let space = self.slots[caller]
                .as_ref()
                .expect("rlimit caller")
                .space
                .as_ref()
                .expect("live caller");
            let mut raw = [0; 16];
            space
                .copy_from_user(new_ptr, &mut raw)
                .map_err(|_| -14i64)?;
            Some(Limit::from_bytes(raw))
        } else {
            None
        };
        let target = if pid == 0 {
            caller
        } else {
            self.slots
                .iter()
                .position(|t| {
                    t.as_ref()
                        .is_some_and(|t| i64::from(t.pid.get()) == i64::from(pid))
                })
                .ok_or_else(|| {
                    if self
                        .table
                        .supervisor()
                        .is_some_and(|s| i64::from(s.get()) == i64::from(pid))
                    {
                        -95i64
                    } else {
                        -3
                    }
                })?
        };
        // All user tasks currently have the same immutable root credentials.
        // Zombie metadata remains present after its Files/VM have been dropped.
        let old = match resource {
            7 => self.slots[target]
                .as_ref()
                .expect("rlimit target")
                .nofile
                .get(),
            2 => Limit {
                soft: gensokyo::mm::user::MAX_HEAP_BYTES as u64,
                hard: gensokyo::mm::user::MAX_HEAP_BYTES as u64,
            },
            3 => Limit {
                soft: gensokyo::elf::USER_STACK_BYTES,
                hard: gensokyo::elf::USER_STACK_BYTES,
            },
            4 | 8 => Limit { soft: 0, hard: 0 },
            6 => Limit {
                soft: MAX_LIVE_PROCESSES as u64,
                hard: MAX_LIVE_PROCESSES as u64,
            },
            9 => {
                let n =
                    (gensokyo::mm::user::USER_VA_END - gensokyo::mm::user::USER_VA_START) as u64;
                Limit { soft: n, hard: n }
            }
            0 | 1 | 5 | 10..=15 => Limit {
                soft: u64::MAX,
                hard: u64::MAX,
            },
            _ => return Err(-22),
        };
        if let Some(next) = next {
            next.validate()?;
            if resource == 7 {
                self.slots[target]
                    .as_mut()
                    .expect("rlimit target")
                    .nofile
                    .set(next)?;
            } else if next != old {
                return Err(-1);
            }
        }
        if write_old {
            let space = self.slots[caller]
                .as_ref()
                .expect("rlimit caller")
                .space
                .as_ref()
                .expect("live caller");
            space
                .copy_to_user(old_ptr, &old.bytes())
                .map_err(|_| -14i64)?;
        }
        Ok(())
    }

    fn service_random(
        &mut self,
        index: usize,
        request: crate::syscall::ThreadRequest,
        context: Option<UserContext>,
    ) {
        let task = self.slots[index].as_mut().expect("random caller");
        if let Some(context) = context {
            task.context = Some(context);
        }
        let a = request.args;
        match gensokyo::random_io::getrandom(
            task.space.as_mut().expect("random space"),
            &mut crate::entropy::Stream,
            a[0],
            a[1],
            a[2] as u32,
        ) {
            gensokyo::random_io::Read::Complete(value) => {
                task.context
                    .as_mut()
                    .expect("random continuation")
                    .set_return(value as usize);
                task.state = State::Ready;
            }
            gensokyo::random_io::Read::Wait => task.state = State::RandomWaiting(request),
        }
    }

    fn futex_key(
        &self,
        index: usize,
        uaddr: usize,
        private: bool,
    ) -> Result<gensokyo::futex::Key, i64> {
        if !uaddr.is_multiple_of(4) {
            return Err(-22);
        }
        let task = self.slots[index].as_ref().expect("futex caller");
        let space = task.space.as_ref().expect("live futex space");
        space.check_readable(uaddr, 4).map_err(|_| -14)?;
        let mapping = space.mapping_at(uaddr).ok_or(-14)?;
        if !mapping.permissions.user || mapping.permissions.device || !mapping.permissions.read {
            return Err(-14);
        }
        Ok(if private {
            gensokyo::futex::Key::Private {
                pid: task.pid,
                incarnation: task.incarnation,
                address: uaddr,
            }
        } else {
            gensokyo::futex::Key::Shared(mapping.physical)
        })
    }

    fn service_futex(
        &mut self,
        index: usize,
        request: crate::syscall::ThreadRequest,
        mut context: UserContext,
    ) {
        use gensokyo::futex::Command;
        let a = request.args;
        let result = (|| -> Result<Option<i64>, i64> {
            let command =
                gensokyo::futex::decode(a[1] as u32 as i32, a[2] as u32 as i32, a[5] as u32)?;
            match command {
                Command::Wait {
                    private,
                    bitset,
                    absolute_timeout,
                } => {
                    let deadline = {
                        let space = self.slots[index]
                            .as_ref()
                            .expect("futex wait caller")
                            .space
                            .as_ref()
                            .expect("live futex wait space");
                        crate::syscall::futex_deadline(a[3], absolute_timeout, space)?
                    };
                    let key = self.futex_key(index, a[0], private)?;
                    let mut raw = [0u8; 4];
                    self.slots[index]
                        .as_ref()
                        .expect("futex read caller")
                        .space
                        .as_ref()
                        .expect("live futex read space")
                        .copy_from_user(a[0], &mut raw)
                        .map_err(|_| -14)?;
                    if u32::from_le_bytes(raw) != a[2] as u32 {
                        return Ok(Some(-11));
                    }
                    if deadline.is_some_and(|d| crate::arch::time::ticks() >= d) {
                        return Ok(Some(-110));
                    }
                    let sequence = self.futex_seq;
                    self.futex_seq = self.futex_seq.wrapping_add(1);
                    let task = self.slots[index].as_mut().expect("futex park caller");
                    task.state = State::FutexWaiting {
                        key,
                        bitset,
                        deadline,
                        sequence,
                    };
                    Ok(None)
                }
                Command::Wake {
                    private,
                    count,
                    bitset,
                } => {
                    let key = self.futex_key(index, a[0], private)?;
                    let mut woken = 0usize;
                    while woken < count {
                        let next_slot = self
                            .slots
                            .iter()
                            .enumerate()
                            .filter_map(|(slot_idx, slot)| match slot.as_ref()?.state {
                                State::FutexWaiting {
                                    key: wait_key,
                                    bitset: wait_bitset,
                                    sequence,
                                    ..
                                } if wait_key == key && (wait_bitset & bitset) != 0 => {
                                    Some((sequence, slot_idx))
                                }
                                _ => None,
                            })
                            .min_by_key(|&(sequence, _)| sequence)
                            .map(|(_, slot_idx)| slot_idx);
                        let Some(wake_index) = next_slot else {
                            break;
                        };
                        let woken_task = self.slots[wake_index].as_mut().expect("woken futex task");
                        woken_task
                            .context
                            .as_mut()
                            .expect("woken futex continuation")
                            .set_return(0);
                        woken_task.state = State::Ready;
                        woken += 1;
                    }
                    Ok(Some(woken as i64))
                }
            }
        })();
        match result {
            Ok(Some(value)) => context.set_return(value as usize),
            Ok(None) => {}
            Err(error) => context.set_return(error as usize),
        }
        self.slots[index].as_mut().expect("futex task").context = Some(context);
    }

    fn reap_orphans(&mut self) {
        for index in 0..self.slots.len() {
            let orphan = self.slots[index].as_ref().is_some_and(|task| {
                matches!(task.state, State::Zombie(_))
                    && self.table.lookup(task.pid).is_some_and(|id| {
                        id.parent().is_none() || id.parent() == self.table.supervisor()
                    })
            });
            if orphan {
                self.reap(index);
            }
        }
    }

    fn complete_wait(&mut self, parent_index: usize, request: Wait) {
        let started = crate::arch::time::ticks();
        let parent_pid = self.slots[parent_index]
            .as_ref()
            .expect("waiting parent")
            .pid;
        let mut has_child = false;
        let mut zombie = None;
        for (index, task) in self.slots.iter().enumerate() {
            let Some(task) = task else {
                continue;
            };
            if !self.table.is_child_of(task.pid, parent_pid)
                || !match request.target {
                    WaitTarget::Any => true,
                    WaitTarget::Pid(pid) => task.pid.get() == pid,
                    WaitTarget::Group(group) => self
                        .table
                        .lookup(task.pid)
                        .is_some_and(|id| id.group().get() == group),
                }
            {
                continue;
            }
            has_child = true;
            if let State::Zombie(status) = task.state {
                zombie = Some((index, task.pid, status));
                break;
            }
        }
        let result = if let Some((index, pid, status)) = zombie {
            // Linux wait4 consumes the zombie in do_wait before put_user can
            // fail. An EFAULT on status does not make the child waitable again.
            let child_usage = self.slots[index].as_ref().expect("waited zombie").usage;
            self.reap(index);
            self.slots[parent_index]
                .as_mut()
                .expect("waiting parent")
                .usage
                .waited(child_usage);
            let parent = self.slots[parent_index].as_ref().expect("waiting parent");
            let space = parent.space.as_ref().expect("live parent space");
            let result = (|| {
                // Linux copies status before rusage, after consuming the
                // zombie and transferring its accounting regardless of EFAULT.
                if request.status != 0 {
                    space
                        .copy_to_user(request.status, &status.to_le_bytes())
                        .map_err(|_| crate::syscall::ERRNO_EFAULT)?;
                }
                if request.rusage != 0 {
                    let (frequency, _) = crate::arch::time::CLOCK
                        .accounting_time()
                        .map_err(|_| -5i64)?;
                    let bytes = child_usage.wait4_rusage(frequency)?;
                    space
                        .copy_to_user(request.rusage, &bytes)
                        .map_err(|_| crate::syscall::ERRNO_EFAULT)?;
                }
                Ok(pid.get() as i64)
            })();
            Some(result.unwrap_or_else(|error| error))
        } else if !has_child {
            Some(-10) // Linux ECHILD; never block without an eligible child.
        } else if request.nohang {
            Some(0)
        } else {
            None
        };
        if let Some(result) = result {
            let parent = self.slots[parent_index].as_mut().expect("waiting parent");
            parent
                .context
                .as_mut()
                .expect("saved wait continuation")
                .set_return(result as usize);
            parent.state = State::Ready;
            parent.usage.own.add(gensokyo::task::accounting::Cpu {
                user: 0,
                system: crate::arch::time::ticks().saturating_sub(started),
            });
        }
    }

    fn wake_waiters(&mut self) {
        for index in 0..self.slots.len() {
            let request = self.slots[index]
                .as_ref()
                .and_then(|task| match task.state {
                    State::Waiting(request) => Some(request),
                    _ => None,
                });
            if let Some(request) = request {
                self.complete_wait(index, request);
            }
        }
    }

    fn fork(
        &mut self,
        parent_index: usize,
        stack: usize,
        flags: usize,
        parent_tid: usize,
        child_tid: usize,
        kernel: &KernelPaging<'_, '_>,
    ) {
        let free = self.slots.iter().position(Option::is_none);
        let parent_frames = self.slots[parent_index]
            .as_ref()
            .and_then(|t| t.space.as_ref())
            .map_or(0, UserAddressSpace::pool_free_frames);
        let (result, fail) = if let Some(index) = free {
            let parent = self.slots[parent_index].as_ref().expect("forking parent");
            if flags & crate::syscall::CLONE_PARENT_SETTID != 0
                && parent
                    .space
                    .as_ref()
                    .expect("live parent space")
                    .check_writable(parent_tid, 4)
                    .is_err()
            {
                (-14, Some(ForkFailKind::TidFault))
            } else {
                let (tables, store) = kernel.kernel_half();
                match parent.signals.fork_copy() {
                    Err(error) => (error, Some(ForkFailKind::Signal)),
                    Ok(signals) => match parent.files.as_ref().expect("live files").fork_copy() {
                        Err(error) => (error, Some(ForkFailKind::Files)),
                        Ok(files) => match parent
                            .space
                            .as_ref()
                            .expect("live parent space")
                            .fork_copy(tables, store)
                        {
                            Ok(space) => match self.table.spawn(Some(parent.pid)) {
                                Ok(identity) => {
                                    let pid_bytes = identity.pid().get().to_le_bytes();
                                    let child_tid_ok = flags & crate::syscall::CLONE_CHILD_SETTID
                                        == 0
                                        || (space.check_writable(child_tid, 4).is_ok()
                                            && space.copy_to_user(child_tid, &pid_bytes).is_ok());
                                    let parent_tid_ok = child_tid_ok
                                        && (flags & crate::syscall::CLONE_PARENT_SETTID == 0
                                            || parent
                                                .space
                                                .as_ref()
                                                .expect("live parent space")
                                                .copy_to_user(parent_tid, &pid_bytes)
                                                .is_ok());
                                    if !parent_tid_ok {
                                        self.table
                                            .exit(identity.pid())
                                            .expect("roll back failed tid spawn");
                                        drop(space);
                                        drop(files);
                                        drop(signals);
                                        (-14, Some(ForkFailKind::TidFault))
                                    } else {
                                        let mut context =
                                            parent.context.expect("saved fork continuation");
                                        context.set_return(0);
                                        if stack != 0 {
                                            context.set_stack_pointer(stack);
                                        }
                                        let mut thread = gensokyo::task::thread::ThreadState::new();
                                        if flags & crate::syscall::CLONE_CHILD_CLEARTID != 0 {
                                            thread.set_tid_address(child_tid);
                                        }
                                        crate::arch::paging::flush_instructions();
                                        let free_after = space.pool_free_frames();
                                        self.slots[index] = Some(Task {
                                            pid: identity.pid(),
                                            incarnation: self.children + 1,
                                            comm: parent.comm,
                                            space: Some(space),
                                            context: Some(context),
                                            started: true,
                                            state: State::Ready,
                                            files: Some(files),
                                            thread,
                                            signals,
                                            signal_frames: parent.signal_frames,
                                            // Interval timers are not inherited by fork.
                                            #[cfg(feature = "disk-suite")]
                                            real_timer: Default::default(),
                                            nofile: parent.nofile,
                                            usage: Default::default(),
                                        });
                                        self.children += 1;
                                        self.fork_frames.record(parent_frames, free_after);
                                        (identity.pid().get() as i64, None)
                                    }
                                }
                                Err(
                                    gensokyo::task::SpawnError::TableFull
                                    | gensokyo::task::SpawnError::NoFreeProcessId,
                                ) => (-11, Some(ForkFailKind::Capacity)),
                                Err(error) => panic!("fork lost its live parent: {:?}", error),
                            },
                            Err(gensokyo::mm::user::UserError::NoFrames) => {
                                (-12, Some(ForkFailKind::DataFrames))
                            }
                            Err(gensokyo::mm::user::UserError::OutOfMemory) => {
                                (-12, Some(ForkFailKind::VmMetadata))
                            }
                            Err(gensokyo::mm::user::UserError::Page(
                                gensokyo::mm::paging::PageError::NoFrames,
                            )) => (-12, Some(ForkFailKind::TableFrames)),
                            Err(gensokyo::mm::user::UserError::Page(
                                gensokyo::mm::paging::PageError::OutOfMemory,
                            )) => (-12, Some(ForkFailKind::TableMetadata)),
                            Err(error) => panic!(
                                "fork encountered an address-space invariant failure: {:?}",
                                error
                            ),
                        },
                    },
                }
            }
        } else {
            (-11, Some(ForkFailKind::Capacity))
        };
        if let Some(kind) = fail {
            self.record_fork_failure(kind, parent_frames);
        }
        let parent = self.slots[parent_index].as_mut().expect("forking parent");
        parent
            .context
            .as_mut()
            .expect("saved fork continuation")
            .set_return(result as usize);
        parent.state = State::Ready;
    }

    fn stop(&mut self, index: usize, end: UserEnd) {
        let task = self.slots[index].as_mut().expect("stopping task");
        if task.pid == self.root {
            self.root_end = Some(end);
        }
        let status = match end {
            UserEnd::Faulted(f)
                if task
                    .space
                    .as_ref()
                    .is_some_and(|s| s.file_eof_fault(f.fault_address)) =>
            {
                7
            }
            _ => wait_status(end),
        };
        task.finish_thread();
        if let Some(space) = task.space.take() {
            task.usage
                .observe_resident_peak(space.peak_resident_pages());
            self.refused_breaks = self.refused_breaks.saturating_add(space.refused_breaks());
            drop(space);
        }
        task.context = None;
        task.signal_frames = [0; 4];
        task.signals.clear();
        drop(task.files.take());
        task.state = State::Zombie(status);
        // Parent exit and PID reaping are distinct transitions.
        self.table.orphan_children(task.pid);
    }
}

pub(crate) fn wait_status(end: UserEnd) -> i32 {
    match end {
        UserEnd::Exited(code) => ((code as u32 & 0xff) << 8) as i32,
        UserEnd::Signaled(signal) => i32::from(signal),
        #[cfg(target_arch = "riscv64")]
        UserEnd::Faulted(fault) => match fault.cause {
            2 => 4,
            3 => 5,
            0 | 4 | 6 => 7,
            _ => 11,
        },
        #[cfg(target_arch = "loongarch64")]
        UserEnd::Faulted(fault) => match fault.cause {
            13..=17 => 4,
            12 => 5,
            8 | 9 => 7,
            _ => 11,
        },
        #[cfg(feature = "disk-suite")]
        UserEnd::TimedOut { .. } => 9,
    }
}

/// Fresh image entry and the bootstrap's already resolved initial directory.
pub struct Entry<'a> {
    pub pc: usize,
    pub stack: usize,
    pub cwd: &'a [u8],
    pub name: &'a [u8],
}

fn filesystem_view<'a>(
    filesystem: &'a mut Option<&mut ReadOnlyProc<'_>>,
) -> Option<&'a mut dyn crate::file::FileSystem> {
    filesystem
        .as_deref_mut()
        .map(|proc| proc as &mut dyn crate::file::FileSystem)
}

/// Run a family under the existing absolute budget. The filesystem remains
/// exclusively borrowed by the bootstrap across all inactive-root file events.
pub fn run<'pool, 'storage>(
    space: UserAddressSpace<'pool, 'storage>,
    root: ProcessId,
    table: &mut TaskTable,
    kernel: &KernelPaging<'_, '_>,
    resources: (
        &'pool gensokyo::mm::owned::FramePool<'storage>,
        &'pool gensokyo::mm::phys::IdentityRam,
    ),
    entry: Entry<'_>,
    mut filesystem: Option<&mut ReadOnlyProc<'_>>,
) -> Result<FamilyResult, &'static str> {
    let (pool, ram) = resources;
    let open_files = match gensokyo::fd::OpenFiles::new() {
        Ok(pool) => pool,
        Err(_) => {
            table.exit(root).expect("owned root identity");
            return Err("no open-file pool memory");
        }
    };
    let files = match crate::file::Files::initial(
        &open_files,
        entry.cwd,
        &mut filesystem_view(&mut filesystem),
    ) {
        Ok(files) => files,
        Err(_) => {
            table.exit(root).expect("owned root identity");
            return Err("no initial file state memory");
        }
    };
    let mut family = Family {
        table,
        pool,
        slots: Vec::new(),
        root,
        root_end: None,
        resumptions: 0,
        refused_breaks: 0,
        children: 0,
        reaped: 0,
        file_blocks: 0,
        futex_seq: 0,
        fork_failures: ForkFailures::default(),
        fork_frames: ForkFrames::default(),
    };
    family
        .slots
        .try_reserve_exact(MAX_LIVE_PROCESSES)
        .map_err(|_| "no process slots memory")?;
    family.slots.resize_with(MAX_LIVE_PROCESSES, || None);
    family.slots[0] = Some(Task {
        pid: root,
        incarnation: 0,
        comm: ProcComm::from_path(entry.name),
        space: Some(space),
        context: None,
        started: false,
        state: State::Ready,
        files: Some(files),
        thread: gensokyo::task::thread::ThreadState::new(),
        signals: gensokyo::task::signal::SignalState::new(),
        signal_frames: [0; 4],
        #[cfg(feature = "disk-suite")]
        real_timer: Default::default(),
        nofile: Default::default(),
        usage: Default::default(),
    });
    let mut cursor = 0usize;
    // A syscall event is an ownership boundary, not necessarily a voluntary
    // scheduling point. Bound consecutive completed calls to avoid both
    // excessive interleaving/context switches and syscall-loop starvation.
    const CALL_QUANTUM: usize = 16;
    let mut completed_calls = 0usize;
    loop {
        #[cfg(feature = "disk-suite")]
        if let Some(end) = crate::arch::watchdog::expired() {
            // The external case budget bounds the whole family, including
            // orphan work. Drop all owned spaces/IDs only on the kernel root.
            return Ok(family.result(end));
        }
        family.wake_waiters();
        family.reap_orphans();
        // Complete timed sleeps and deliver default signals before the next
        // U entry. A fatal signal wins over reentry even when a sleep is due.
        let now = crate::arch::time::ticks();
        for index in 0..family.slots.len() {
            let signal = family.slots[index].as_mut().and_then(|task| {
                if matches!(task.state, State::Zombie(_)) {
                    None
                } else {
                    #[cfg(feature = "disk-suite")]
                    if task.real_timer.take_due(now) {
                        task.signals.raise_alarm();
                    }
                    if matches!(task.state, State::ClockSleeping(sleep) if now >= sleep.deadline) {
                        task.state = State::Ready;
                    }
                    if matches!(
                        task.state,
                        State::FutexWaiting {
                            deadline: Some(deadline),
                            ..
                        } if now >= deadline
                    ) {
                        task.context
                            .as_mut()
                            .expect("futex timeout continuation")
                            .set_return((-110i64) as usize);
                        task.state = State::Ready;
                    }
                    // Linux poll gives a ready descriptor priority over an
                    // interrupted result. A signal still runs before U entry.
                    task.check_poll_ready(now);
                    let signal = task.deliver_pending(now);
                    if signal.is_none()
                        && matches!(task.state, State::Polling { timeout: Some(t), .. } if now >= t.deadline)
                    {
                        task.finish_poll(Ok(0), now);
                        // Restoring the old mask can make an earlier signal
                        // deliverable. Its handler must see the timeout's 0.
                        return task.deliver_pending(now);
                    }
                    signal
                }
            });
            if let Some(signal) = signal {
                family.stop(index, UserEnd::Signaled(signal));
            }
        }
        // No user references or FD-pool borrows survive a failed attempt.
        // Retry owned requests on the kernel root; never reexecute ecall or
        // advance its already-saved sepc a second time. Private mm means each
        // blocked caller's iovec table stays frozen while other tasks run.
        for index in 0..family.slots.len() {
            let request = family.slots[index]
                .as_ref()
                .and_then(|task| match task.state {
                    State::FileWaiting(request) => Some(request),
                    _ => None,
                });
            if let Some(request) = request {
                let started = crate::arch::time::ticks();
                family.service_file(index, &open_files, &mut filesystem, request, None);
                if family.slots[index].as_ref().is_some_and(|t| {
                    !matches!(t.state, State::FileWaiting(_) | State::RandomWaiting(_))
                }) {
                    family.slots[index]
                        .as_mut()
                        .expect("file retry task")
                        .usage
                        .own
                        .add(gensokyo::task::accounting::Cpu {
                            user: 0,
                            system: crate::arch::time::ticks().saturating_sub(started),
                        });
                }
            }
        }
        // An unseeded ordinary read waits with only an owned continuation,
        // never a source/user borrow. Existing family budget/SIGKILL can stop it.
        for index in 0..family.slots.len() {
            let request = family.slots[index].as_ref().and_then(|t| match t.state {
                State::RandomWaiting(r) => Some(r),
                _ => None,
            });
            if let Some(request) = request {
                let started = crate::arch::time::ticks();
                family.service_random(index, request, None);
                if family.slots[index].as_ref().is_some_and(|t| {
                    !matches!(t.state, State::FileWaiting(_) | State::RandomWaiting(_))
                }) {
                    family.slots[index]
                        .as_mut()
                        .expect("random retry task")
                        .usage
                        .own
                        .add(gensokyo::task::accounting::Cpu {
                            user: 0,
                            system: crate::arch::time::ticks().saturating_sub(started),
                        });
                }
            }
        }
        if family.slots.iter().all(Option::is_none) {
            break;
        }
        let index = (0..family.slots.len())
            .map(|offset| (cursor + offset) % family.slots.len())
            .find(|&index| {
                family.slots[index]
                    .as_ref()
                    .is_some_and(|task| matches!(task.state, State::Ready))
            });
        let Some(index) = index else {
            // Every task can be blocked. Kernel IRQs stay disabled, so poll
            // wait conditions, sleep deadlines and the budget at the loop head.
            core::hint::spin_loop();
            continue;
        };
        cursor = (index + 1) % family.slots.len();
        #[cfg(feature = "disk-suite")]
        {
            let earliest = family
                .slots
                .iter()
                .flatten()
                .filter(|task| !matches!(task.state, State::Zombie(_)))
                .filter_map(|task| task.real_timer.deadline())
                .min();
            let current = family.slots[index].as_ref().expect("ready task");
            let current_fatal = current
                .real_timer
                .deadline()
                .filter(|_| current.signals.alarm_terminates());
            crate::arch::watchdog::publish_alarm(earliest, current_fatal);
        }
        let (space_pointer, context, pid) = {
            let task = family.slots[index].as_mut().expect("ready task");
            let context = task.context.take();
            assert!(context.is_some() || (!task.started && task.pid == root));
            task.started = true;
            (
                task.space.as_mut().expect("ready space") as *mut UserAddressSpace<'_, '_>,
                context,
                task.pid,
            )
        };
        let identity = *family.table.lookup(pid).expect("reserved running identity");
        gensokyo::task::current::publish(identity);
        // SAFETY: slots do not mutate while U runs, space/context stay live,
        // the single hart is in non-interruptible S mode, and the slice APIs
        // clear all active borrows and restore kernel roots before return.
        crate::cpu::begin();
        let event = if let Some(context) = context {
            family.resumptions = family.resumptions.saturating_add(1);
            unsafe { user::resume_user(space_pointer, kernel.kernel_half().0.roots(), &context) }
        } else {
            unsafe {
                user::enter_user_slice(
                    space_pointer,
                    kernel.kernel_half().0.roots(),
                    entry.pc,
                    entry.stack,
                    0,
                )
            }
        };
        user_identity_clear();
        match event {
            UserEvent::Process {
                mut context,
                request,
            } => {
                let pid = family.slots[index].as_ref().expect("process caller").pid;
                let [target, group] = request.args;
                let value = match request.number {
                    129 => family.kill(pid, target, group),
                    154 => family
                        .table
                        .setpgid(pid, target, group)
                        .map_or_else(|e| e, |_| 0),
                    155 | 156 => {
                        let target = if target == 0 {
                            Some(pid)
                        } else {
                            ProcessId::try_from(target as u32).ok()
                        };
                        target
                            .and_then(|p| family.table.lookup(p))
                            .map_or(-3, |id| {
                                i64::from(
                                    if request.number == 155 {
                                        id.group()
                                    } else {
                                        id.session()
                                    }
                                    .get(),
                                )
                            })
                    }
                    157 => family
                        .table
                        .setsid(pid)
                        .map_or_else(|e| e, |p| i64::from(p.get())),
                    _ => unreachable!("decoded process request"),
                };
                context.set_return(value as usize);
                let caller = family.slots[index].as_mut().expect("process caller");
                if !matches!(caller.state, State::Zombie(_)) {
                    caller.context = Some(context);
                }
            }
            UserEvent::Thread {
                mut context,
                request,
            } if matches!(
                request.number,
                crate::syscall::SYS_NANOSLEEP | crate::syscall::SYS_CLOCK_NANOSLEEP
            ) =>
            {
                let task = family.slots[index].as_mut().expect("clock sleep caller");
                let space = task.space.as_ref().expect("live space");
                let value = match crate::syscall::sleep_request(request, space) {
                    Ok(sleep) => {
                        if sleep.deadline > crate::arch::time::ticks() {
                            task.state = State::ClockSleeping(sleep);
                        }
                        0
                    }
                    Err(error) => error,
                };
                // The saved PC is already past the syscall. A future sleep
                // retains an owned deadline and optional user address only.
                context.set_return(value as usize);
                task.context = Some(context);
            }
            UserEvent::Thread {
                mut context,
                request,
            } if request.number == 221 => {
                family.refresh_proc(&mut filesystem);
                let mut view = filesystem_view(&mut filesystem);
                let task = family.slots[index].as_mut().expect("exec caller");
                let replacement = (|| {
                    let mut input = gensokyo::exec::Input::capture(
                        task.space.as_ref().expect("old mm"),
                        request.args[0],
                        request.args[1],
                        request.args[2],
                    )?;
                    let files = task.files.as_ref().expect("exec files");
                    let path = files.resolve_path(
                        &mut view,
                        gensokyo::exec::copy_bytes(&input.path)?,
                        -100,
                    )?;
                    let (node, file_len) = resolve_exec_image(&mut view, files, &path, &mut input)?;
                    let options = crate::user_elf::RunOptions::named(&input.path);
                    crate::user_elf::prepare_image(
                        pool,
                        ram,
                        kernel,
                        crate::user_elf::ImageSource::File { node, file_len },
                        &options,
                        &mut view,
                        Some(&input),
                    )
                    .map_err(exec_load_error)
                    .map(|image| (image, ProcComm::from_path(&path)))
                })();
                match replacement {
                    Err(error) => {
                        context.set_return(error as usize);
                        task.context = Some(context);
                    }
                    Ok((image, comm)) => {
                        // No fallible operations beyond this boundary. Old mm remains
                        // owned until the complete candidate exists; roots/active borrow
                        // were restored before this event. Never return to old PC.
                        task.finish_thread();
                        task.thread = gensokyo::task::thread::ThreadState::new();
                        task.files.as_mut().expect("exec files").close_exec();
                        task.signals.exec_reset();
                        task.signal_frames = [0; 4];
                        let old = task.space.replace(image.space).expect("old exec mm");
                        task.usage.observe_resident_peak(old.peak_resident_pages());
                        family.refused_breaks =
                            family.refused_breaks.saturating_add(old.refused_breaks());
                        drop(old);
                        task.context = Some(UserContext::fresh(image.entry, image.stack));
                        task.comm = comm;
                        family.table.mark_exec(task.pid);
                    }
                }
            }
            UserEvent::Thread { context, request }
                if request.number == crate::syscall::SYS_FUTEX =>
            {
                family.service_futex(index, request, context);
            }
            UserEvent::Thread { context, request } if request.number == 278 => {
                family.service_random(index, request, Some(context));
            }
            UserEvent::Thread {
                mut context,
                request,
            } => {
                let a = request.args;
                let value = match request.number {
                    153 => {
                        let task = family.slots[index].as_ref().expect("times caller");
                        let result = (|| {
                            let (frequency, elapsed) = crate::arch::time::CLOCK
                                .accounting_time()
                                .map_err(|_| -5i64)?;
                            let value = gensokyo::task::accounting::abi_ticks(elapsed, frequency)?;
                            if a[0] != 0 {
                                let raw = task.usage.tms(crate::cpu::snapshot(), frequency)?;
                                let space = task.space.as_ref().expect("times space");
                                space.check_writable(a[0], raw.len()).map_err(|_| -14i64)?;
                                space.copy_to_user(a[0], &raw).map_err(|_| -14i64)?;
                            }
                            Ok(value)
                        })();
                        result.unwrap_or_else(|e| e)
                    }
                    crate::syscall::SYS_SYSINFO => {
                        let result = (|| {
                            let (seconds, nanos) = crate::arch::time::CLOCK
                                .now_timespec_signed()
                                .map_err(crate::syscall::clock_error)?;
                            let uptime = seconds.checked_add(i64::from(nanos != 0)).ok_or(-75)?;
                            let raw = gensokyo::sysinfo::encode(
                                uptime,
                                pool.total_frames(),
                                pool.free_frames(),
                                family.table.live_count(),
                            )
                            .ok_or(-75)?;
                            let space = family.slots[index]
                                .as_ref()
                                .expect("sysinfo caller")
                                .space
                                .as_ref()
                                .expect("sysinfo space");
                            space.check_writable(a[0], raw.len()).map_err(|_| -14)?;
                            space.copy_to_user(a[0], &raw).map_err(|_| -14)?;
                            Ok(0)
                        })();
                        result.unwrap_or_else(|error| error)
                    }
                    crate::syscall::SYS_GETRUSAGE => {
                        let task = family.slots[index].as_ref().expect("getrusage caller");
                        let space = task.space.as_ref().expect("getrusage space");
                        let result = (|| {
                            let (frequency, _) = crate::arch::time::CLOCK
                                .accounting_time()
                                .map_err(|_| -5i64)?;
                            // Snapshotting the active interval does not commit it.
                            // finish() still folds it into the caller exactly once.
                            let bytes = task.usage.getrusage(
                                a[0] as u32 as i32,
                                crate::cpu::snapshot(),
                                space.peak_resident_pages(),
                                frequency,
                            )?;
                            space
                                .copy_to_user(a[1], &bytes)
                                .map_err(|_| crate::syscall::ERRNO_EFAULT)?;
                            Ok(0)
                        })();
                        result.unwrap_or_else(|e| e)
                    }
                    96 => {
                        let task = family.slots[index].as_mut().expect("thread caller");
                        task.thread.set_tid_address(a[0]);
                        task.pid.get() as i64
                    }
                    99 => {
                        if family.slots[index]
                            .as_mut()
                            .expect("thread caller")
                            .thread
                            .set_robust_list(a[0], a[1])
                        {
                            0
                        } else {
                            -22
                        }
                    }
                    100 => {
                        let pid = a[0] as u32 as i32;
                        let own = family.slots[index]
                            .as_ref()
                            .expect("thread caller")
                            .pid
                            .get();
                        let target = if pid == 0 {
                            Some(own)
                        } else if pid > 0 {
                            Some(pid as u32)
                        } else {
                            None
                        };
                        let head = target
                            .and_then(|pid| {
                                family.slots.iter().flatten().find(|t| t.pid.get() == pid)
                            })
                            .map(|t| t.thread.robust_head());
                        match head {
                            None => -3,
                            Some(head) => {
                                let space = family.slots[index]
                                    .as_ref()
                                    .expect("thread caller")
                                    .space
                                    .as_ref()
                                    .expect("live space");
                                // Linux writes len first; a later bad head_ptr
                                // may fail after that successful user store.
                                if space
                                    .copy_to_user(
                                        a[2],
                                        &(gensokyo::task::thread::ROBUST_HEAD_BYTES as u64)
                                            .to_le_bytes(),
                                    )
                                    .is_err()
                                    || space
                                        .copy_to_user(a[1], &(head as u64).to_le_bytes())
                                        .is_err()
                                {
                                    -14
                                } else {
                                    0
                                }
                            }
                        }
                    }
                    123 => {
                        let pid = a[0] as u32 as i32;
                        let caller_pid = family.slots[index]
                            .as_ref()
                            .expect("affinity caller")
                            .pid
                            .get();
                        let valid_pid = if pid == 0 || pid as u32 == caller_pid {
                            true
                        } else if pid > 0 {
                            family.slots.iter().flatten().any(|t| {
                                t.pid.get() == pid as u32 && !matches!(t.state, State::Zombie(_))
                            })
                        } else {
                            false
                        };
                        if !valid_pid {
                            -3
                        } else if a[1] < 8 || !a[1].is_multiple_of(8) {
                            -22
                        } else {
                            let space = family.slots[index]
                                .as_ref()
                                .expect("affinity caller")
                                .space
                                .as_ref()
                                .expect("live space");
                            let mask = 1u64.to_le_bytes();
                            if space.check_writable(a[2], 8).is_err()
                                || space.copy_to_user(a[2], &mask).is_err()
                            {
                                -14
                            } else {
                                8
                            }
                        }
                    }
                    #[cfg(feature = "disk-suite")]
                    102 | 103 => {
                        let task = family.slots[index].as_mut().expect("timer caller");
                        let space = task.space.as_ref().expect("live space");
                        task.real_timer
                            .dispatch(request, space)
                            .map_or_else(|e| e, |_| 0)
                    }
                    163 | 164 | 261 => family.rlimit(index, request).map_or_else(|e| e, |_| 0),
                    _ => unreachable!("decoded thread request"),
                };
                context.set_return(value as usize);
                family.slots[index]
                    .as_mut()
                    .expect("thread continuation")
                    .context = Some(context);
            }
            UserEvent::Signal { context, request }
                if request.number == crate::syscall::SYS_RT_SIGRETURN =>
            {
                let task = family.slots[index].as_mut().expect("sigreturn caller");
                if task.sigreturn(context.stack_pointer()).is_err() {
                    family.stop(index, UserEnd::Signaled(SIGSEGV));
                }
            }
            UserEvent::Signal {
                mut context,
                request,
            } => {
                let task = family.slots[index].as_mut().expect("signal caller");
                let space = task.space.as_mut().expect("live space");
                let a = request.args;
                let value = match request.number {
                    134 => task
                        .signals
                        .rt_sigaction(space, a[0] as u32 as i32, a[1], a[2], a[3]),
                    135 => task
                        .signals
                        .rt_sigprocmask(space, a[0] as u32 as i32, a[1], a[2], a[3]),
                    _ => unreachable!("decoded signal request"),
                };
                context.set_return(value as usize);
                task.context = Some(context);
            }
            UserEvent::Memory {
                mut context,
                request,
            } => {
                family.refresh_proc(&mut filesystem);
                let mut view = filesystem_view(&mut filesystem);
                let task = family.slots[index].as_mut().expect("memory caller");
                let value = task.files.as_mut().expect("live file state").memory(
                    &mut view,
                    task.space.as_mut().expect("live space"),
                    request,
                );
                context.set_return(value as usize);
                task.context = Some(context);
            }
            UserEvent::File {
                mut context,
                request,
            } if matches!(
                request.number,
                crate::syscall::SYS_PSELECT6 | crate::syscall::SYS_PPOLL
            ) =>
            {
                let task = family.slots[index].as_mut().expect("poll caller");
                let result = task.start_poll(request).map_or_else(|e| e, |()| 0);
                context.set_return(result as usize);
                task.context = Some(context);
            }
            UserEvent::File { context, request } => {
                family.service_file(index, &open_files, &mut filesystem, request, Some(context));
            }
            UserEvent::Stopped(end) => {
                #[cfg(feature = "disk-suite")]
                if matches!(end, UserEnd::TimedOut { .. }) {
                    family.slots[index]
                        .as_mut()
                        .expect("timed caller")
                        .usage
                        .own
                        .add(crate::cpu::finish());
                    return Ok(family.result(end));
                }
                family.stop(index, end);
            }
            UserEvent::Yielded(context) => {
                family.slots[index].as_mut().expect("yielding task").context = Some(context);
            }
            UserEvent::Fork {
                context,
                stack,
                flags,
                parent_tid,
                child_tid,
            } => {
                family.slots[index].as_mut().expect("forking task").context = Some(context);
                family.fork(index, stack, flags, parent_tid, child_tid, kernel);
            }
            UserEvent::Wait {
                context,
                pid,
                status,
                rusage,
                nohang,
            } => {
                let task = family.slots[index].as_mut().expect("waiting task");
                task.context = Some(context);
                let target = if pid == -1 {
                    WaitTarget::Any
                } else if pid == 0 {
                    // Capture pgrp at syscall entry, not each later retry: a
                    // parent can change a blocked child's group meanwhile.
                    WaitTarget::Group(
                        family
                            .table
                            .lookup(task.pid)
                            .expect("wait identity")
                            .group()
                            .get(),
                    )
                } else if pid < -1 {
                    WaitTarget::Group((-pid) as u32)
                } else {
                    WaitTarget::Pid(pid as u32)
                };
                task.state = State::Waiting(Wait {
                    target,
                    status,
                    rusage,
                    nohang,
                });
            }
        }
        family.slots[index]
            .as_mut()
            .expect("accounted caller")
            .usage
            .own
            .add(crate::cpu::finish());
        if matches!(
            event,
            UserEvent::File { .. }
                | UserEvent::Process { .. }
                | UserEvent::Thread { .. }
                | UserEvent::Signal { .. }
                | UserEvent::Memory { .. }
        ) && family.slots[index]
            .as_ref()
            .is_some_and(|task| matches!(task.state, State::Ready))
        {
            completed_calls += 1;
            if completed_calls < CALL_QUANTUM {
                cursor = index;
            } else {
                completed_calls = 0;
            }
        } else {
            completed_calls = 0;
        }
    }
    let result = family.result(family.root_end.expect("family root ended"));
    drop(family);
    assert_eq!(
        open_files.live_descriptions(),
        0,
        "family leaked open files"
    );
    Ok(result)
}

/// Resolve script indirection before touching the candidate address space.
/// Each path uses the caller's cwd and the same permissions as a direct exec.
fn resolve_exec_image(
    view: &mut Option<&mut dyn crate::file::FileSystem>,
    files: &crate::file::Files<'_>,
    original_path: &[u8],
    input: &mut gensokyo::exec::Input,
) -> Result<(crate::file::Node, u64), i64> {
    use gensokyo::exec::{script_header, MAX_SCRIPT_DEPTH, SCRIPT_HEADER_BYTES};
    let (mut node, mut size) = open_exec_image(view, original_path)?;
    let mut header = [0; SCRIPT_HEADER_BYTES];
    for depth in 0..=MAX_SCRIPT_DEPTH {
        let len = size.min(SCRIPT_HEADER_BYTES as u64) as usize;
        let fs = view.as_deref_mut().ok_or(-2)?;
        if fs
            .read_at(&node, 0, &mut header[..len])
            .map_err(crate::file::fs_error)?
            != len
        {
            return Err(-5);
        }
        let Some(script) = script_header(&header[..len], size == len as u64)? else {
            return Ok((node, size));
        };
        if depth == MAX_SCRIPT_DEPTH {
            return Err(-40);
        }
        let path =
            files.resolve_path(view, gensokyo::exec::copy_bytes(script.interpreter)?, -100)?;
        (node, size) = open_exec_image(view, &path)?;
        input.redirect_script(&script, depth != 0)?;
    }
    unreachable!("script depth handled in loop")
}

/// Open and validate the executable node without reading the whole image into
/// the kernel heap; the loader streams headers and segments into user frames.
fn open_exec_image(
    fs: &mut Option<&mut dyn crate::file::FileSystem>,
    path: &[u8],
) -> Result<(crate::file::Node, u64), i64> {
    let fs = fs.as_deref_mut().ok_or(-2i64)?;
    let node = fs.lookup(path).map_err(crate::file::fs_error)?;
    if !node.is_regular() {
        return Err(-13);
    }
    let metadata = fs.metadata(&node).map_err(crate::file::fs_error)?.1;
    if metadata.mode & 0o111 == 0 {
        return Err(-13);
    }
    if metadata.mode & 0o6000 != 0 {
        return Err(-95);
    }
    if metadata.size == 0 || metadata.size > crate::user_elf::MAX_STREAMED_PROGRAM_BYTES {
        return Err(-8);
    }
    Ok((node, metadata.size))
}
fn exec_load_error(reason: &str) -> i64 {
    match reason {
        "interpreter path lookup failed" => -2,
        "interpreter path not directory" => -20,
        "interpreter path too long" => -36,
        "unsupported interpreter filesystem" => -95,
        "interpreter lookup I/O failed" => -5,
        "interpreter is not a regular file" => -13,
        "image read failed"
        | "short image read"
        | "interpreter read failed"
        | "short interpreter read"
        | "interpreter metadata failed" => -5,
        "interpreter permission denied" => -13,
        "unsupported interpreter credentials" => -95,
        "no startup entropy for interpreter" => -11,
        // Explicit adapter for the existing bootstrap loader's stable reasons;
        // no errno inferred from arbitrary diagnostic wording.
        "no ELF metadata memory"
        | "no image memory"
        | "no interpreter memory"
        | "no auxiliary vector memory"
        | "no exec vector memory"
        | "no user address space"
        | "no kernel half"
        | "segment not mapped"
        | "the page could not be mapped"
        | "stack page not mapped" => -12,
        _ => -8,
    }
}
