//! Bounded cooperative process and thread family, run by the bootstrap on one hart.
//!
//! All queue, address-space copying, wait writes, and thread creation happen
//! after a slice has restored kernel roots and cleared the active-space
//! borrow. Processes own user address spaces, open descriptors, and signal
//! actions; threads of one process share those process resources while owning
//! distinct register contexts, kernel stacks/TLS pointers, signal masks, and
//! thread-local robust futex state.

use alloc::vec::Vec;

use gensokyo::fs::procfs::{ProcComm, ProcKey, ProcState, ProcTask, ReadOnlyProc};
use gensokyo::futex::Key as FutexKey;
use gensokyo::mm::user::{SharedFutexPage, UserAddressSpace};
use gensokyo::task::{
    signal::{ChildExit, SIGCHLD, SIGCHLD_MASK, SIGINT, SIGPIPE, SIGSEGV},
    ProcessId, TaskTable, MAX_LIVE_PROCESSES, MAX_LIVE_THREADS,
};

use crate::arch::user::UserContext;
use crate::paging::KernelPaging;
use crate::user::{self, UserEnd, UserEvent};

const MAX_FAMILY_THREADS: usize = MAX_LIVE_PROCESSES + MAX_LIVE_THREADS;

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

#[derive(Clone, Copy)]
struct SignalWait {
    set: u64,
    info: usize,
    deadline: Option<u64>,
}

impl SignalWait {
    fn capture(args: [usize; 4], space: &UserAddressSpace<'_, '_>) -> Result<Self, i64> {
        use gensokyo::task::signal::SIGSET_BYTES;

        let [set, info, timeout, size] = args;
        if size != SIGSET_BYTES {
            return Err(crate::syscall::ERRNO_EINVAL);
        }
        let mut mask = [0; SIGSET_BYTES];
        space
            .copy_from_user(set, &mut mask)
            .map_err(|_| crate::syscall::ERRNO_EFAULT)?;
        Ok(Self {
            set: u64::from_le_bytes(mask),
            info,
            deadline: crate::syscall::signal_wait_deadline(timeout, space)?,
        })
    }
}

enum State<'pool, 'storage> {
    Ready,
    Waiting(Wait),
    SignalWaiting(SignalWait),
    FileWaiting(crate::syscall::FileRequest, Option<u64>),
    RandomWaiting(crate::syscall::ThreadRequest),
    ClockSleeping(crate::syscall::ClockSleep),
    FutexWaiting {
        key: FutexKey,
        lease: Option<SharedFutexPage<'pool, 'storage>>,
        bitset: u32,
        deadline: Option<u64>,
        sequence: u64,
    },
    Polling {
        fds: crate::poll::ReadyFds,
        timeout: Option<crate::syscall::ClockSleep>,
        saved_mask: Option<u64>,
    },
}

struct Process<'pool, 'storage, 'files> {
    tgid: ProcessId,
    incarnation: usize,
    futex_image: usize,
    membarrier: gensokyo::membarrier::Membarrier,
    shm_attaches: Vec<gensokyo::shm::ShmAttach>,
    comm: ProcComm,
    exec_path: Vec<u8>,
    space: Option<UserAddressSpace<'pool, 'storage>>,
    files: Option<crate::file::Files<'files>>,
    signals: gensokyo::task::signal::SignalState,
    #[cfg(feature = "disk-suite")]
    real_timer: crate::itimer::RealTimer,
    nofile: gensokyo::task::resource::NoFile,
    usage: gensokyo::task::accounting::Usage,
    live_threads: usize,
    zombie: Option<i32>,
}

struct FutexTarget<'pool, 'storage> {
    key: FutexKey,
    lease: Option<SharedFutexPage<'pool, 'storage>>,
}

struct Thread<'pool, 'storage> {
    tid: ProcessId,
    proc_idx: usize,
    context: Option<UserContext>,
    started: bool,
    state: State<'pool, 'storage>,
    thread: gensokyo::task::thread::ThreadState,
    signals: gensokyo::task::signal::ThreadSignals,
    /// Bounds nested delivery and ties sigreturn to this thread's live frames.
    /// Zero is a vacant slot, never a valid user frame address.
    signal_frames: [usize; 4],
    own_cpu: gensokyo::task::accounting::Cpu,
    sched_policy: i32,
    sched_priority: i32,
}

impl Thread<'_, '_> {
    fn start_poll(
        &mut self,
        process: &mut Process<'_, '_, '_>,
        request: crate::syscall::FileRequest,
    ) -> Result<(), i64> {
        let args = request.args;
        let space = process.space.as_mut().expect("poll caller space");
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
                process.nofile.soft(),
            )?)
        };
        let saved_mask = if mask_address == 0 {
            None
        } else {
            let old = self.signals.mask();
            let result = process.signals.rt_sigprocmask_for(
                &mut self.signals,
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

    fn check_poll_ready(
        &mut self,
        files: &crate::file::Files<'_>,
        space: &UserAddressSpace<'_, '_>,
        now: u64,
    ) {
        let State::Polling { fds, .. } = &mut self.state else {
            return;
        };
        let result = fds.scan(files);
        if result != Ok(0) {
            self.finish_poll(space, result, now);
        }
    }

    fn finish_poll(
        &mut self,
        space: &UserAddressSpace<'_, '_>,
        result: Result<usize, i64>,
        now: u64,
    ) {
        let State::Polling {
            fds,
            timeout,
            saved_mask,
        } = core::mem::replace(&mut self.state, State::Ready)
        else {
            unreachable!("finishing a nonpoll state");
        };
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

    // Run with the owning mm inactive, before ordinary signal delivery or
    // a return to user mode. A matching notification wins over the deadline.
    fn complete_signal_wait(&mut self, process: &mut Process<'_, '_, '_>, now: u64) {
        let State::SignalWaiting(wait) = self.state else {
            return;
        };
        let result = if let Some(signal) = process.signals.take_waited(&mut self.signals, wait.set)
        {
            let space = process.space.as_ref().expect("signal waiter space");
            // Linux dequeues the signal before a possible EFAULT on copyout.
            if wait.info != 0 && space.copy_to_user(wait.info, &signal.to_bytes()).is_err() {
                crate::syscall::ERRNO_EFAULT
            } else {
                i64::from(signal.number)
            }
        } else if wait.deadline.is_some_and(|deadline| now >= deadline) {
            -11 // EAGAIN
        } else {
            return;
        };
        self.context
            .as_mut()
            .expect("signal wait continuation")
            .set_return(result as usize);
        self.state = State::Ready;
    }

    fn deliver_pending(
        &mut self,
        proc_sig: &mut gensokyo::task::signal::SignalState,
        space: &mut UserAddressSpace<'_, '_>,
        now: u64,
    ) -> Option<u8> {
        proc_sig
            .take_default_fatal_for(&mut self.signals)
            .or_else(|| {
                self.deliver_caught(proc_sig, space, now)
                    .err()
                    .map(|()| SIGSEGV)
            })
    }

    fn deliver_caught(
        &mut self,
        proc_sig: &mut gensokyo::task::signal::SignalState,
        space: &mut UserAddressSpace<'_, '_>,
        now: u64,
    ) -> Result<(), ()> {
        let Some((action, info)) = proc_sig.caught_for(&self.signals) else {
            return Ok(());
        };
        let slot = self
            .signal_frames
            .iter_mut()
            .find(|base| **base == 0)
            .ok_or(())?;
        let mut context = self.context.ok_or(())?;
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
            State::Waiting(_) if action.flags & 0x1000_0000 != 0 => {
                // Linux SA_RESTART: re-execute the 4-byte ecall/syscall after sigreturn
                // with original argument registers preserved.
                context.pc = context.pc.wrapping_sub(4);
                None
            }
            State::Waiting(_)
            | State::SignalWaiting(_)
            | State::FileWaiting(..)
            | State::RandomWaiting(_)
            | State::FutexWaiting { .. } => Some(-4),
        };
        if let Some(value) = result {
            context.set_return(value as usize);
        }
        let (base, handler) =
            crate::signal_frame::enter(space, context, action.handler as usize, &info, frame_mask)
                .ok_or(())?;
        *slot = base;
        self.context = Some(handler);
        self.state = State::Ready;
        proc_sig.enter_handler_for(&mut self.signals, info.number, action);
        Ok(())
    }

    fn deliver_fault_signal(
        &mut self,
        proc_sig: &mut gensokyo::task::signal::SignalState,
        space: &mut UserAddressSpace<'_, '_>,
        context: UserContext,
        fault_address: usize,
    ) -> Result<(), ()> {
        let sig = gensokyo::task::signal::SIGSEGV;
        if self.signals.is_blocked(sig) {
            return Err(());
        }
        let action = proc_sig.action(sig);
        if matches!(
            action.handler,
            gensokyo::task::signal::SIG_DFL | gensokyo::task::signal::SIG_IGN
        ) {
            return Err(());
        }
        let slot = self
            .signal_frames
            .iter_mut()
            .find(|base| **base == 0)
            .ok_or(())?;
        let frame_mask = self.signals.mask();
        let info = gensokyo::task::signal::SignalInfo::fault(sig, fault_address);
        let (base, handler) =
            crate::signal_frame::enter(space, context, action.handler as usize, &info, frame_mask)
                .ok_or(())?;
        *slot = base;
        self.context = Some(handler);
        self.state = State::Ready;
        proc_sig.enter_handler_for(&mut self.signals, sig, action);
        Ok(())
    }

    fn sigreturn(&mut self, space: &UserAddressSpace<'_, '_>, sp: usize) -> Result<(), ()> {
        let top = self
            .signal_frames
            .iter_mut()
            .rfind(|base| **base != 0)
            .ok_or(())?;
        if *top != sp {
            return Err(());
        }
        let (context, mask) = crate::signal_frame::restore(space, sp).ok_or(())?;
        *top = 0;
        self.signals.restore_mask(mask);
        self.context = Some(context);
        Ok(())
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
    active_roots: user::ActiveRoots,
    table: &'table mut TaskTable,
    pool: &'pool gensokyo::mm::owned::FramePool<'storage>,
    ram: &'pool gensokyo::mm::phys::IdentityRam,
    shm: gensokyo::shm::ShmTable<'pool, 'storage>,
    processes: Vec<Option<Process<'pool, 'storage, 'files>>>,
    threads: Vec<Option<Thread<'pool, 'storage>>>,
    /// Exclusive upper bounds of occupied slots so scheduler/waiter/timer scans
    /// scale with active tasks instead of total table capacity.
    proc_high: usize,
    thread_high: usize,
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
        for mut thread in self.threads.iter_mut().filter_map(Option::take) {
            let proc_idx = thread.proc_idx;
            if let Some(process) = self.processes[proc_idx].as_mut() {
                let shared_mm = process.live_threads > 1;
                if let Some(space) = process.space.as_mut() {
                    let _ = thread.thread.cleanup(space, thread.tid.get(), shared_mm);
                }
                process.live_threads = process.live_threads.saturating_sub(1);
                if thread.tid != process.tgid && self.table.thread_group(thread.tid).is_some() {
                    self.table
                        .exit_thread(thread.tid)
                        .expect("owned thread identity");
                }
            }
        }
        // SAFETY: restore the kernel page-table root before any process space
        // is dropped so no freed user page or table frame stays active in TLB.
        unsafe { self.active_roots.restore_kernel() };
        for process in self.processes.iter_mut().filter_map(Option::take) {
            // Every caller reaches this scope with the kernel root restored.
            // Dropping space first cannot invalidate active user translations.
            drop(process.space);
            drop(process.files);
            if self.table.is_live(process.tgid) {
                self.table
                    .exit(process.tgid)
                    .expect("owned process identity");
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
    fn refresh_proc(
        &self,
        filesystem: &mut Option<&mut ReadOnlyProc<'_>>,
        current_pid: Option<u32>,
    ) {
        if let Some(proc) = filesystem.as_deref_mut() {
            proc.set_current_pid(current_pid);
            proc.refresh_memory(gensokyo::fs::procfs::MemInfo::from_pool(self.pool));
            proc.refresh_tasks(self.processes.iter().enumerate().filter_map(
                |(proc_idx, entry)| {
                    let process = entry.as_ref()?;
                    let identity = self.table.lookup(process.tgid).expect("proc task identity");
                    let state = if process.zombie.is_some() {
                        ProcState::Zombie
                    } else if self
                        .threads
                        .iter()
                        .flatten()
                        .any(|t| t.proc_idx == proc_idx && matches!(t.state, State::Ready))
                    {
                        ProcState::Runnable
                    } else {
                        ProcState::Sleeping
                    };
                    let (vm_kib, rss_kib, private_dirty_kib) = process
                        .space
                        .as_ref()
                        .map_or((0, 0, 0), |s| s.memory_stats_kib());
                    Some(ProcTask {
                        key: ProcKey {
                            pid: process.tgid.get(),
                            incarnation: process.incarnation,
                        },
                        comm: process.comm,
                        state,
                        parent: identity.parent().map_or(0, ProcessId::get),
                        group: identity.group().get(),
                        session: identity.session().get(),
                        vm_kib,
                        rss_kib,
                        private_dirty_kib,
                    })
                },
            ));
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
        let pending = self.processes.iter().flatten().count();
        let refused = self
            .processes
            .iter()
            .flatten()
            .filter_map(|process| process.space.as_ref())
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

    fn trim_proc_high(&mut self) {
        while self.proc_high > 0 && self.processes[self.proc_high - 1].is_none() {
            self.proc_high -= 1;
        }
    }

    fn trim_thread_high(&mut self) {
        while self.thread_high > 0 && self.threads[self.thread_high - 1].is_none() {
            self.thread_high -= 1;
        }
    }

    fn reap(&mut self, proc_idx: usize) {
        let process = self.processes[proc_idx]
            .take()
            .expect("zombie process slot");
        self.trim_proc_high();
        assert!(process.zombie.is_some() && process.space.is_none() && process.live_threads == 0);
        self.table
            .exit(process.tgid)
            .expect("reserved zombie identity");
        self.reaped += 1;
    }

    #[cfg(all(feature = "disk-suite", feature = "syscall-audit-detail"))]
    fn report_timeout_threads(&self) {
        for thread in self.threads.iter().flatten() {
            let tgid = self.processes[thread.proc_idx]
                .as_ref()
                .map_or(0, |process| process.tgid.get());
            let state = match thread.state {
                State::Ready => "ready",
                State::Waiting(_) => "waiting",
                State::SignalWaiting(_) => "sigwait",
                State::FileWaiting(..) => "file",
                State::RandomWaiting(_) => "random",
                State::ClockSleeping(_) => "sleep",
                State::FutexWaiting { .. } => "futex",
                State::Polling { .. } => "poll",
            };
            let (pc, sp) = thread
                .context
                .map_or((0, 0), |context| (context.pc, context.stack_pointer()));
            crate::println!(
                "Gensokyo: user elf: timeout thread tid={} tgid={} state={} pc={:#x} sp={:#x}",
                thread.tid.get(),
                tgid,
                state,
                pc,
                sp
            );
        }
    }

    fn first_futex_waiter(
        &self,
        key: FutexKey,
        alternate: Option<FutexKey>,
        mask: u32,
    ) -> Option<usize> {
        self.threads
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| match slot.as_ref()?.state {
                State::FutexWaiting {
                    key: waiting,
                    bitset,
                    sequence,
                    ..
                } if (waiting == key || alternate == Some(waiting)) && bitset & mask != 0 => {
                    Some((sequence, index))
                }
                _ => None,
            })
            .min_by_key(|&(sequence, _)| sequence)
            .map(|(_, index)| index)
    }

    fn resume_futex_waiter(&mut self, index: usize) {
        let thread = self.threads[index].as_mut().expect("live futex waiter");
        thread
            .context
            .as_mut()
            .expect("futex continuation")
            .set_return(0);
        thread.state = State::Ready;
    }

    fn wake_futex_address(&mut self, proc_idx: usize, address: usize) {
        if !address.is_multiple_of(4) {
            return;
        }
        let Some(process) = self.processes[proc_idx].as_ref() else {
            return;
        };
        let private = FutexKey::Private {
            pid: process.tgid,
            incarnation: process.incarnation,
            image: process.futex_image,
            address,
            private_flag: true,
        };
        let shared = self
            .futex_target(proc_idx, address, false)
            .ok()
            .map(|target| target.key);
        if let Some(index) = self.first_futex_waiter(private, shared, u32::MAX) {
            self.resume_futex_waiter(index);
        }
    }

    fn finish_thread_and_wake(&mut self, thread_idx: usize, shared_mm: bool) {
        let Some(thread) = self.threads[thread_idx].as_mut() else {
            return;
        };
        let proc_idx = thread.proc_idx;
        let tid = thread.tid.get();
        let mut wakes = [0usize; 32];
        let mut wake_count = 0usize;
        if let Some(space) = self.processes[proc_idx]
            .as_mut()
            .and_then(|process| process.space.as_mut())
        {
            let _ = thread
                .thread
                .cleanup_with_wake(space, tid, shared_mm, |addr| {
                    if wake_count < wakes.len() {
                        wakes[wake_count] = addr;
                        wake_count += 1;
                    }
                });
        }
        for &addr in &wakes[..wake_count] {
            self.wake_futex_address(proc_idx, addr);
        }
    }

    fn child_signal_interested(&self, parent_idx: usize) -> bool {
        let mut threads = self
            .threads
            .iter()
            .flatten()
            .filter(|thread| thread.proc_idx == parent_idx);
        // With the default ignore disposition, a pending child notification
        // needs a synchronous receiver or a parent group that blocks SIGCHLD.
        threads.clone().any(|thread| {
            matches!(thread.state, State::SignalWaiting(wait) if wait.set & SIGCHLD_MASK != 0)
        }) || threads.all(|thread| thread.signals.is_blocked(SIGCHLD))
    }

    fn notify_child_exit(
        &mut self,
        child: ProcessId,
        status: i32,
        cpu: gensokyo::task::accounting::Cpu,
    ) {
        let Some(parent) = self.table.lookup(child).and_then(|id| id.parent()) else {
            return;
        };
        let Some(index) = self.processes.iter().position(|slot| {
            slot.as_ref()
                .is_some_and(|process| process.tgid == parent && process.zombie.is_none())
        }) else {
            return;
        };
        if !self.child_signal_interested(index) {
            return;
        }
        let frequency = crate::arch::time::CLOCK
            .timebase()
            .map_or(0, |clock| clock.frequency());
        let time =
            |ticks| gensokyo::task::accounting::abi_ticks(ticks, frequency).unwrap_or_default();
        let process = self.processes[index].as_mut().expect("live parent");
        process.signals.queue_child_exit(ChildExit {
            pid: child.get(),
            wait_status: status,
            user_time: time(cpu.user),
            system_time: time(cpu.system),
        });
        // A child can terminate during signal delivery, after the parent's
        // slot was already scanned. Ready its waiter before another U slice.
        let now = crate::arch::time::ticks();
        for thread in self.threads.iter_mut().flatten() {
            if thread.proc_idx == index
                && matches!(thread.state, State::SignalWaiting(wait) if wait.set & SIGCHLD_MASK != 0)
            {
                thread.complete_signal_wait(process, now);
            }
        }
    }

    fn finish_process(&mut self, proc_idx: usize, end: UserEnd) {
        let Some(process) = self.processes[proc_idx].as_mut() else {
            return;
        };
        if process.zombie.is_some() {
            return;
        }
        if process.tgid == self.root {
            self.root_end = Some(end);
        }
        let status = match end {
            UserEnd::Faulted(f)
                if process
                    .space
                    .as_ref()
                    .is_some_and(|s| s.file_eof_fault(f.fault_address)) =>
            {
                7
            }
            _ => wait_status(end),
        };
        if let Some(space) = process.space.take() {
            // SAFETY: deactivate this space's hardware root before dropping
            // its page-table and user frames on the sole hart with SIE=0.
            unsafe { self.active_roots.restore_if_active(space.roots()) };
            process
                .usage
                .observe_resident_peak(space.peak_resident_pages());
            self.refused_breaks = self.refused_breaks.saturating_add(space.refused_breaks());
            drop(space);
        }
        process.signals.clear();
        drop(process.files.take());
        let mut shm_attaches = core::mem::take(&mut process.shm_attaches);
        process.live_threads = 0;
        process.zombie = Some(status);
        let child = process.tgid;
        let cpu = process.usage.own;
        self.shm
            .detach_all(&mut shm_attaches, child.get() as i32, shm_now_secs());
        // Notification carries a value snapshot and leaves reaping to wait4.
        self.notify_child_exit(child, status, cpu);
        // Parent exit and PID reaping are distinct transitions.
        self.table.orphan_children(child);
    }

    fn exit_thread(&mut self, thread_idx: usize, code: i32) {
        let proc_idx = self.threads[thread_idx]
            .as_ref()
            .expect("exiting thread")
            .proc_idx;
        let shared_mm = self.processes[proc_idx]
            .as_ref()
            .is_some_and(|p| p.live_threads > 1);
        self.finish_thread_and_wake(thread_idx, shared_mm);
        let thread = self.threads[thread_idx].take().expect("exiting thread");
        self.trim_thread_high();
        let process = self.processes[proc_idx]
            .as_mut()
            .expect("thread owning process");
        if thread.tid != process.tgid && self.table.thread_group(thread.tid).is_some() {
            self.table
                .exit_thread(thread.tid)
                .expect("owned secondary thread identity");
        }
        process.live_threads -= 1;
        if process.live_threads == 0 {
            self.finish_process(proc_idx, UserEnd::Exited(code));
        }
    }

    fn stop_process(&mut self, proc_idx: usize, caller_thread_idx: Option<usize>, end: UserEnd) {
        if let Some(caller_idx) = caller_thread_idx {
            // Do not wake internal siblings inside a dying process, but still
            // mark shared-memory robust futexes OWNER_DIED for other processes.
            self.finish_thread_and_wake(caller_idx, false);
        }
        let tgid = self.processes[proc_idx]
            .as_ref()
            .expect("stopping process")
            .tgid;
        for slot in &mut self.threads {
            let matches_proc = slot.as_ref().is_some_and(|t| t.proc_idx == proc_idx);
            if matches_proc {
                let dead = slot.take().expect("matching thread");
                if dead.tid != tgid && self.table.thread_group(dead.tid).is_some() {
                    self.table
                        .exit_thread(dead.tid)
                        .expect("owned thread identity");
                }
            }
        }
        self.finish_process(proc_idx, end);
    }

    fn service_file(
        &mut self,
        thread_idx: usize,
        pool: &'files gensokyo::fd::OpenFiles<crate::file::Target>,
        filesystem: &mut Option<&mut ReadOnlyProc<'_>>,
        request: crate::syscall::FileRequest,
        context: Option<UserContext>,
    ) {
        let proc_idx = self.threads[thread_idx]
            .as_ref()
            .expect("live file caller")
            .proc_idx;
        let caller_pid = self.processes[proc_idx]
            .as_ref()
            .expect("live file process")
            .tgid
            .get();
        let needs_proc = match request.number {
            // Pure FD/socket/write operations never observe /proc snapshots.
            23
            | 24
            | 25
            | 29
            | 46
            | 47
            | 57
            | 59
            | 64
            | 66
            | 68
            | 70
            | 82
            | 83
            | 198..=208
            | 242
            | 287 => false,
            // Descriptor reads/queries only need refresh for open /proc nodes.
            61 | 62 | 63 | 65 | 67 | 69 | 80 | 286 => self.processes[proc_idx]
                .as_ref()
                .and_then(|p| p.files.as_ref())
                .is_some_and(|f| f.fd_is_proc(request.args[0])),
            crate::syscall::SYS_SENDFILE => self.processes[proc_idx]
                .as_ref()
                .and_then(|p| p.files.as_ref())
                .is_some_and(|f| f.fd_is_proc(request.args[1] as i32 as usize)),
            // Path syscalls: skip refresh when an absolute path is clearly not under /proc.
            34 | 35 | 43 | 45 | 48 | 56 | 78 | 79 | 88 | 291 => {
                let path_ptr = if matches!(request.number, 43 | 45) {
                    request.args[0]
                } else {
                    request.args[1]
                };
                let process = self.processes[proc_idx]
                    .as_ref()
                    .expect("live file process");
                let mut prefix = [0u8; 5];
                let copied = path_ptr != 0
                    && process
                        .space
                        .as_ref()
                        .is_some_and(|s| s.copy_from_user(path_ptr, &mut prefix).is_ok());
                if copied && prefix[0] == b'/' {
                    &prefix == b"/proc"
                } else if copied && prefix[0] == 0 {
                    // Empty path: AT_EMPTY_PATH *at syscalls inspect dirfd only;
                    // path-only statfs/truncate cannot resolve to /proc.
                    !matches!(request.number, 43 | 45)
                        && process
                            .files
                            .as_ref()
                            .is_none_or(|f| f.fd_is_proc(request.args[0]))
                } else if copied {
                    process
                        .files
                        .as_ref()
                        .is_none_or(|f| f.cwd_is_proc() || f.fd_is_proc(request.args[0]))
                } else {
                    true
                }
            }
            _ => true,
        };
        if needs_proc {
            self.refresh_proc(filesystem, Some(caller_pid));
        }
        let mut view = filesystem_view(filesystem);
        let outcome = {
            let thread = self.threads[thread_idx].as_mut().expect("live file thread");
            if let Some(context) = context {
                thread.context = Some(context);
            }
            let process = self.processes[proc_idx]
                .as_mut()
                .expect("live file process");
            let files = process.files.as_mut().expect("live file state");
            let space = process.space.as_mut().expect("live space");
            if request.number == crate::syscall::SYS_READLINKAT {
                crate::file::FileOutcome::Return(
                    files
                        .readlinkat(
                            &mut view,
                            space,
                            request,
                            process.tgid.get(),
                            &process.exec_path,
                        )
                        .unwrap_or_else(|e| e),
                )
            } else {
                files.dispatch(pool, &mut view, space, request, process.nofile.soft())
            }
        };
        match outcome {
            crate::file::FileOutcome::Return(value) => {
                let thread = self.threads[thread_idx].as_mut().unwrap();
                thread
                    .context
                    .as_mut()
                    .expect("saved file continuation")
                    .set_return(value as usize);
                thread.state = State::Ready;
            }
            crate::file::FileOutcome::Wait(new_deadline) => {
                let thread = self.threads[thread_idx].as_mut().unwrap();
                let deadline = match thread.state {
                    State::FileWaiting(_, deadline) => deadline,
                    _ => {
                        self.file_blocks = self.file_blocks.saturating_add(1);
                        new_deadline
                    }
                };
                if deadline.is_some_and(|at| crate::arch::time::ticks() >= at) {
                    thread
                        .context
                        .as_mut()
                        .expect("file wait continuation")
                        .set_return((-11i64) as usize);
                    thread.state = State::Ready;
                } else {
                    thread.state = State::FileWaiting(request, deadline);
                }
            }
            crate::file::FileOutcome::Signal(signal) => {
                if signal == SIGPIPE {
                    let fatal = {
                        let thread = self.threads[thread_idx].as_mut().unwrap();
                        let process = self.processes[proc_idx].as_mut().unwrap();
                        let _ = process.signals.raise_pipe_for(&mut thread.signals);
                        process.signals.take_default_pipe_for(&mut thread.signals)
                    };
                    if let Some(fatal) = fatal {
                        self.stop_process(proc_idx, Some(thread_idx), UserEnd::Signaled(fatal));
                    } else {
                        let thread = self.threads[thread_idx].as_mut().unwrap();
                        thread
                            .context
                            .as_mut()
                            .expect("saved signal continuation")
                            .set_return((-32i64) as usize);
                        thread.state = State::Ready;
                    }
                } else {
                    self.stop_process(proc_idx, Some(thread_idx), UserEnd::Signaled(signal));
                }
            }
        }
    }

    /// Resolve user targets before changing the family. SIGKILL tears down
    /// immediately; accepted SIGINT/SIGTERM use pending dispositions and are
    /// inspected before the next user entry.
    fn kill(&mut self, caller: ProcessId, selector: i32, signal: i32) -> i64 {
        use gensokyo::task::signal::{SIGKILL, SIGTERM, SIGUSR1, SIGUSR2};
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
        for (index, process) in self.processes.iter().enumerate() {
            targets[index] = process
                .as_ref()
                .and_then(|p| self.table.lookup(p.tgid))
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
        if !matches!(
            signal,
            SIGKILL | SIGINT | SIGTERM | SIGPIPE | SIGUSR1 | SIGUSR2
        ) {
            return -95;
        }
        let mut accepted = false;
        for (index, selected) in targets.into_iter().enumerate() {
            if !selected {
                continue;
            }
            let is_zombie = self.processes[index]
                .as_ref()
                .expect("selected user target")
                .zombie
                .is_some();
            if is_zombie {
                accepted = true;
            } else if signal == SIGKILL {
                self.stop_process(index, None, UserEnd::Signaled(signal));
                accepted = true;
            } else {
                let blocked = self
                    .threads
                    .iter()
                    .flatten()
                    .filter(|t| t.proc_idx == index)
                    .all(|t| t.signals.is_blocked(signal));
                let target = self.processes[index]
                    .as_mut()
                    .expect("selected user target");
                accepted |= target
                    .signals
                    .queue_termination_with_blocked(signal, caller.get(), blocked)
                    .is_ok();
            }
        }
        if accepted {
            0
        } else {
            -95
        }
    }

    fn tkill(
        &mut self,
        caller_tgid: ProcessId,
        tgid_filter: Option<i32>,
        tid: i32,
        signal: i32,
    ) -> i64 {
        use gensokyo::task::signal::{SIGKILL, SIGRT_32, SIGRT_33, SIGTERM, SIGUSR1, SIGUSR2};
        if tid <= 0 || tgid_filter.is_some_and(|t| t <= 0) || !(0..=64).contains(&signal) {
            return -22;
        }
        let Some(target_idx) = self.threads.iter().position(|slot| {
            let Some(thread) = slot.as_ref() else {
                return false;
            };
            if i64::from(thread.tid.get()) != i64::from(tid) {
                return false;
            }
            tgid_filter.is_none_or(|tgid| {
                self.processes[thread.proc_idx]
                    .as_ref()
                    .is_some_and(|p| i64::from(p.tgid.get()) == i64::from(tgid))
            })
        }) else {
            return -3;
        };
        if signal == 0 {
            return 0;
        }
        let signal = signal as u8;
        if !matches!(
            signal,
            SIGKILL | SIGINT | SIGTERM | SIGPIPE | SIGUSR1 | SIGUSR2 | SIGRT_32 | SIGRT_33
        ) {
            return -95;
        }
        let proc_idx = self.threads[target_idx]
            .as_ref()
            .expect("tkill target")
            .proc_idx;
        if signal == SIGKILL {
            self.stop_process(proc_idx, None, UserEnd::Signaled(SIGKILL));
            return 0;
        }
        let thread = self.threads[target_idx].as_mut().expect("tkill target");
        let process = self.processes[proc_idx].as_ref().expect("tkill process");
        process
            .signals
            .queue_thread_signal(&mut thread.signals, signal, caller_tgid.get())
            .map_or_else(|e| e, |()| 0)
    }

    /// Linux applies a valid new limit before copying the old value out.
    /// EFAULT on old_ptr therefore retains the new setting; validation/copyin
    /// errors leave it unchanged. Copy-only snapshots survive target mutation.
    fn rlimit(
        &mut self,
        caller_proc_idx: usize,
        request: crate::syscall::ThreadRequest,
    ) -> Result<(), i64> {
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
        let next = if read_new {
            let space = self.processes[caller_proc_idx]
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
            caller_proc_idx
        } else {
            self.processes
                .iter()
                .position(|p| {
                    p.as_ref()
                        .is_some_and(|p| i64::from(p.tgid.get()) == i64::from(pid))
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
        let old = match resource {
            7 => self.processes[target]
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
                self.processes[target]
                    .as_mut()
                    .expect("rlimit target")
                    .nofile
                    .set(next)?;
            } else if next != old {
                return Err(-1);
            }
        }
        if write_old {
            let space = self.processes[caller_proc_idx]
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
        thread_idx: usize,
        request: crate::syscall::ThreadRequest,
        context: Option<UserContext>,
    ) {
        let proc_idx = self.threads[thread_idx]
            .as_ref()
            .expect("random caller")
            .proc_idx;
        let thread = self.threads[thread_idx].as_mut().expect("random thread");
        if let Some(context) = context {
            thread.context = Some(context);
        }
        let process = self.processes[proc_idx].as_mut().expect("random process");
        let a = request.args;
        match gensokyo::random_io::getrandom(
            process.space.as_mut().expect("random space"),
            &mut crate::entropy::Stream,
            a[0],
            a[1],
            a[2] as u32,
        ) {
            gensokyo::random_io::Read::Complete(value) => {
                thread
                    .context
                    .as_mut()
                    .expect("random continuation")
                    .set_return(value as usize);
                thread.state = State::Ready;
            }
            gensokyo::random_io::Read::Wait => thread.state = State::RandomWaiting(request),
        }
    }

    fn futex_target(
        &self,
        proc_idx: usize,
        uaddr: usize,
        private: bool,
    ) -> Result<FutexTarget<'pool, 'storage>, i64> {
        if !uaddr.is_multiple_of(4) {
            return Err(-22);
        }
        let process = self.processes[proc_idx].as_ref().expect("futex caller");
        let space = process.space.as_ref().expect("live futex space");
        space.check_readable(uaddr, 4).map_err(|_| -14)?;
        let mapping = space.mapping_at(uaddr).ok_or(-14)?;
        if !mapping.permissions.user || mapping.permissions.device || !mapping.permissions.read {
            return Err(-14);
        }
        let lease = if private {
            None
        } else {
            space.shared_futex_page(uaddr)
        };
        let key = if lease.is_some() {
            FutexKey::Shared(mapping.physical)
        } else {
            FutexKey::Private {
                pid: process.tgid,
                incarnation: process.incarnation,
                image: process.futex_image,
                address: uaddr,
                private_flag: private,
            }
        };
        Ok(FutexTarget { key, lease })
    }

    fn wake_futex(&mut self, key: FutexKey, count: usize, mask: u32) -> usize {
        let mut woken = 0;
        while woken < count {
            let Some(index) = self.first_futex_waiter(key, None, mask) else {
                break;
            };
            self.resume_futex_waiter(index);
            woken += 1;
        }
        woken
    }

    // Both keys are resolved before entry. User mode is stopped on the only
    // hart for the whole operation, so wake and move form one queue update.
    fn requeue_futex(
        &mut self,
        source: FutexKey,
        target: &FutexTarget<'pool, 'storage>,
        wake_count: usize,
        move_count: usize,
    ) -> usize {
        let woken = self.wake_futex(source, wake_count, u32::MAX);
        if source == target.key {
            // A same-key transfer counts the remaining matches once without
            // changing their position.
            let moved = self.threads.iter().flatten().filter(|thread| {
                matches!(thread.state, State::FutexWaiting { key, .. } if key == source)
            }).take(move_count).count();
            return woken + moved;
        }
        let mut moved = 0;
        while moved < move_count {
            let Some(index) = self.first_futex_waiter(source, None, u32::MAX) else {
                break;
            };
            let thread = self.threads[index].as_mut().expect("live futex waiter");
            let State::FutexWaiting {
                key,
                lease,
                sequence,
                ..
            } = &mut thread.state
            else {
                unreachable!("selected futex waiter");
            };
            // Append to the destination FIFO. The same suspended syscall,
            // bitset and deadline now refer to the destination key.
            *key = target.key;
            *lease = target.lease.clone();
            *sequence = self.futex_seq;
            self.futex_seq = self.futex_seq.wrapping_add(1);
            moved += 1;
        }
        woken + moved
    }

    fn service_futex(
        &mut self,
        thread_idx: usize,
        request: crate::syscall::ThreadRequest,
        mut context: UserContext,
    ) {
        use gensokyo::futex::Command;
        let proc_idx = self.threads[thread_idx]
            .as_ref()
            .expect("futex caller")
            .proc_idx;
        let a = request.args;
        let result = (|| -> Result<Option<i64>, i64> {
            let command =
                gensokyo::futex::decode(a[1] as i32, a[2] as i32, a[3] as i32, a[5] as u32)?;
            match command {
                Command::Wait {
                    private,
                    bitset,
                    timeout,
                } => {
                    let deadline = {
                        let space = self.processes[proc_idx]
                            .as_ref()
                            .expect("futex wait caller")
                            .space
                            .as_ref()
                            .expect("live futex wait space");
                        crate::syscall::futex_deadline(a[3], timeout, space)?
                    };
                    let target = self.futex_target(proc_idx, a[0], private)?;
                    let mut raw = [0u8; 4];
                    self.processes[proc_idx]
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
                    let thread = self.threads[thread_idx]
                        .as_mut()
                        .expect("futex park caller");
                    thread.state = State::FutexWaiting {
                        key: target.key,
                        lease: target.lease,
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
                    let target = self.futex_target(proc_idx, a[0], private)?;
                    Ok(Some(self.wake_futex(target.key, count, bitset) as i64))
                }
                Command::Requeue {
                    private,
                    wake_count,
                    move_count,
                } => {
                    let source = self.futex_target(proc_idx, a[0], private)?;
                    let target = self.futex_target(proc_idx, a[4], private)?;
                    Ok(Some(
                        self.requeue_futex(source.key, &target, wake_count, move_count) as i64,
                    ))
                }
            }
        })();
        match result {
            Ok(Some(value)) => context.set_return(value as usize),
            Ok(None) => {}
            Err(error) => context.set_return(error as usize),
        }
        self.threads[thread_idx]
            .as_mut()
            .expect("futex thread")
            .context = Some(context);
    }

    fn reap_orphans(&mut self) {
        for proc_idx in 0..self.proc_high {
            let orphan = self.processes[proc_idx].as_ref().is_some_and(|process| {
                process.zombie.is_some()
                    && self.table.lookup(process.tgid).is_some_and(|id| {
                        id.parent().is_none() || id.parent() == self.table.supervisor()
                    })
            });
            if orphan {
                self.reap(proc_idx);
            }
        }
    }

    fn complete_wait(&mut self, waiter_thread_idx: usize, request: Wait) {
        let started = crate::arch::time::ticks();
        let waiter_proc_idx = self.threads[waiter_thread_idx]
            .as_ref()
            .expect("waiting thread")
            .proc_idx;
        let parent_pid = self.processes[waiter_proc_idx]
            .as_ref()
            .expect("waiting parent")
            .tgid;
        let mut has_child = false;
        let mut zombie = None;
        for (proc_idx, process) in self.processes[..self.proc_high].iter().enumerate() {
            let Some(process) = process else {
                continue;
            };
            if !self.table.is_child_of(process.tgid, parent_pid)
                || !match request.target {
                    WaitTarget::Any => true,
                    WaitTarget::Pid(pid) => process.tgid.get() == pid,
                    WaitTarget::Group(group) => self
                        .table
                        .lookup(process.tgid)
                        .is_some_and(|id| id.group().get() == group),
                }
            {
                continue;
            }
            has_child = true;
            if let Some(status) = process.zombie {
                zombie = Some((proc_idx, process.tgid, status));
                break;
            }
        }
        let result = if let Some((child_proc_idx, pid, status)) = zombie {
            // Linux wait4 consumes the zombie in do_wait before put_user can
            // fail. An EFAULT on status does not make the child waitable again.
            let child_usage = self.processes[child_proc_idx]
                .as_ref()
                .expect("waited zombie")
                .usage;
            self.reap(child_proc_idx);
            self.processes[waiter_proc_idx]
                .as_mut()
                .expect("waiting parent")
                .usage
                .waited(child_usage);
            let parent = self.processes[waiter_proc_idx]
                .as_ref()
                .expect("waiting parent");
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
            let waiter = self.threads[waiter_thread_idx]
                .as_mut()
                .expect("waiting thread");
            waiter
                .context
                .as_mut()
                .expect("saved wait continuation")
                .set_return(result as usize);
            waiter.state = State::Ready;
            let delta = gensokyo::task::accounting::Cpu {
                user: 0,
                system: crate::arch::time::ticks().saturating_sub(started),
            };
            waiter.own_cpu.add(delta);
            self.processes[waiter_proc_idx]
                .as_mut()
                .expect("waiting parent")
                .usage
                .own
                .add(delta);
        }
    }

    fn wake_waiters(&mut self) {
        for index in 0..self.thread_high {
            let request = self.threads[index]
                .as_ref()
                .and_then(|thread| match thread.state {
                    State::Waiting(request) => Some(request),
                    _ => None,
                });
            if let Some(request) = request {
                self.complete_wait(index, request);
            }
        }
    }

    fn spawn_thread(
        &mut self,
        caller_thread_idx: usize,
        stack: usize,
        flags: usize,
        parent_tid: usize,
        child_tid: usize,
        tls: usize,
    ) {
        let caller = self.threads[caller_thread_idx]
            .as_ref()
            .expect("cloning caller thread");
        let proc_idx = caller.proc_idx;
        let caller_ctx = caller.context.expect("saved clone continuation");
        let caller_mask = caller.signals.mask();
        let caller_sched = (caller.sched_policy, caller.sched_priority);
        let free_thread = self.threads.iter().position(Option::is_none);
        let result = if let Some(thread_slot) = free_thread {
            let process = self.processes[proc_idx]
                .as_ref()
                .expect("cloning caller process");
            let space = process.space.as_ref().expect("live caller space");
            let ptrs_ok = (flags & crate::syscall::CLONE_PARENT_SETTID == 0
                || space.check_writable(parent_tid, 4).is_ok())
                && (flags & crate::syscall::CLONE_CHILD_SETTID == 0
                    || space.check_writable(child_tid, 4).is_ok());
            if !ptrs_ok {
                -14
            } else {
                match self.table.spawn_thread(process.tgid) {
                    Ok(tid) => {
                        let tid_bytes = tid.get().to_le_bytes();
                        let writes_ok = (flags & crate::syscall::CLONE_CHILD_SETTID == 0
                            || space.copy_to_user(child_tid, &tid_bytes).is_ok())
                            && (flags & crate::syscall::CLONE_PARENT_SETTID == 0
                                || space.copy_to_user(parent_tid, &tid_bytes).is_ok());
                        if !writes_ok {
                            self.table
                                .exit_thread(tid)
                                .expect("roll back failed thread tid");
                            -14
                        } else {
                            let mut context = caller_ctx;
                            context.set_return(0);
                            context.set_stack_pointer(stack);
                            if flags & crate::syscall::CLONE_SETTLS != 0 {
                                context.set_tls(tls);
                            }
                            let mut thread = gensokyo::task::thread::ThreadState::new();
                            if flags & crate::syscall::CLONE_CHILD_CLEARTID != 0 {
                                thread.set_tid_address(child_tid);
                            }
                            self.threads[thread_slot] = Some(Thread {
                                tid,
                                proc_idx,
                                context: Some(context),
                                started: true,
                                state: State::Ready,
                                thread,
                                signals: gensokyo::task::signal::ThreadSignals::forked(caller_mask),
                                signal_frames: [0; 4],
                                own_cpu: Default::default(),
                                sched_policy: caller_sched.0,
                                sched_priority: caller_sched.1,
                            });
                            self.thread_high = self.thread_high.max(thread_slot + 1);
                            self.processes[proc_idx]
                                .as_mut()
                                .expect("live process")
                                .live_threads += 1;
                            tid.get() as i64
                        }
                    }
                    Err(
                        gensokyo::task::SpawnError::TableFull
                        | gensokyo::task::SpawnError::NoFreeProcessId,
                    ) => -11,
                    Err(error) => panic!("clone thread lost live process: {:?}", error),
                }
            }
        } else {
            -11
        };
        let caller = self.threads[caller_thread_idx]
            .as_mut()
            .expect("cloning caller thread");
        caller
            .context
            .as_mut()
            .expect("saved clone continuation")
            .set_return(result as usize);
        caller.state = State::Ready;
    }

    fn fork(
        &mut self,
        caller_thread_idx: usize,
        stack: usize,
        flags: usize,
        parent_tid: usize,
        child_tid: usize,
        kernel: &KernelPaging<'_, '_>,
    ) {
        let caller = self.threads[caller_thread_idx]
            .as_ref()
            .expect("forking caller thread");
        let parent_proc_idx = caller.proc_idx;
        let caller_ctx = caller.context.expect("saved fork continuation");
        let caller_mask = caller.signals.mask();
        let caller_frames = caller.signal_frames;
        let caller_sched = if caller.sched_policy & 0x4000_0000 != 0 {
            (0, 0)
        } else {
            (caller.sched_policy, caller.sched_priority)
        };
        let free_proc = self.processes.iter().position(Option::is_none);
        let free_thread = self.threads.iter().position(Option::is_none);
        let parent_frames = self.processes[parent_proc_idx]
            .as_ref()
            .and_then(|p| p.space.as_ref())
            .map_or(0, UserAddressSpace::pool_free_frames);
        let (result, fail) = match (free_proc, free_thread) {
            (Some(proc_slot), Some(thread_slot)) => {
                let parent = self.processes[parent_proc_idx]
                    .as_ref()
                    .expect("forking parent process");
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
                    match parent.signals.fork_copy_with_mask(caller_mask) {
                        Err(error) => (error, Some(ForkFailKind::Signal)),
                        Ok(signals) => match parent.files.as_ref().expect("live files").fork_copy()
                        {
                            Err(error) => (error, Some(ForkFailKind::Files)),
                            Ok(files) => match parent
                                .space
                                .as_ref()
                                .expect("live parent space")
                                .fork_copy(tables, store)
                            {
                                Ok(space) => match self.table.spawn(Some(parent.tgid)) {
                                    Ok(identity) => {
                                        let pid_bytes = identity.pid().get().to_le_bytes();
                                        let child_tid_ok =
                                            flags & crate::syscall::CLONE_CHILD_SETTID == 0
                                                || (space.check_writable(child_tid, 4).is_ok()
                                                    && space
                                                        .copy_to_user(child_tid, &pid_bytes)
                                                        .is_ok());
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
                                            let mut context = caller_ctx;
                                            context.set_return(0);
                                            if stack != 0 {
                                                context.set_stack_pointer(stack);
                                            }
                                            let mut thread =
                                                gensokyo::task::thread::ThreadState::new();
                                            if flags & crate::syscall::CLONE_CHILD_CLEARTID != 0 {
                                                thread.set_tid_address(child_tid);
                                            }
                                            crate::arch::paging::flush_instructions();
                                            let free_after = space.pool_free_frames();
                                            let incarnation = self.children + 1;
                                            let parent_comm = parent.comm;
                                            let parent_nofile = parent.nofile;
                                            let mut child_exec_path = Vec::new();
                                            if child_exec_path
                                                .try_reserve_exact(parent.exec_path.len())
                                                .is_ok()
                                            {
                                                child_exec_path
                                                    .extend_from_slice(&parent.exec_path);
                                            }
                                            let mut child_shm_attaches = Vec::new();
                                            if child_shm_attaches
                                                .try_reserve_exact(parent.shm_attaches.len())
                                                .is_ok()
                                            {
                                                child_shm_attaches
                                                    .extend_from_slice(&parent.shm_attaches);
                                            }
                                            self.shm.record_fork_attaches(&child_shm_attaches);
                                            self.processes[proc_slot] = Some(Process {
                                                tgid: identity.pid(),
                                                incarnation,
                                                futex_image: 0,
                                                membarrier: parent.membarrier,
                                                shm_attaches: child_shm_attaches,
                                                comm: parent_comm,
                                                exec_path: child_exec_path,
                                                space: Some(space),
                                                files: Some(files),
                                                signals,
                                                // Interval timers are not inherited by fork.
                                                #[cfg(feature = "disk-suite")]
                                                real_timer: Default::default(),
                                                nofile: parent_nofile,
                                                usage: Default::default(),
                                                live_threads: 1,
                                                zombie: None,
                                            });
                                            self.threads[thread_slot] = Some(Thread {
                                                tid: identity.pid(),
                                                proc_idx: proc_slot,
                                                context: Some(context),
                                                started: true,
                                                state: State::Ready,
                                                thread,
                                                signals:
                                                    gensokyo::task::signal::ThreadSignals::forked(
                                                        caller_mask,
                                                    ),
                                                signal_frames: caller_frames,
                                                own_cpu: Default::default(),
                                                sched_policy: caller_sched.0,
                                                sched_priority: caller_sched.1,
                                            });
                                            self.proc_high = self.proc_high.max(proc_slot + 1);
                                            self.thread_high =
                                                self.thread_high.max(thread_slot + 1);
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
            }
            _ => (-11, Some(ForkFailKind::Capacity)),
        };
        if let Some(kind) = fail {
            self.record_fork_failure(kind, parent_frames);
        }
        let caller = self.threads[caller_thread_idx]
            .as_mut()
            .expect("forking parent thread");
        caller
            .context
            .as_mut()
            .expect("saved fork continuation")
            .set_return(result as usize);
        caller.state = State::Ready;
    }
    fn service_shm(&mut self, proc_idx: usize, request: crate::syscall::MemoryRequest) -> i64 {
        let a = request.args;
        let now = shm_now_secs();
        let process = self.processes[proc_idx].as_mut().expect("shm caller");
        let pid = process.tgid.get() as i32;
        let space = process.space.as_mut().expect("live shm space");
        match request.number {
            crate::syscall::SYS_SHMGET => self
                .shm
                .shmget(
                    self.pool,
                    *self.ram,
                    a[0] as u32 as i32,
                    a[1],
                    a[2] as u32 as i32,
                    pid,
                    now,
                )
                .map_or_else(|e| e, i64::from),
            crate::syscall::SYS_SHMAT => {
                // SAFETY: called on the sole hart with SIE=0, kernel root active,
                // and `space` inactive after trap exit.
                let result = unsafe {
                    self.shm.shmat(
                        space,
                        &mut process.shm_attaches,
                        a[0] as u32 as i32,
                        a[1],
                        a[2] as u32 as i32,
                        pid,
                        now,
                    )
                };
                match result {
                    Ok(addr) => {
                        crate::arch::paging::flush_instructions();
                        addr as i64
                    }
                    Err(e) => e,
                }
            }
            crate::syscall::SYS_SHMDT => {
                // SAFETY: same inactive-root contract as shmat.
                let result = unsafe {
                    self.shm
                        .shmdt(space, &mut process.shm_attaches, a[0], pid, now)
                };
                match result {
                    Ok(()) => {
                        crate::arch::paging::flush_instructions();
                        0
                    }
                    Err(e) => e,
                }
            }
            crate::syscall::SYS_SHMCTL => self
                .shm
                .shmctl(space, a[0] as u32 as i32, a[1] as u32 as i32, a[2], now)
                .map_or_else(|e| e, |()| 0),
            _ => unreachable!("decoded shm request"),
        }
    }
}

fn shm_now_secs() -> i64 {
    crate::wall_clock::now().map_or(0, |(secs, _)| secs)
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
        active_roots: user::ActiveRoots::new(kernel.kernel_half().0.roots()),
        table,
        pool,
        ram,
        shm: gensokyo::shm::ShmTable::new(),
        processes: Vec::new(),
        threads: Vec::new(),
        proc_high: 0,
        thread_high: 0,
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
        .processes
        .try_reserve_exact(MAX_LIVE_PROCESSES)
        .map_err(|_| "no process slots memory")?;
    family.processes.resize_with(MAX_LIVE_PROCESSES, || None);
    family
        .threads
        .try_reserve_exact(MAX_FAMILY_THREADS)
        .map_err(|_| "no thread slots memory")?;
    family.threads.resize_with(MAX_FAMILY_THREADS, || None);
    let mut root_exec_path = Vec::new();
    root_exec_path
        .try_reserve_exact(entry.name.len())
        .map_err(|_| "no exec path memory")?;
    root_exec_path.extend_from_slice(entry.name);
    family.processes[0] = Some(Process {
        tgid: root,
        incarnation: 0,
        futex_image: 0,
        membarrier: Default::default(),
        shm_attaches: Vec::new(),
        comm: ProcComm::from_path(entry.name),
        exec_path: root_exec_path,
        space: Some(space),
        files: Some(files),
        signals: gensokyo::task::signal::SignalState::new(),
        #[cfg(feature = "disk-suite")]
        real_timer: Default::default(),
        nofile: Default::default(),
        usage: Default::default(),
        live_threads: 1,
        zombie: None,
    });
    family.threads[0] = Some(Thread {
        tid: root,
        proc_idx: 0,
        context: None,
        started: false,
        state: State::Ready,
        thread: gensokyo::task::thread::ThreadState::new(),
        signals: gensokyo::task::signal::ThreadSignals::new(),
        signal_frames: [0; 4],
        own_cpu: Default::default(),
        sched_policy: 0,
        sched_priority: 0,
    });
    family.proc_high = 1;
    family.thread_high = 1;
    let mut cursor = 0usize;
    // A syscall event is an ownership boundary, not necessarily a voluntary
    // scheduling point. Bound consecutive completed calls to avoid both
    // excessive interleaving/context switches and syscall-loop starvation.
    const CALL_QUANTUM: usize = 16;
    let mut completed_calls = 0usize;
    loop {
        #[cfg(feature = "disk-suite")]
        if let Some(end) = crate::arch::watchdog::expired() {
            #[cfg(feature = "syscall-audit-detail")]
            family.report_timeout_threads();
            // The external case budget bounds the whole family, including
            // orphan work. Drop all owned spaces/IDs only on the kernel root.
            return Ok(family.result(end));
        }
        family.wake_waiters();
        family.reap_orphans();
        // Complete timed sleeps and deliver default signals before the next
        // U entry. A fatal signal wins over reentry even when a sleep is due.
        let now = crate::arch::time::ticks();
        #[cfg(feature = "disk-suite")]
        for process in family.processes[..family.proc_high].iter_mut().flatten() {
            if process.zombie.is_none() && process.real_timer.take_due(now) {
                process.signals.raise_alarm();
            }
        }
        for index in 0..family.thread_high {
            let signal = {
                let Some(thread) = family.threads[index].as_mut() else {
                    continue;
                };
                let process = family.processes[thread.proc_idx]
                    .as_mut()
                    .expect("live thread process");
                if matches!(thread.state, State::ClockSleeping(sleep) if now >= sleep.deadline) {
                    thread.state = State::Ready;
                }
                if matches!(
                    thread.state,
                    State::FutexWaiting {
                        deadline: Some(deadline),
                        ..
                    } if now >= deadline
                ) {
                    thread
                        .context
                        .as_mut()
                        .expect("futex timeout continuation")
                        .set_return((-110i64) as usize);
                    thread.state = State::Ready;
                }
                thread.complete_signal_wait(process, now);
                // Linux poll gives a ready descriptor priority over an
                // interrupted result. A signal still runs before U entry.
                let files = process.files.as_ref().expect("polling files");
                let space = process.space.as_mut().expect("live poll/signal space");
                thread.check_poll_ready(files, space, now);
                let sig = thread.deliver_pending(&mut process.signals, space, now);
                if sig.is_none()
                    && matches!(thread.state, State::Polling { timeout: Some(t), .. } if now >= t.deadline)
                {
                    thread.finish_poll(space, Ok(0), now);
                    // Restoring the old mask can make an earlier signal
                    // deliverable. Its handler must see the timeout's 0.
                    thread.deliver_pending(&mut process.signals, space, now)
                } else {
                    sig
                }
            };
            if let Some(signal) = signal {
                let proc_idx = family.threads[index]
                    .as_ref()
                    .expect("signaled thread")
                    .proc_idx;
                family.stop_process(proc_idx, Some(index), UserEnd::Signaled(signal));
            }
        }
        // Retry owned blocking file requests on the kernel root.
        for index in 0..family.thread_high {
            let request = family.threads[index]
                .as_ref()
                .and_then(|thread| match thread.state {
                    State::FileWaiting(request, _) => Some((thread.proc_idx, request)),
                    _ => None,
                });
            if let Some((proc_idx, request)) = request {
                let started = crate::arch::time::ticks();
                family.service_file(index, &open_files, &mut filesystem, request, None);
                let delta = gensokyo::task::accounting::Cpu {
                    user: 0,
                    system: crate::arch::time::ticks().saturating_sub(started),
                };
                if family.threads[index].as_ref().is_some_and(|t| {
                    !matches!(t.state, State::FileWaiting(..) | State::RandomWaiting(_))
                }) {
                    family.threads[index]
                        .as_mut()
                        .expect("file retry thread")
                        .own_cpu
                        .add(delta);
                    family.processes[proc_idx]
                        .as_mut()
                        .expect("file retry process")
                        .usage
                        .own
                        .add(delta);
                }
            }
        }
        for index in 0..family.thread_high {
            let request = family.threads[index]
                .as_ref()
                .and_then(|thread| match thread.state {
                    State::RandomWaiting(r) => Some((thread.proc_idx, r)),
                    _ => None,
                });
            if let Some((proc_idx, request)) = request {
                let started = crate::arch::time::ticks();
                family.service_random(index, request, None);
                let delta = gensokyo::task::accounting::Cpu {
                    user: 0,
                    system: crate::arch::time::ticks().saturating_sub(started),
                };
                if family.threads[index].as_ref().is_some_and(|t| {
                    !matches!(t.state, State::FileWaiting(..) | State::RandomWaiting(_))
                }) {
                    family.threads[index]
                        .as_mut()
                        .expect("random retry thread")
                        .own_cpu
                        .add(delta);
                    family.processes[proc_idx]
                        .as_mut()
                        .expect("random retry process")
                        .usage
                        .own
                        .add(delta);
                }
            }
        }
        if family.proc_high == 0 {
            break;
        }
        let max_prio = family.threads[..family.thread_high]
            .iter()
            .flatten()
            .filter(|thread| matches!(thread.state, State::Ready))
            .map(|thread| thread.sched_priority)
            .max();
        let index = max_prio.and_then(|prio| {
            let bound = family.thread_high;
            let start = cursor % bound;
            (0..bound)
                .map(|offset| (start + offset) % bound)
                .find(|&index| {
                    family.threads[index].as_ref().is_some_and(|thread| {
                        matches!(thread.state, State::Ready) && thread.sched_priority == prio
                    })
                })
        });
        let Some(index) = index else {
            // Every thread can be blocked. Kernel IRQs stay disabled, so poll
            // wait conditions, sleep deadlines and the budget at the loop head.
            core::hint::spin_loop();
            continue;
        };
        cursor = index + 1;
        #[cfg(feature = "disk-suite")]
        {
            let timer_earliest = family.processes[..family.proc_high]
                .iter()
                .flatten()
                .filter(|process| process.zombie.is_none())
                .filter_map(|process| process.real_timer.deadline())
                .min();
            let waiter_earliest = family.threads[..family.thread_high]
                .iter()
                .flatten()
                .filter_map(|thread| match thread.state {
                    State::ClockSleeping(sleep) => Some(sleep.deadline),
                    State::SignalWaiting(wait) => wait.deadline,
                    State::FileWaiting(_, deadline) => deadline,
                    State::FutexWaiting {
                        deadline: Some(deadline),
                        ..
                    } => Some(deadline),
                    State::Polling {
                        timeout: Some(timeout),
                        ..
                    } => Some(timeout.deadline),
                    _ => None,
                })
                .min();
            let ready_count = family.threads[..family.thread_high]
                .iter()
                .flatten()
                .filter(|thread| matches!(thread.state, State::Ready))
                .count();
            let slice_deadline = if ready_count > 1 {
                crate::arch::time::CLOCK
                    .accounting_time()
                    .ok()
                    .map(|(freq, _)| {
                        let quantum = (freq / 100).max(1);
                        crate::arch::time::ticks().saturating_add(quantum)
                    })
            } else {
                None
            };
            let earliest = [timer_earliest, waiter_earliest, slice_deadline]
                .into_iter()
                .flatten()
                .min();
            let current_thread = family.threads[index].as_ref().expect("ready thread");
            let current_proc = family.processes[current_thread.proc_idx]
                .as_ref()
                .expect("ready thread process");
            let current_fatal = current_proc.real_timer.deadline().filter(|_| {
                current_proc
                    .signals
                    .alarm_terminates_for(&current_thread.signals)
            });
            crate::arch::watchdog::publish_alarm(earliest, current_fatal);
        }
        let (space_pointer, context, proc_idx, tgid, tid) = {
            let thread = family.threads[index].as_mut().expect("ready thread");
            let context = thread.context.take();
            let process = family.processes[thread.proc_idx]
                .as_mut()
                .expect("ready process");
            assert!(context.is_some() || (!thread.started && process.tgid == root));
            thread.started = true;
            (
                process.space.as_mut().expect("ready space") as *mut UserAddressSpace<'_, '_>,
                context,
                thread.proc_idx,
                process.tgid,
                thread.tid,
            )
        };
        let identity = family
            .table
            .lookup(tgid)
            .expect("reserved running identity")
            .with_tid(tid);
        gensokyo::task::current::publish(identity);
        // SAFETY: slots do not mutate while U runs, space/context stay live,
        // the single hart is in non-interruptible S mode, and the slice APIs
        // clear all active borrows and restore kernel roots before return.
        crate::cpu::begin();
        let event = if let Some(context) = context {
            family.resumptions = family.resumptions.saturating_add(1);
            unsafe { family.active_roots.resume_user(space_pointer, &context) }
        } else {
            unsafe {
                family
                    .active_roots
                    .enter_user_slice(space_pointer, entry.pc, entry.stack, 0)
            }
        };
        user_identity_clear();
        let keep_slice_cursor = matches!(
            event,
            UserEvent::File { .. }
                | UserEvent::Process { .. }
                | UserEvent::Thread { .. }
                | UserEvent::Signal { .. }
                | UserEvent::Memory { .. }
                | UserEvent::PageFault { .. }
        );
        match event {
            UserEvent::Process {
                mut context,
                request,
            } => {
                let [a0, a1, a2] = request.args;
                let value = match request.number {
                    129 => family.kill(tgid, a0, a1),
                    crate::syscall::SYS_TKILL => family.tkill(tgid, None, a0, a1),
                    crate::syscall::SYS_TGKILL => family.tkill(tgid, Some(a0), a1, a2),
                    154 => family.table.setpgid(tgid, a0, a1).map_or_else(|e| e, |_| 0),
                    155 | 156 => {
                        let target = if a0 == 0 {
                            Some(tgid)
                        } else {
                            ProcessId::try_from(a0 as u32).ok()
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
                        .setsid(tgid)
                        .map_or_else(|e| e, |p| i64::from(p.get())),
                    _ => unreachable!("decoded process request"),
                };
                context.set_return(value as usize);
                if let Some(caller) = family.threads[index].as_mut() {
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
                let space = family.processes[proc_idx]
                    .as_ref()
                    .expect("sleep process")
                    .space
                    .as_ref()
                    .expect("live space");
                let value = match crate::syscall::sleep_request(request, space) {
                    Ok(sleep) => {
                        if sleep.deadline > crate::arch::time::ticks() {
                            family.threads[index].as_mut().expect("sleep caller").state =
                                State::ClockSleeping(sleep);
                        }
                        0
                    }
                    Err(error) => error,
                };
                context.set_return(value as usize);
                family.threads[index]
                    .as_mut()
                    .expect("sleep caller")
                    .context = Some(context);
            }
            UserEvent::Thread {
                mut context,
                request,
            } if request.number == 221 => {
                family.refresh_proc(&mut filesystem, Some(tgid.get()));
                let mut view = filesystem_view(&mut filesystem);
                let replacement = {
                    let process = family.processes[proc_idx].as_ref().expect("exec process");
                    (|| {
                        let mut input = gensokyo::exec::Input::capture(
                            process.space.as_ref().expect("old mm"),
                            request.args[0],
                            request.args[1],
                            request.args[2],
                        )?;
                        let files = process.files.as_ref().expect("exec files");
                        let path = files.resolve_path(
                            &mut view,
                            gensokyo::exec::copy_bytes(&input.path)?,
                            -100,
                        )?;
                        let (node, file_len, exec_path) = resolve_exec_image(
                            &mut view,
                            files,
                            &path,
                            tgid.get(),
                            &process.exec_path,
                            &mut input,
                        )?;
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
                        .map(|image| (image, ProcComm::from_path(&exec_path), exec_path))
                    })()
                };
                match replacement {
                    Err(error) => {
                        context.set_return(error as usize);
                        family.threads[index].as_mut().expect("exec thread").context =
                            Some(context);
                    }
                    Ok((image, comm, exec_path)) => {
                        // Terminate sibling threads first so only the caller's
                        // main identity continues in the new address space.
                        for other_idx in 0..family.threads.len() {
                            if other_idx == index {
                                continue;
                            }
                            if family.threads[other_idx]
                                .as_ref()
                                .is_some_and(|t| t.proc_idx == proc_idx)
                            {
                                let dead = family.threads[other_idx].take().expect("sibling");
                                family.trim_thread_high();
                                if dead.tid != tgid && family.table.thread_group(dead.tid).is_some()
                                {
                                    family
                                        .table
                                        .exit_thread(dead.tid)
                                        .expect("owned sibling tid");
                                }
                            }
                        }
                        family.finish_thread_and_wake(index, false);
                        let caller = family.threads[index].as_mut().expect("exec thread");
                        if caller.tid != tgid && family.table.thread_group(caller.tid).is_some() {
                            family
                                .table
                                .exit_thread(caller.tid)
                                .expect("owned caller tid");
                            caller.tid = tgid;
                        }
                        caller.thread = gensokyo::task::thread::ThreadState::new();
                        // Preserve caller signal mask and pending signals across execve(2).
                        caller.signal_frames = [0; 4];
                        caller.context = Some(UserContext::fresh(image.entry, image.stack));
                        let process = family.processes[proc_idx].as_mut().expect("exec process");
                        process.live_threads = 1;
                        process.files.as_mut().expect("exec files").close_exec();
                        process.signals.exec_reset();
                        let old = process.space.replace(image.space).expect("old exec mm");
                        // SAFETY: restore kernel roots before dropping the replaced
                        // address space so no retired user/table frames remain active.
                        unsafe { family.active_roots.restore_if_active(old.roots()) };
                        process
                            .usage
                            .observe_resident_peak(old.peak_resident_pages());
                        family.refused_breaks =
                            family.refused_breaks.saturating_add(old.refused_breaks());
                        drop(old);
                        process.comm = comm;
                        process.exec_path = exec_path;
                        // Waiters requeued from another process can retain
                        // an old address-space key after this mm is replaced.
                        process.futex_image = process.futex_image.wrapping_add(1);
                        process.membarrier = Default::default();
                        let mut old_shm = core::mem::take(&mut process.shm_attaches);
                        family
                            .shm
                            .detach_all(&mut old_shm, tgid.get() as i32, shm_now_secs());
                        family.table.mark_exec(tgid);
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
                        let process = family.processes[proc_idx].as_ref().expect("times caller");
                        let result = (|| {
                            let (frequency, elapsed) = crate::arch::time::CLOCK
                                .accounting_time()
                                .map_err(|_| -5i64)?;
                            let value = gensokyo::task::accounting::abi_ticks(elapsed, frequency)?;
                            if a[0] != 0 {
                                let raw = process.usage.tms(crate::cpu::snapshot(), frequency)?;
                                let space = process.space.as_ref().expect("times space");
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
                            let space = family.processes[proc_idx]
                                .as_ref()
                                .expect("sysinfo process")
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
                        let who = a[0] as u32 as i32;
                        let thread = family.threads[index].as_ref().expect("getrusage thread");
                        let process = family.processes[proc_idx]
                            .as_ref()
                            .expect("getrusage process");
                        let space = process.space.as_ref().expect("getrusage space");
                        let result = (|| {
                            let (frequency, _) = crate::arch::time::CLOCK
                                .accounting_time()
                                .map_err(|_| -5i64)?;
                            let bytes = if who == 1 {
                                let mut thread_usage = gensokyo::task::accounting::Usage::default();
                                thread_usage.own = thread.own_cpu;
                                thread_usage.getrusage(
                                    who,
                                    crate::cpu::snapshot(),
                                    space.peak_resident_pages(),
                                    frequency,
                                )?
                            } else {
                                process.usage.getrusage(
                                    who,
                                    crate::cpu::snapshot(),
                                    space.peak_resident_pages(),
                                    frequency,
                                )?
                            };
                            space
                                .copy_to_user(a[1], &bytes)
                                .map_err(|_| crate::syscall::ERRNO_EFAULT)?;
                            Ok(0)
                        })();
                        result.unwrap_or_else(|e| e)
                    }
                    96 => {
                        let thread = family.threads[index].as_mut().expect("thread caller");
                        thread.thread.set_tid_address(a[0]);
                        thread.tid.get() as i64
                    }
                    99 => {
                        if family.threads[index]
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
                        let req_tid = a[0] as u32 as i32;
                        let target = if req_tid == 0 {
                            Some(tid.get())
                        } else if req_tid > 0 {
                            Some(req_tid as u32)
                        } else {
                            None
                        };
                        let head = target
                            .and_then(|id| {
                                family.threads.iter().flatten().find(|t| t.tid.get() == id)
                            })
                            .map(|t| t.thread.robust_head());
                        match head {
                            None => -3,
                            Some(head) => {
                                let space = family.processes[proc_idx]
                                    .as_ref()
                                    .expect("thread process")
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
                    crate::syscall::SYS_SCHED_SETPARAM
                    | crate::syscall::SYS_SCHED_SETSCHEDULER
                    | crate::syscall::SYS_SCHED_GETSCHEDULER
                    | crate::syscall::SYS_SCHED_GETPARAM
                    | crate::syscall::SYS_SCHED_SETAFFINITY => {
                        let req_id = a[0] as u32 as i32;
                        let target_idx = if req_id == 0 {
                            Some(index)
                        } else if req_id > 0 {
                            family.threads.iter().position(|slot| {
                                slot.as_ref().is_some_and(|t| t.tid.get() == req_id as u32)
                            })
                        } else {
                            None
                        };
                        match (request.number, target_idx) {
                            (_, None) if req_id < 0 => -22,
                            (_, None) => -3,
                            (crate::syscall::SYS_SCHED_GETSCHEDULER, Some(tidx)) => {
                                i64::from(family.threads[tidx].as_ref().unwrap().sched_policy)
                            }
                            (crate::syscall::SYS_SCHED_GETPARAM, Some(tidx)) => {
                                if a[1] == 0 {
                                    -22
                                } else {
                                    let prio =
                                        family.threads[tidx].as_ref().unwrap().sched_priority;
                                    let space = family.processes[proc_idx]
                                        .as_ref()
                                        .expect("sched caller")
                                        .space
                                        .as_ref()
                                        .expect("live space");
                                    if space.check_writable(a[1], 4).is_err()
                                        || space.copy_to_user(a[1], &prio.to_le_bytes()).is_err()
                                    {
                                        -14
                                    } else {
                                        0
                                    }
                                }
                            }
                            (crate::syscall::SYS_SCHED_SETPARAM, Some(tidx)) => {
                                if a[1] == 0 {
                                    -22
                                } else {
                                    let space = family.processes[proc_idx]
                                        .as_ref()
                                        .expect("sched caller")
                                        .space
                                        .as_ref()
                                        .expect("live space");
                                    let mut raw = [0u8; 4];
                                    if space.check_readable(a[1], 4).is_err()
                                        || space.copy_from_user(a[1], &mut raw).is_err()
                                    {
                                        -14
                                    } else {
                                        let prio = i32::from_le_bytes(raw);
                                        let t = family.threads[tidx].as_mut().unwrap();
                                        let base = t.sched_policy & !0x4000_0000;
                                        let valid = match base {
                                            1 | 2 => (1..=99).contains(&prio),
                                            0 | 3 | 5 => prio == 0,
                                            _ => false,
                                        };
                                        if valid {
                                            t.sched_priority = prio;
                                            0
                                        } else {
                                            -22
                                        }
                                    }
                                }
                            }
                            (crate::syscall::SYS_SCHED_SETSCHEDULER, Some(tidx)) => {
                                let policy = a[1] as u32 as i32;
                                let reset = policy & 0x4000_0000;
                                let base = policy & !0x4000_0000;
                                if a[2] == 0 {
                                    -22
                                } else {
                                    let space = family.processes[proc_idx]
                                        .as_ref()
                                        .expect("sched caller")
                                        .space
                                        .as_ref()
                                        .expect("live space");
                                    let mut raw = [0u8; 4];
                                    if space.check_readable(a[2], 4).is_err()
                                        || space.copy_from_user(a[2], &mut raw).is_err()
                                    {
                                        -14
                                    } else {
                                        let prio = i32::from_le_bytes(raw);
                                        let valid = match base {
                                            1 | 2 => (1..=99).contains(&prio),
                                            0 | 3 | 5 => prio == 0,
                                            _ => false,
                                        };
                                        if valid {
                                            let t = family.threads[tidx].as_mut().unwrap();
                                            t.sched_policy = base | reset;
                                            t.sched_priority = prio;
                                            0
                                        } else {
                                            -22
                                        }
                                    }
                                }
                            }
                            (crate::syscall::SYS_SCHED_SETAFFINITY, Some(_)) => {
                                if a[1] == 0 {
                                    -22
                                } else {
                                    let space = family.processes[proc_idx]
                                        .as_ref()
                                        .expect("affinity caller")
                                        .space
                                        .as_ref()
                                        .expect("live space");
                                    let len = a[1].min(8);
                                    let mut raw = [0u8; 8];
                                    if space.check_readable(a[2], a[1]).is_err()
                                        || space.copy_from_user(a[2], &mut raw[..len]).is_err()
                                    {
                                        -14
                                    } else if raw[0] & 1 == 0 {
                                        // Single-core machine only exposes CPU 0.
                                        -22
                                    } else {
                                        0
                                    }
                                }
                            }
                            _ => unreachable!("decoded sched request"),
                        }
                    }
                    123 => {
                        let req_id = a[0] as u32 as i32;
                        let valid_pid =
                            if req_id == 0
                                || req_id as u32 == tid.get()
                                || req_id as u32 == tgid.get()
                            {
                                true
                            } else if req_id > 0 {
                                family
                                    .threads
                                    .iter()
                                    .flatten()
                                    .any(|t| t.tid.get() == req_id as u32)
                                    || family.processes.iter().flatten().any(|p| {
                                        p.tgid.get() == req_id as u32 && p.zombie.is_none()
                                    })
                            } else {
                                false
                            };
                        if !valid_pid {
                            -3
                        } else if a[1] < 8 || !a[1].is_multiple_of(8) {
                            -22
                        } else {
                            let space = family.processes[proc_idx]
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
                        let process = family.processes[proc_idx].as_mut().expect("timer caller");
                        let space = process.space.as_ref().expect("live space");
                        process
                            .real_timer
                            .dispatch(request, space)
                            .map_or_else(|e| e, |_| 0)
                    }
                    crate::syscall::SYS_MEMBARRIER => family.processes[proc_idx]
                        .as_mut()
                        .expect("membarrier caller")
                        .membarrier
                        .dispatch(a[0] as i32, a[1] as u32),
                    163 | 164 | 261 => family.rlimit(proc_idx, request).map_or_else(|e| e, |_| 0),
                    _ => unreachable!("decoded thread request"),
                };
                context.set_return(value as usize);
                family.threads[index]
                    .as_mut()
                    .expect("thread continuation")
                    .context = Some(context);
            }
            UserEvent::Signal { context, request }
                if request.number == crate::syscall::SYS_RT_SIGRETURN =>
            {
                let sigreturn_ok = {
                    let thread = family.threads[index].as_mut().expect("sigreturn thread");
                    let space = family.processes[proc_idx]
                        .as_ref()
                        .expect("sigreturn process")
                        .space
                        .as_ref()
                        .expect("live space");
                    thread.sigreturn(space, context.stack_pointer()).is_ok()
                };
                if !sigreturn_ok {
                    family.stop_process(proc_idx, Some(index), UserEnd::Signaled(SIGSEGV));
                }
            }
            UserEvent::Signal {
                mut context,
                request,
            } if request.number == crate::syscall::SYS_RT_SIGTIMEDWAIT => {
                let process = family.processes[proc_idx]
                    .as_ref()
                    .expect("signal wait process");
                let space = process.space.as_ref().expect("signal wait space");
                let thread = family.threads[index].as_mut().expect("signal wait thread");
                match SignalWait::capture(request.args, space) {
                    Ok(wait) => thread.state = State::SignalWaiting(wait),
                    Err(error) => context.set_return(error as usize),
                }
                thread.context = Some(context);
            }
            UserEvent::Signal {
                mut context,
                request,
            } => {
                let a = request.args;
                let value = match request.number {
                    134 => {
                        let signum = a[0] as u32 as i32;
                        let (rc, ignored) = {
                            let proc_slot =
                                family.processes[proc_idx].as_mut().expect("signal process");
                            let space = proc_slot.space.as_mut().expect("live space");
                            let sig = &mut proc_slot.signals;
                            let rc = sig.rt_sigaction(space, signum, a[1], a[2], a[3]);
                            let ignored = rc == 0
                                && a[1] != 0
                                && (1..=64).contains(&signum)
                                && sig.is_ignored(signum as u8);
                            (rc, ignored)
                        };
                        if ignored {
                            for other in family.threads.iter_mut().flatten() {
                                if other.proc_idx == proc_idx {
                                    other.signals.discard_pending(signum as u8);
                                }
                            }
                        }
                        rc
                    }
                    135 => {
                        let thread = family.threads[index].as_mut().expect("signal thread");
                        let process = family.processes[proc_idx].as_mut().expect("signal process");
                        let space = process.space.as_mut().expect("live space");
                        let value = process.signals.rt_sigprocmask_for(
                            &mut thread.signals,
                            space,
                            a[0] as u32 as i32,
                            a[1],
                            a[2],
                            a[3],
                        );
                        if value == 0 && a[1] != 0 && !family.child_signal_interested(proc_idx) {
                            family.processes[proc_idx]
                                .as_mut()
                                .expect("signal process")
                                .signals
                                .discard_child_exit();
                        }
                        value
                    }
                    _ => unreachable!("decoded signal request"),
                };
                context.set_return(value as usize);
                family.threads[index]
                    .as_mut()
                    .expect("signal thread")
                    .context = Some(context);
            }
            UserEvent::Memory {
                mut context,
                request,
            } if matches!(
                request.number,
                crate::syscall::SYS_SHMGET
                    | crate::syscall::SYS_SHMCTL
                    | crate::syscall::SYS_SHMAT
                    | crate::syscall::SYS_SHMDT
            ) =>
            {
                // SAFETY: restore kernel roots before shmat/shmdt mutates PTEs
                // so stale translations cannot outlive unmapped shared pages.
                unsafe { family.active_roots.restore_kernel() };
                let value = family.service_shm(proc_idx, request);
                context.set_return(value as usize);
                family.threads[index]
                    .as_mut()
                    .expect("shm memory thread")
                    .context = Some(context);
            }
            UserEvent::Memory {
                mut context,
                request,
            } => {
                // SAFETY: restore kernel roots before mmap/munmap/mprotect/mremap
                // mutates or frees user PTEs on the sole hart with SIE=0.
                unsafe { family.active_roots.restore_kernel() };
                let mut view = filesystem_view(&mut filesystem);
                let process = family.processes[proc_idx].as_mut().expect("memory caller");
                let value = process.files.as_mut().expect("live file state").memory(
                    &mut view,
                    process.space.as_mut().expect("live space"),
                    request,
                );
                context.set_return(value as usize);
                family.threads[index]
                    .as_mut()
                    .expect("memory thread")
                    .context = Some(context);
            }
            UserEvent::File {
                mut context,
                request,
            } if matches!(
                request.number,
                crate::syscall::SYS_PSELECT6 | crate::syscall::SYS_PPOLL
            ) =>
            {
                let result = {
                    let thread = family.threads[index].as_mut().expect("poll thread");
                    let process = family.processes[proc_idx].as_mut().expect("poll process");
                    thread
                        .start_poll(process, request)
                        .map_or_else(|e| e, |()| 0)
                };
                context.set_return(result as usize);
                family.threads[index].as_mut().expect("poll thread").context = Some(context);
            }
            UserEvent::File { context, request } => {
                family.service_file(index, &open_files, &mut filesystem, request, Some(context));
            }
            UserEvent::ExitThread(code) => {
                family.exit_thread(index, code);
            }
            UserEvent::Stopped(end) => {
                #[cfg(feature = "disk-suite")]
                if matches!(end, UserEnd::TimedOut { .. }) {
                    #[cfg(feature = "syscall-audit-detail")]
                    family.report_timeout_threads();
                    let delta = crate::cpu::finish();
                    if let Some(thread) = family.threads[index].as_mut() {
                        thread.own_cpu.add(delta);
                    }
                    if let Some(process) = family.processes[proc_idx].as_mut() {
                        process.usage.own.add(delta);
                    }
                    return Ok(family.result(end));
                }
                family.stop_process(proc_idx, Some(index), end);
            }
            UserEvent::Yielded(context) => {
                family.threads[index]
                    .as_mut()
                    .expect("yielding thread")
                    .context = Some(context);
            }
            UserEvent::PageFault { context, fault } => {
                // SAFETY: restore kernel roots before growing stack mappings or
                // terminating the faulting process on the sole hart with SIE=0.
                unsafe { family.active_roots.restore_kernel() };
                let stack_candidate = fault.fault_address >= gensokyo::mm::user::STACK_GROW_LOW
                    && fault.fault_address < gensokyo::mm::user::USER_VA_END
                    && fault.fault_address >= context.stack_pointer().saturating_sub(4096)
                    && {
                        #[cfg(target_arch = "riscv64")]
                        {
                            matches!(fault.cause, 13 | 15)
                        }
                        #[cfg(target_arch = "loongarch64")]
                        {
                            matches!(fault.cause, 1 | 2)
                        }
                    };
                let process = family.processes[proc_idx].as_mut().expect("fault process");
                let space = process.space.as_mut().expect("live space");
                let grew = stack_candidate && space.grow_stack_page(fault.fault_address).is_ok();
                if grew {
                    family.threads[index]
                        .as_mut()
                        .expect("fault thread")
                        .context = Some(context);
                } else if !space.file_eof_fault(fault.fault_address)
                    && family.threads[index]
                        .as_mut()
                        .expect("fault thread")
                        .deliver_fault_signal(
                            &mut process.signals,
                            space,
                            context,
                            fault.fault_address,
                        )
                        .is_ok()
                {
                    // Caught SIGSEGV handler frame installed; resume into handler.
                } else {
                    family.stop_process(proc_idx, Some(index), UserEnd::Faulted(fault));
                }
            }
            UserEvent::Fork {
                context,
                stack,
                flags,
                parent_tid,
                child_tid,
                tls,
            } => {
                family.threads[index]
                    .as_mut()
                    .expect("forking thread")
                    .context = Some(context);
                if flags & crate::syscall::CLONE_THREAD != 0 {
                    family.spawn_thread(index, stack, flags, parent_tid, child_tid, tls);
                } else {
                    family.fork(index, stack, flags, parent_tid, child_tid, kernel);
                }
            }
            UserEvent::Wait {
                context,
                pid,
                status,
                rusage,
                nohang,
            } => {
                let thread = family.threads[index].as_mut().expect("waiting thread");
                thread.context = Some(context);
                let target = if pid == -1 {
                    WaitTarget::Any
                } else if pid == 0 {
                    // Capture pgrp at syscall entry, not each later retry: a
                    // parent can change a blocked child's group meanwhile.
                    WaitTarget::Group(
                        family
                            .table
                            .lookup(tgid)
                            .expect("wait identity")
                            .group()
                            .get(),
                    )
                } else if pid < -1 {
                    WaitTarget::Group((-pid) as u32)
                } else {
                    WaitTarget::Pid(pid as u32)
                };
                thread.state = State::Waiting(Wait {
                    target,
                    status,
                    rusage,
                    nohang,
                });
            }
        }
        let delta = crate::cpu::finish();
        if let Some(thread) = family.threads[index].as_mut() {
            thread.own_cpu.add(delta);
        }
        if let Some(process) = family.processes[proc_idx].as_mut() {
            process.usage.own.add(delta);
        }
        if keep_slice_cursor
            && family.threads[index]
                .as_ref()
                .is_some_and(|thread| matches!(thread.state, State::Ready))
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
    assert!(
        open_files.live_descriptions() == 0,
        "family leaked open files"
    );
    assert_eq!(table.live_count(), 0, "family leaked task IDs");
    Ok(result)
}

/// Resolve script indirection before touching the candidate address space.
fn resolve_proc_exe(
    path: &[u8],
    current_pid: u32,
    current_exec_path: &[u8],
) -> Result<Vec<u8>, i64> {
    let canonical = crate::file::Files::canonical(path)?;
    if !current_exec_path.is_empty() && gensokyo::exec::is_proc_self_exe(&canonical, current_pid) {
        return gensokyo::exec::copy_bytes(current_exec_path);
    }
    gensokyo::exec::copy_bytes(path)
}

/// Each path uses the caller's cwd and the same permissions as a direct exec.
/// `/proc/self/exe` and `/proc/<pid>/exe` resolve to the caller's own image path.
fn resolve_exec_image(
    view: &mut Option<&mut dyn crate::file::FileSystem>,
    files: &crate::file::Files<'_>,
    original_path: &[u8],
    current_pid: u32,
    current_exec_path: &[u8],
    input: &mut gensokyo::exec::Input,
) -> Result<(crate::file::Node, u64, Vec<u8>), i64> {
    use gensokyo::exec::{script_header, MAX_SCRIPT_DEPTH, SCRIPT_HEADER_BYTES};
    let mut resolved = resolve_proc_exe(original_path, current_pid, current_exec_path)?;
    let (mut node, mut size) = open_exec_image(view, &resolved)?;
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
            return Ok((node, size, resolved));
        };
        if depth == MAX_SCRIPT_DEPTH {
            return Err(-40);
        }
        let path =
            files.resolve_path(view, gensokyo::exec::copy_bytes(script.interpreter)?, -100)?;
        let path = resolve_proc_exe(&path, current_pid, current_exec_path)?;
        (node, size) = open_exec_image(view, &path)?;
        input.redirect_script(&script, depth != 0)?;
        resolved = path;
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
