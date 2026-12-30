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
    signal::{ChildExit, SIGCHLD, SIGCHLD_MASK, SIGPIPE, SIGSEGV},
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
    siginfo: usize,
    nowait: bool,
    is_waitid: bool,
    want_exited: bool,
    want_stopped: bool,
    want_continued: bool,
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
    SignalSuspending {
        saved_mask: u64,
    },
    FileWaiting(crate::syscall::FileRequest, Option<u64>),
    IpcWaiting(crate::syscall::ThreadRequest, Option<u64>),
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

#[derive(Clone, Copy)]
struct ExtraLimits {
    fsize: gensokyo::task::resource::Limit,
    stack: gensokyo::task::resource::Limit,
    core: gensokyo::task::resource::Limit,
    memlock: gensokyo::task::resource::Limit,
}

impl Default for ExtraLimits {
    fn default() -> Self {
        Self {
            fsize: gensokyo::task::resource::Limit {
                soft: u64::MAX,
                hard: u64::MAX,
            },
            stack: gensokyo::task::resource::Limit {
                soft: gensokyo::elf::USER_STACK_BYTES,
                hard: gensokyo::elf::USER_STACK_BYTES,
            },
            core: gensokyo::task::resource::Limit {
                soft: 0,
                hard: u64::MAX,
            },
            memlock: gensokyo::task::resource::Limit {
                soft: 64 * 1024,
                hard: 64 * 1024,
            },
        }
    }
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
    #[cfg(feature = "disk-suite")]
    posix_timers: crate::itimer::PosixTimers,
    nofile: gensokyo::task::resource::NoFile,
    /// Lazily allocated on first mutation of RLIMIT_{FSIZE,STACK,CORE,MEMLOCK}
    /// to keep each Process table slot compact.
    extra_limits: Option<alloc::boxed::Box<ExtraLimits>>,
    personality: u32,
    usage: gensokyo::task::accounting::Usage,
    cred: gensokyo::task::cred::Credentials,
    /// Set whenever `cred` or `extra_limits.fsize` may have changed so normal
    /// context switches skip rebuilding `FsCred` and calling `files.set_cred`.
    cred_dirty: bool,
    nice: i8,
    ioprio: u16,
    pdeathsig: i32,
    dumpable: u8,
    no_new_privs: bool,
    child_subreaper: bool,
    timerslack_ns: u64,
    default_timerslack_ns: u64,
    live_threads: usize,
    zombie: Option<i32>,
    stopped_signal: Option<u8>,
    stop_unreported: bool,
    continued_unreported: bool,
    exited_flag: alloc::rc::Rc<core::cell::Cell<bool>>,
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
    altstack_sp: usize,
    altstack_flags: i32,
    altstack_size: usize,
}

impl Thread<'_, '_> {
    fn start_poll(
        &mut self,
        process: &mut Process<'_, '_, '_>,
        request: crate::syscall::FileRequest,
    ) -> Result<(), i64> {
        let args = request.args;
        let space = process.space.as_mut().expect("poll caller space");
        let (timeout, fds, mask_address, mask_size) = match request.number {
            crate::syscall::SYS_PSELECT6 => {
                let (pointer, size) = crate::poll::SelectFds::mask_argument(space, args[5])?;
                let timeout = crate::syscall::readiness_timeout(args[4], space)?;
                let fds = crate::poll::ReadyFds::Select(crate::poll::SelectFds::capture(
                    space,
                    args[0] as i32,
                    [args[1], args[2], args[3]],
                )?);
                (timeout, fds, pointer, size)
            }
            crate::syscall::SYS_EPOLL_PWAIT => {
                let files = process.files.as_ref().expect("epoll caller files");
                let fds = crate::poll::ReadyFds::Epoll(crate::poll::EpollWait::capture(
                    files,
                    space,
                    args[0] as u32 as i32,
                    args[1],
                    args[2] as u32 as i32,
                )?);
                let timeout = crate::syscall::readiness_timeout_ms(args[3] as u32 as i32)?;
                (timeout, fds, args[4], args[5])
            }
            crate::syscall::SYS_EPOLL_PWAIT2 => {
                let files = process.files.as_ref().expect("epoll caller files");
                let fds = crate::poll::ReadyFds::Epoll(crate::poll::EpollWait::capture(
                    files,
                    space,
                    args[0] as u32 as i32,
                    args[1],
                    args[2] as u32 as i32,
                )?);
                let timeout = crate::syscall::readiness_timeout(args[3], space)?;
                (timeout, fds, args[4], args[5])
            }
            _ => {
                let timeout = crate::syscall::readiness_timeout(args[2], space)?;
                let fds = crate::poll::ReadyFds::Poll(crate::poll::PollFds::capture(
                    space,
                    args[0],
                    args[1] as u32 as usize,
                    process.nofile.soft(),
                )?);
                (timeout, fds, args[3], args[4])
            }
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

    #[inline(never)]
    fn check_poll_ready(
        &mut self,
        files: &crate::file::Files<'_>,
        space: &mut UserAddressSpace<'_, '_>,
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
        space: &mut UserAddressSpace<'_, '_>,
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
            let space = process.space.as_mut().expect("signal waiter space");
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
            State::SignalSuspending { saved_mask } => {
                // Enter under the temporary mask, and restore the pre-sigsuspend
                // mask in the signal frame so rt_sigreturn returns to it with -EINTR.
                frame_mask = *saved_mask;
                Some(-4)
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
            | State::IpcWaiting(..)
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
    msg: gensokyo::sysv_ipc::MsgTable,
    sem: gensokyo::sysv_ipc::SemTable,
    locks: gensokyo::flock::LockTable,
    processes: Vec<Option<Process<'pool, 'storage, 'files>>>,
    threads: Vec<Option<Thread<'pool, 'storage>>>,
    /// Exclusive upper bounds of occupied slots so scheduler/waiter/timer scans
    /// scale with active tasks instead of total table capacity.
    proc_high: usize,
    thread_high: usize,
    root: ProcessId,
    /// Monotonic generation bumped on `setpgid`/`setsid`/reparent so the
    /// stack-resident `id_cache` in `run_family` stays coherent with zero
    /// per-process heap footprint.
    identity_gen: u32,
    root_end: Option<UserEnd>,
    resumptions: usize,
    refused_breaks: usize,
    children: usize,
    reaped: usize,
    zombie_count: usize,
    wait_event_dirty: bool,
    file_blocks: usize,
    futex_seq: u64,
    /// Exact count of threads currently parked in `State::FutexWaiting`,
    /// maintained across `fast_resume` handoffs and reconciled on slow scans.
    futex_waiter_count: usize,
    /// Conservative 64-bit bloom mask of `State::FutexWaiting` waiter keys
    /// (`1 << (((addr >> 2) ^ (addr >> 8)) & 63)` for `Private`, `u64::MAX` for
    /// `Shared`). Zero bit guarantees zero waiters at `uaddr`.
    futex_waiter_bloom: u64,
    /// Sticky flag set once any thread parks on a `FutexKey::Shared` key so
    /// private-only workloads skip the redundant shared-futex page walk on exit.
    ever_shared_futex: bool,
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

/// Scoped single-hart context allowing non-blocking file/socket/pipe I/O
/// syscalls (`read`/`write`/`pread64`/`pwrite64`/`lseek`/`fstat`/`sendto`/
/// `recvfrom`) to complete inline inside the trap handler without unwinding
/// through `UserContext` and the outer scheduler loop.
struct FastFileCtx {
    files: *mut crate::file::Files<'static>,
    pool: *const gensokyo::fd::OpenFiles<crate::file::Target>,
    fs: *mut Option<&'static mut dyn crate::file::FileSystem>,
    ext4_cache:
        *mut Option<alloc::boxed::Box<gensokyo::mm::ext4_cache::Ext4PageCache<'static, 'static>>>,
    space: *mut UserAddressSpace<'static, 'static>,
    signals: *mut gensokyo::task::signal::SignalState,
    thread_signals: *mut gensokyo::task::signal::ThreadSignals,
    thread_state: *mut gensokyo::task::thread::ThreadState,
    signal_frames: *mut [usize; 4],
    current_tgid: u32,
    current_tid: u32,
    current_thread_idx: u16,
    express_pre_wait: bool,
    altstack_flags: i32,
    single_threaded: bool,
    nofile: usize,
    locks_empty: bool,
    allow_ipc_fast: bool,
    single_waiter: bool,
    no_hooks: bool,
    no_specials: bool,
    /// Pre-folded slice invariant: `!files.is_null() && locks_empty && no_hooks
    /// && no_specials && (*files).is_root_fs_cred()`. Collapses 6 guards in the
    /// direct `unlinkat`/`openat` express leaves into a single byte check.
    fs_leaf_ok: bool,
    /// Adaptive 1-bit predictor set after a `pos == 0` write into a freshly
    /// created empty RAM file and cleared whenever a pre-promoted file is closed
    /// without being written (`0k_create` pays zero pre-promotion/demotion cost,
    /// while `1k/4k/10k_create` pre-promotes stashed frames for pure-asm writes).
    create_write_hint: bool,
    /// Conservative flag set whenever any non-pipe cache (`cached_fd`, `dz`,
    /// `udp_cache`, `cached_sock`, `extra_valid_mask`, `cache`, `sig_cache`,
    /// `user2`/`iov`/`clock`, `null`/`zero` masks, `proc_sig`/`sig_actions`,
    /// `stat_valid`) may be populated, letting `switch_trap_globals_to_peer`
    /// skip ~18 invalidation checks in one branch during steady-state pipe rings.
    non_pipe_caches_dirty: bool,
    /// Per-call budget charge for heavier non-RAM/socket/memory/slow syscalls
    /// under `CALL_QUANTUM_SHARED` (`ready_snapshot in 3..=8`), keeping 64-call
    /// fairness for UDP/pipe/cyclictest while regular RAM-file express I/O uses 1.
    shared_heavy_cost: usize,
    /// Earliest sleeping RT thread wakeup deadline (`0` = none). Checked on
    /// fast/express syscalls of `SCHED_OTHER` threads so RT wakeups are never
    /// delayed past their deadline while avoiding 1-call scheduler thrashing.
    rt_deadline: u64,
    /// Conservative 64-bit bloom mask of currently parked `FutexWaiting` keys;
    /// a zero bit for `uaddr` proves no thread waits on `uaddr` so `FUTEX_WAKE`
    /// returns `0` inline in the express trap lane.
    futex_waiter_bloom: u64,
    pre_wait: Option<Option<u64>>,
    cache: crate::file::SliceCache,
    /// Rust-side companion pointers for `crate::user::EXPRESS_ASM_CTX`.
    cached_desc: *mut gensokyo::fd::Description<crate::file::Target>,
    cached_ram_node: *const gensokyo::fs::ramfs::RawFileNode,
    /// 16-slot direct-mapped cache (`fd & 15`) of datagram socket descriptions
    /// backed by a single-cycle `u16` validity mask so `iperf3 -u -P 5` (5 UDP
    /// fds) and `BASIC_UDP` hit O(1) without calling `populate_express_fd_cache`.
    udp_cache_mask: u16,
    udp_cache_fds: [u16; 16],
    udp_cache_descs: [*mut gensokyo::fd::Description<crate::file::Target>; 16],
    /// Cached socket fd/description for zero-lookup express `sendto`/`recvfrom`.
    cached_sock_fd: usize,
    cached_sock_desc: *mut gensokyo::fd::Description<crate::file::Target>,
    /// 32-slot direct-mapped user-page cache (`(va >> 12) & 31`) backed by a
    /// single-cycle `u32` validity bitmask so multi-page rings (`netperf` 16 KiB
    /// rings, `lmbench bw_file_rd` 64 KiB buffers) avoid page-table walks while
    /// context switches invalidate all 32 slots in one store (`extra_valid_mask = 0`).
    extra_valid_mask: u32,
    extra_va_pages: [usize; 32],
    extra_pa_rw: [usize; 32],
    /// Monotonic `UserAddressSpace::tlb_tag()` corresponding to the currently
    /// cached direct-map user-page slots (`user_va_page`, `user2_va_page`,
    /// `iov_va_page`, `clock_va_page`, `extra_*`). When `FastFileGuard::arm`
    /// observes the identical non-zero tag, no PTE was unmapped, downgraded,
    /// or replaced since those translations were validated, so warm `.rodata`/
    /// stack/clock slots survive `clone`/`futex`/`ExitThread` boundaries.
    cached_space_tlb_tag: u64,
    /// Cached RX/stack translations for zero-walk in-trap signal delivery/return.
    sig_cache: crate::signal_frame::SignalFastCache,
}

struct FastFileCell(core::cell::UnsafeCell<FastFileCtx>);
// SAFETY: accessed solely on the single hart with S-mode interrupts disabled
// (SIE=0 / CRMD.IE=0) while `FastFileGuard` is live on `run_family`'s stack.
unsafe impl Sync for FastFileCell {}

static FAST_FILE_CTX: FastFileCell = FastFileCell(core::cell::UnsafeCell::new(FastFileCtx {
    files: core::ptr::null_mut(),
    pool: core::ptr::null(),
    fs: core::ptr::null_mut(),
    ext4_cache: core::ptr::null_mut(),
    space: core::ptr::null_mut(),
    signals: core::ptr::null_mut(),
    thread_signals: core::ptr::null_mut(),
    thread_state: core::ptr::null_mut(),
    signal_frames: core::ptr::null_mut(),
    current_tgid: 0,
    current_tid: 0,
    current_thread_idx: u16::MAX,
    express_pre_wait: false,
    altstack_flags: 2,
    single_threaded: false,
    nofile: 0,
    locks_empty: false,
    allow_ipc_fast: false,
    single_waiter: false,
    no_hooks: false,
    no_specials: false,
    fs_leaf_ok: false,
    create_write_hint: false,
    non_pipe_caches_dirty: true,
    shared_heavy_cost: 1,
    rt_deadline: 0,
    futex_waiter_bloom: 0,
    pre_wait: None,
    cache: crate::file::SliceCache::new(),
    cached_desc: core::ptr::null_mut(),
    cached_ram_node: core::ptr::null(),
    udp_cache_mask: 0,
    udp_cache_fds: [u16::MAX; 16],
    udp_cache_descs: [core::ptr::null_mut(); 16],
    cached_sock_fd: crate::user::EXPRESS_INVALID_FD,
    cached_sock_desc: core::ptr::null_mut(),
    extra_valid_mask: 0,
    extra_va_pages: [usize::MAX; 32],
    extra_pa_rw: [0; 32],
    cached_space_tlb_tag: 0,
    sig_cache: crate::signal_frame::SignalFastCache::new(),
}));

#[inline(always)]
unsafe fn invalidate_express_cached_fd(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
) {
    asm.cached_fd = crate::user::EXPRESS_INVALID_FD;
    asm.desc_offset_ptr = core::ptr::null_mut();
    asm.file_ptrs = core::ptr::null();
    asm.file_len_ptr = core::ptr::null_mut();
    asm.file_cap = 0;
    asm.file_zero_cap = 0;
    asm.file_zero_mask = 0;
    asm.pipe_w_fd = crate::user::EXPRESS_INVALID_FD;
    asm.pipe_r_fd = crate::user::EXPRESS_INVALID_FD;
    asm.mtime_synced = 0;
    ctx.cached_desc = core::ptr::null_mut();
    ctx.cached_ram_node = core::ptr::null();
    ctx.udp_cache_mask = 0;
    ctx.cached_sock_fd = crate::user::EXPRESS_INVALID_FD;
    ctx.cached_sock_desc = core::ptr::null_mut();
}

/// Targeted fd invalidation on express `close(fd)` preserving unrelated fd
/// classification masks and cached socket/UDP slots.
#[inline(always)]
unsafe fn invalidate_express_fd_slot(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    fd: usize,
) {
    ctx.cache.invalidate_fds();
    ctx.non_pipe_caches_dirty = true;
    asm.stat_valid = 0;
    if asm.pipe_w_fd == fd {
        asm.pipe_w_fd = crate::user::EXPRESS_INVALID_FD;
    }
    if asm.pipe_r_fd == fd {
        asm.pipe_r_fd = crate::user::EXPRESS_INVALID_FD;
    }
    if asm.cached_fd == fd {
        asm.cached_fd = crate::user::EXPRESS_INVALID_FD;
        asm.desc_offset_ptr = core::ptr::null_mut();
        asm.file_ptrs = core::ptr::null();
        asm.file_len_ptr = core::ptr::null_mut();
        asm.file_cap = 0;
        asm.file_zero_cap = 0;
        asm.mtime_synced = 0;
        ctx.cached_desc = core::ptr::null_mut();
        ctx.cached_ram_node = core::ptr::null();
    }
    if fd < 64 && (asm.non_ram_fd_mask | asm.null_write_fd_mask | asm.zero_read_fd_mask) != 0 {
        let clear = !(1u64 << fd);
        asm.non_ram_fd_mask &= clear;
        asm.null_write_fd_mask &= clear;
        asm.zero_read_fd_mask &= clear;
    }
    if ctx.cached_sock_fd == fd {
        ctx.cached_sock_fd = crate::user::EXPRESS_INVALID_FD;
        ctx.cached_sock_desc = core::ptr::null_mut();
    }
    let udp_slot = fd & 15;
    if ((ctx.udp_cache_mask >> udp_slot) & 1) != 0 && usize::from(ctx.udp_cache_fds[udp_slot]) == fd
    {
        ctx.udp_cache_mask &= !(1u16 << udp_slot);
    }
}

/// Pre-arm `EXPRESS_ASM_CTX` and `FAST_FILE_CTX` directly from an express
/// regular RAM-file `openat` hit so the immediately following `write`/`read`/
/// `lseek` hits `asm.cached_fd` on the first call with zero fd-table re-probe.
///
/// # Safety / Invariant
/// `fd` was just allocated from a free descriptor slot; all live-fd caches
/// (`pipe_w_fd`, `pipe_r_fd`, `cached_sock_fd`, `udp_cache_*`, `null/zero` masks)
/// are cleared on close/arm and can never match a newly allocated `fd`. Only
/// `non_ram_fd_mask` can retain a bit from a prior `EBADF` probe on `fd`.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn prearm_express_ram_fd(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    fd: usize,
    desc_ptr: *mut gensokyo::fd::Description<crate::file::Target>,
    raw_node: *const gensokyo::fs::ramfs::RawFileNode,
    status_flags: u32,
    freshly_created: Option<(*const *mut u8, usize, u8)>,
) {
    ctx.cache.invalidate_fds();
    ctx.non_pipe_caches_dirty = true;
    asm.stat_valid = 0;
    if fd < 64 && asm.non_ram_fd_mask != 0 {
        asm.non_ram_fd_mask &= !(1u64 << fd);
    }
    let (file_ptrs, file_len_ptr, file_cap, file_zero_cap, file_zero_mask, mtime_synced) =
        if let Some((promoted_ptrs, zero_cap, zero_mask)) = freshly_created {
            // Newly created 0-byte regular file: `file_cap == 0` forces non-zero
            // multi-write paths into Rust `try_express_io`, while a non-zero
            // `file_zero_cap` + `promoted_ptrs` enables pure-assembly
            // `.Lasm_write_cap_miss` on `lat_fs 1k/4k/10k` with zero Rust calls.
            let len_ptr = unsafe { gensokyo::fs::ramfs::RawFileNode::express_len_ptr(raw_node) };
            (promoted_ptrs, len_ptr, 0usize, zero_cap, zero_mask, true)
        } else {
            let (ptrs, len_ptr, cap, synced) =
                unsafe { gensokyo::fs::ramfs::RawFileNode::express_meta(raw_node) };
            (ptrs, len_ptr, cap, 0usize, 0u8, synced)
        };
    if file_len_ptr.is_null() {
        unsafe { invalidate_express_cached_fd(ctx, asm) };
        return;
    }
    ctx.cached_desc = desc_ptr;
    ctx.cached_ram_node = raw_node;
    ctx.non_pipe_caches_dirty = true;
    asm.cached_fd = fd;
    asm.desc_offset_ptr = unsafe { &mut (*desc_ptr).offset as *mut u64 };
    asm.file_ptrs = file_ptrs;
    asm.file_len_ptr = file_len_ptr;
    asm.file_cap = file_cap;
    asm.file_zero_cap = file_zero_cap;
    asm.file_zero_mask = file_zero_mask;
    asm.cached_flags = status_flags;
    asm.mtime_synced = u8::from(mtime_synced);
}

#[inline(always)]
unsafe fn invalidate_express_fd(ctx: &mut FastFileCtx, asm: &mut crate::user::ExpressAsmCtx) {
    ctx.cache.invalidate_fds();
    ctx.non_pipe_caches_dirty = true;
    asm.stat_valid = 0;
    asm.pipe_w_fd = crate::user::EXPRESS_INVALID_FD;
    asm.pipe_r_fd = crate::user::EXPRESS_INVALID_FD;
    if asm.cached_fd != crate::user::EXPRESS_INVALID_FD
        || asm.non_ram_fd_mask != 0
        || asm.null_write_fd_mask != 0
        || asm.zero_read_fd_mask != 0
        || ctx.udp_cache_mask != 0
        || ctx.cached_sock_fd != crate::user::EXPRESS_INVALID_FD
    {
        asm.non_ram_fd_mask = 0;
        asm.null_write_fd_mask = 0;
        asm.zero_read_fd_mask = 0;
        unsafe { invalidate_express_cached_fd(ctx, asm) };
    }
}

#[inline(always)]
fn record_express_dz_window(asm: &mut crate::user::ExpressAsmCtx, buf: usize, count: usize) {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let lo = buf & !(PAGE - 1);
    let hi = buf.saturating_add(count).saturating_add(PAGE - 1) & !(PAGE - 1);
    if lo < hi {
        if asm.dz_va_lo < asm.dz_va_hi && lo <= asm.dz_va_hi && hi >= asm.dz_va_lo {
            asm.dz_va_lo = asm.dz_va_lo.min(lo);
            asm.dz_va_hi = asm.dz_va_hi.max(hi);
        } else {
            asm.dz_va_lo = lo;
            asm.dz_va_hi = hi;
        }
    }
}

#[inline(always)]
unsafe fn invalidate_express_user_pages(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
) {
    asm.dz_va_lo = 0;
    asm.dz_va_hi = 0;
    asm.user_va_page = usize::MAX;
    asm.user_pa_rw = 0;
    asm.user2_va_page = usize::MAX;
    asm.user2_pa_rw = 0;
    asm.iov_va_page = usize::MAX;
    asm.iov_pa = 0;
    asm.clock_va_page = usize::MAX;
    asm.clock_pa_rw = 0;
    asm.stat_valid = 0;
    ctx.extra_valid_mask = 0;
    ctx.cached_space_tlb_tag = 0;
}

/// Range-filtered invalidation of cached user-page direct-map entries after
/// `munmap([lo, hi))` or `mprotect([lo, hi))`, keeping hot stack/libc
/// translations alive when the modified range does not overlap them.
#[inline(always)]
unsafe fn invalidate_express_user_pages_range(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    lo: usize,
    hi: usize,
) {
    if lo < asm.dz_va_hi && hi > asm.dz_va_lo {
        asm.dz_va_lo = 0;
        asm.dz_va_hi = 0;
    }
    if asm.user_va_page >= lo && asm.user_va_page < hi {
        asm.user_va_page = usize::MAX;
        asm.user_pa_rw = 0;
    }
    if asm.user2_va_page >= lo && asm.user2_va_page < hi {
        asm.user2_va_page = usize::MAX;
        asm.user2_pa_rw = 0;
    }
    if asm.iov_va_page >= lo && asm.iov_va_page < hi {
        asm.iov_va_page = usize::MAX;
        asm.iov_pa = 0;
    }
    if asm.clock_va_page >= lo && asm.clock_va_page < hi {
        asm.clock_va_page = usize::MAX;
        asm.clock_pa_rw = 0;
    }
    asm.stat_valid = 0;
    let mut mask = ctx.extra_valid_mask;
    if mask != 0 {
        if hi.saturating_sub(lo) >= 32 * gensokyo::mm::paging::PAGE_SIZE {
            ctx.extra_valid_mask = 0;
        } else {
            let mut rem = mask;
            while rem != 0 {
                let slot = rem.trailing_zeros() as usize;
                rem &= rem - 1;
                let va = ctx.extra_va_pages[slot];
                if va >= lo && va < hi {
                    mask &= !(1u32 << slot);
                }
            }
            ctx.extra_valid_mask = mask;
        }
    }
    ctx.cached_space_tlb_tag = 0;
}

/// Clear cached user-page direct-map translations after an in-trap `brk` shrink
/// or rollback unmaps pages from the active user address space.
#[inline]
pub fn invalidate_express_user_pages_global() {
    // SAFETY: sole hart, S/PLV0 interrupts masked; no concurrent trap access.
    unsafe {
        let ctx = &mut *FAST_FILE_CTX.0.get();
        let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
        invalidate_express_user_pages(ctx, asm);
    }
}

struct FastFileGuard;

impl FastFileGuard {
    /// # Safety
    /// All pointers must remain valid, aligned, and exclusively accessible for
    /// the lifetime of the returned guard on the sole hart with S-mode IRQs off.
    #[allow(clippy::too_many_arguments)]
    unsafe fn arm<'a, 'c, 'd>(
        files: *mut crate::file::Files<'a>,
        pool: &'a gensokyo::fd::OpenFiles<crate::file::Target>,
        fs: *mut Option<&mut dyn crate::file::FileSystem>,
        ext4_cache: *mut Option<alloc::boxed::Box<gensokyo::mm::ext4_cache::Ext4PageCache<'c, 'd>>>,
        space: *mut UserAddressSpace<'c, 'd>,
        signals: *mut gensokyo::task::signal::SignalState,
        thread_signals: *mut gensokyo::task::signal::ThreadSignals,
        thread_state: *mut gensokyo::task::thread::ThreadState,
        signal_frames: *mut [usize; 4],
        pid: u32,
        ppid: u32,
        tid: u32,
        thread_idx: u16,
        altstack_flags: i32,
        single_threaded: bool,
        nofile: usize,
        locks_empty: bool,
        budget: usize,
        allow_ipc_fast: bool,
        single_waiter: bool,
        no_hooks: bool,
        no_specials: bool,
        shared_heavy_cost: usize,
        rt_deadline: u64,
        futex_waiter_bloom: u64,
        sp_hint: usize,
    ) -> Self {
        // SAFETY: sole hart, SIE=0, no nested trap touches FAST_FILE_CTX or EXPRESS_ASM_CTX.
        let fsize_limit = unsafe { (*files).fsize_limit() };
        #[cfg(feature = "disk-suite")]
        let fatal_alarm = crate::arch::watchdog::has_fatal_alarm();
        #[cfg(not(feature = "disk-suite"))]
        let fatal_alarm = false;
        let asm_enabled = u8::from(
            !files.is_null()
                && no_hooks
                && budget > 0
                && !fatal_alarm
                && rt_deadline == 0
                && cfg!(all(
                    any(feature = "user-elf", feature = "disk-elf"),
                    not(feature = "user-probe"),
                    not(feature = "perf-profile")
                )),
        );
        unsafe {
            // Mutate fields in place instead of overwriting `ctx.cache` (already
            // reset by previous `FastFileGuard::drop` or static initialization),
            // saving ~200 B of memset on every trap exit/reentry.
            let ctx = &mut *FAST_FILE_CTX.0.get();
            ctx.files = files.cast();
            ctx.pool = pool as *const _;
            ctx.fs = fs.cast();
            ctx.ext4_cache = ext4_cache.cast();
            ctx.space = space.cast();
            ctx.signals = signals;
            ctx.thread_signals = thread_signals;
            ctx.thread_state = thread_state;
            ctx.signal_frames = signal_frames;
            ctx.current_tgid = pid;
            ctx.current_tid = tid;
            ctx.current_thread_idx = thread_idx;
            ctx.express_pre_wait = false;
            ctx.altstack_flags = altstack_flags;
            ctx.single_threaded = single_threaded;
            ctx.nofile = nofile;
            ctx.locks_empty = locks_empty;
            ctx.allow_ipc_fast = allow_ipc_fast;
            ctx.single_waiter = single_waiter;
            ctx.no_hooks = no_hooks;
            ctx.no_specials = no_specials;
            ctx.fs_leaf_ok = !files.is_null()
                && locks_empty
                && no_hooks
                && no_specials
                && (*files).is_root_fs_cred();
            ctx.non_pipe_caches_dirty = true;
            ctx.shared_heavy_cost = shared_heavy_cost;
            ctx.rt_deadline = rt_deadline;
            ctx.futex_waiter_bloom = futex_waiter_bloom;
            ctx.pre_wait = None;
            ctx.cached_desc = core::ptr::null_mut();
            ctx.cached_ram_node = core::ptr::null();
            ctx.udp_cache_mask = 0;
            ctx.cached_sock_fd = crate::user::EXPRESS_INVALID_FD;
            ctx.cached_sock_desc = core::ptr::null_mut();
            let space_tag = if space.is_null() {
                0
            } else {
                (*space).tlb_tag()
            };
            let preserve_user_pages = space_tag != 0 && space_tag == ctx.cached_space_tlb_tag;
            ctx.cached_space_tlb_tag = space_tag;
            if !preserve_user_pages {
                ctx.extra_valid_mask = 0;
            }
            ctx.sig_cache.reset();
            let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
            asm.cached_fd = crate::user::EXPRESS_INVALID_FD;
            asm.desc_offset_ptr = core::ptr::null_mut();
            asm.file_ptrs = core::ptr::null();
            asm.file_len_ptr = core::ptr::null_mut();
            asm.file_cap = 0;
            asm.file_zero_cap = 0;
            asm.dz_va_lo = 0;
            asm.dz_va_hi = 0;
            if preserve_user_pages {
                if sp_hint != 0 {
                    let sp_page = sp_hint & !(gensokyo::mm::paging::PAGE_SIZE - 1);
                    if sp_page != asm.user_va_page && sp_page != asm.user2_va_page {
                        if let Some((va_page, pa_rw)) = (*space).lookup_cached_rw_page(sp_hint) {
                            asm.user_va_page = va_page;
                            asm.user_pa_rw = pa_rw;
                        }
                    }
                }
            } else {
                if let Some((va_page, pa_rw)) = (!space.is_null() && sp_hint != 0)
                    .then(|| (*space).lookup_cached_rw_page(sp_hint))
                    .flatten()
                {
                    asm.user_va_page = va_page;
                    asm.user_pa_rw = pa_rw;
                } else {
                    asm.user_va_page = usize::MAX;
                    asm.user_pa_rw = 0;
                }
                asm.user2_va_page = usize::MAX;
                asm.user2_pa_rw = 0;
                asm.iov_va_page = usize::MAX;
                asm.iov_pa = 0;
                asm.clock_va_page = usize::MAX;
                asm.clock_pa_rw = 0;
            }
            asm.non_ram_fd_mask = 0;
            asm.null_write_fd_mask = 0;
            asm.zero_read_fd_mask = 0;
            asm.pipe_w_fd = crate::user::EXPRESS_INVALID_FD;
            asm.pipe_r_fd = crate::user::EXPRESS_INVALID_FD;
            asm.pipe_w_cost = if single_waiter { 32 } else { shared_heavy_cost };
            asm.pipe_w_single_waiter = u8::from(single_waiter);
            asm.proc_sig_pending_ptr = if signals.is_null() {
                core::ptr::null()
            } else {
                (*signals).pending_ptr()
            };
            asm.sig_actions_ptr = if single_threaded && !signals.is_null() {
                (*signals).actions_ptr()
            } else {
                core::ptr::null_mut()
            };
            if thread_signals.is_null() {
                asm.thread_sig_pending_ptr = core::ptr::null();
                asm.thread_sig_mask_ptr = core::ptr::null_mut();
            } else {
                asm.thread_sig_pending_ptr = (*thread_signals).pending_ptr();
                asm.thread_sig_mask_ptr = (*thread_signals).mask_ptr();
            }
            asm.budget = budget;
            // Pure-asm regular RAM-file I/O, `/dev/null`, `/dev/zero`, `stat`,
            // and `pselect6` cannot wake blocked waiters (`FileWaiting`/`Polling`);
            // charge 1 / `shared_heavy_cost` while pipe/socket writes still charge
            // higher fairness steps under `single_waiter`.
            asm.budget_step = 1;
            asm.heavy_step = shared_heavy_cost;
            asm.stat_step = shared_heavy_cost;
            asm.fsize_limit = fsize_limit;
            asm.cached_flags = 0;
            asm.cached_pid = pid;
            asm.cached_ppid = ppid;
            asm.cached_tid = tid;
            asm.enabled = asm_enabled;
            asm.mtime_synced = 0;
            asm.stat_valid = 0;
            asm.futex_waiter_bloom = futex_waiter_bloom;
        }
        Self
    }

    fn remaining_budget(&self) -> usize {
        // SAFETY: sole hart, SIE=0, guard is live.
        unsafe { (*crate::user::EXPRESS_ASM_CTX.0.get()).budget }
    }

    fn take_pre_wait(&self) -> Option<Option<u64>> {
        // SAFETY: sole hart, SIE=0, guard is live.
        unsafe { (*FAST_FILE_CTX.0.get()).pre_wait.take() }
    }
}

impl Drop for FastFileGuard {
    fn drop(&mut self) {
        // SAFETY: sole hart, SIE=0; clear pointers unconditionally before
        // `run_family` resumes touching `family` or `filesystem`.
        unsafe {
            let ctx = &mut *FAST_FILE_CTX.0.get();
            let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
            flush_unlink_run_if_active(ctx, asm, false);
            ctx.files = core::ptr::null_mut();
            ctx.pool = core::ptr::null();
            ctx.fs = core::ptr::null_mut();
            ctx.ext4_cache = core::ptr::null_mut();
            ctx.space = core::ptr::null_mut();
            ctx.signals = core::ptr::null_mut();
            ctx.thread_signals = core::ptr::null_mut();
            ctx.thread_state = core::ptr::null_mut();
            ctx.signal_frames = core::ptr::null_mut();
            ctx.current_tgid = 0;
            ctx.current_tid = 0;
            ctx.current_thread_idx = u16::MAX;
            ctx.express_pre_wait = false;
            ctx.altstack_flags = 2;
            ctx.single_threaded = false;
            ctx.fs_leaf_ok = false;
            ctx.create_write_hint = false;
            ctx.shared_heavy_cost = 1;
            // Fast calls cannot rename, unlink, mount or change credentials.
            // Drop any owned node lazily before any slow call or scheduler handoff.
            ctx.cache.reset();
            ctx.pre_wait = None;
            asm.enabled = 0;
            asm.budget = 0;
            asm.proc_sig_pending_ptr = core::ptr::null();
            asm.thread_sig_pending_ptr = core::ptr::null();
            asm.thread_sig_mask_ptr = core::ptr::null_mut();
            asm.sig_actions_ptr = core::ptr::null_mut();
            asm.stat_valid = 0;
            asm.null_write_fd_mask = 0;
            asm.zero_read_fd_mask = 0;
            invalidate_express_fd(ctx, asm);
            invalidate_express_user_pages(ctx, asm);
        }
    }
}

/// Two-register ABI return value for the assembly express syscall entry
/// (`a0`/`$r4` = syscall return value, `a1`/`$r5` = 1 if handled, 0 to fall back).
pub type ExpressResult = crate::user::ExpressReturn;

enum ExpressFdKind {
    CachedRam,
    Pipe(*mut gensokyo::fd::Description<crate::file::Target>),
    Udp(*mut gensokyo::fd::Description<crate::file::Target>),
    StreamSock(*mut gensokyo::fd::Description<crate::file::Target>),
    Other,
}

#[inline(never)]
unsafe fn populate_express_fd_cache(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    fd: usize,
) -> ExpressFdKind {
    let files = unsafe { &*ctx.files };
    let Some(desc_ptr) = (unsafe { files.raw_description_ptr(fd) }) else {
        if fd < 64 {
            asm.non_ram_fd_mask |= 1u64 << fd;
        }
        return ExpressFdKind::Other;
    };
    let desc = unsafe { &mut *desc_ptr };
    let crate::file::Target::Node { node, .. } = &desc.object else {
        // Keep pipes and loopback sockets off `non_ram_fd_mask` and return
        // `desc_ptr` directly so `try_express_io` avoids a second fd-table lookup.
        match &desc.object {
            crate::file::Target::Pipe(_) => return ExpressFdKind::Pipe(desc_ptr),
            crate::file::Target::Socket(socket) => {
                if socket.borrow().is_datagram() {
                    return ExpressFdKind::Udp(desc_ptr);
                }
                return ExpressFdKind::StreamSock(desc_ptr);
            }
            _ => {}
        }
        if fd < 64 {
            asm.non_ram_fd_mask |= 1u64 << fd;
        }
        return ExpressFdKind::Other;
    };
    let crate::file::Node::Memory(handle) = node else {
        if fd < 64 {
            asm.non_ram_fd_mask |= 1u64 << fd;
            if let Some(dev) = node.memory_device() {
                if matches!(dev, gensokyo::fs::vfs::DeviceKind::Null)
                    && (desc.status_flags & 3) != 0
                {
                    ctx.non_pipe_caches_dirty = true;
                    asm.null_write_fd_mask |= 1u64 << fd;
                } else if matches!(dev, gensokyo::fs::vfs::DeviceKind::Zero)
                    && (desc.status_flags & 3) != 1
                {
                    ctx.non_pipe_caches_dirty = true;
                    asm.zero_read_fd_mask |= 1u64 << fd;
                }
            }
        }
        return ExpressFdKind::Other;
    };
    let Some(raw_node) = handle.raw_file_node() else {
        if fd < 64 {
            asm.non_ram_fd_mask |= 1u64 << fd;
        }
        return ExpressFdKind::Other;
    };
    let (file_ptrs, file_len_ptr, file_cap, mtime_synced) =
        unsafe { gensokyo::fs::ramfs::RawFileNode::express_meta(raw_node) };
    if file_len_ptr.is_null() {
        if fd < 64 {
            asm.non_ram_fd_mask |= 1u64 << fd;
        }
        return ExpressFdKind::Other;
    }
    ctx.cached_desc = desc_ptr;
    ctx.cached_ram_node = raw_node;
    ctx.non_pipe_caches_dirty = true;
    asm.cached_fd = fd;
    asm.desc_offset_ptr = &mut desc.offset as *mut u64;
    asm.file_ptrs = file_ptrs;
    asm.file_len_ptr = file_len_ptr;
    asm.file_cap = file_cap;
    asm.file_zero_cap = 0;
    asm.cached_flags = desc.status_flags;
    asm.mtime_synced = u8::from(mtime_synced);
    ExpressFdKind::CachedRam
}

#[inline(always)]
unsafe fn refresh_express_file_meta(ctx: &FastFileCtx, asm: &mut crate::user::ExpressAsmCtx) {
    let (file_ptrs, file_len_ptr, file_cap, mtime_synced) =
        unsafe { gensokyo::fs::ramfs::RawFileNode::express_meta(ctx.cached_ram_node) };
    asm.file_ptrs = file_ptrs;
    asm.file_len_ptr = file_len_ptr;
    asm.file_cap = file_cap;
    asm.file_zero_cap = 0;
    asm.mtime_synced = u8::from(mtime_synced);
}

#[inline(always)]
fn lookup_cached_read_page(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    addr: usize,
) -> Option<*const u8> {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let page_va = addr & !(PAGE - 1);
    if page_va == asm.user_va_page {
        return Some(((asm.user_pa_rw & !(PAGE - 1)) + (addr & (PAGE - 1))) as *const u8);
    }
    if page_va == asm.user2_va_page {
        return Some(((asm.user2_pa_rw & !(PAGE - 1)) + (addr & (PAGE - 1))) as *const u8);
    }
    let slot = (page_va >> 12) & 31;
    if ((ctx.extra_valid_mask >> slot) & 1) != 0 && ctx.extra_va_pages[slot] == page_va {
        return Some(((ctx.extra_pa_rw[slot] & !(PAGE - 1)) + (addr & (PAGE - 1))) as *const u8);
    }
    None
}

#[inline(always)]
fn lookup_cached_write_page(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    addr: usize,
) -> Option<*mut u8> {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let page_va = addr & !(PAGE - 1);
    if page_va == asm.user_va_page && (asm.user_pa_rw & 1) != 0 {
        return Some(((asm.user_pa_rw & !(PAGE - 1)) + (addr & (PAGE - 1))) as *mut u8);
    }
    if page_va == asm.user2_va_page && (asm.user2_pa_rw & 1) != 0 {
        return Some(((asm.user2_pa_rw & !(PAGE - 1)) + (addr & (PAGE - 1))) as *mut u8);
    }
    let slot = (page_va >> 12) & 31;
    if ((ctx.extra_valid_mask >> slot) & 1) != 0
        && ctx.extra_va_pages[slot] == page_va
        && (ctx.extra_pa_rw[slot] & 1) != 0
    {
        return Some(((ctx.extra_pa_rw[slot] & !(PAGE - 1)) + (addr & (PAGE - 1))) as *mut u8);
    }
    None
}

#[inline(never)]
unsafe fn resolve_express_read_slow(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    space: &UserAddressSpace<'_, '_>,
    addr: usize,
    len: usize,
) -> Option<*const u8> {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let pa_rw = space.resolve_private_read_page(addr, len)?;
    ctx.non_pipe_caches_dirty = true;
    let page_va = addr & !(PAGE - 1);
    if asm.user_va_page != usize::MAX && asm.user_va_page != page_va {
        asm.user2_va_page = asm.user_va_page;
        asm.user2_pa_rw = asm.user_pa_rw;
    }
    asm.user_va_page = page_va;
    asm.user_pa_rw = pa_rw;
    let slot = (page_va >> 12) & 31;
    ctx.extra_va_pages[slot] = page_va;
    ctx.extra_pa_rw[slot] = pa_rw;
    ctx.extra_valid_mask |= 1u32 << slot;
    Some(((pa_rw & !(PAGE - 1)) + (addr & (PAGE - 1))) as *const u8)
}

#[inline(never)]
unsafe fn resolve_express_write_slow(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    space: &mut UserAddressSpace<'_, '_>,
    addr: usize,
    len: usize,
) -> Option<*mut u8> {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let tag_before = space.tlb_tag();
    let pa_rw = space.resolve_private_write_page(addr, len)?;
    ctx.non_pipe_caches_dirty = true;
    flush_pending_tlb(space);
    let page_va = addr & !(PAGE - 1);
    if page_va >= asm.dz_va_lo && page_va < asm.dz_va_hi {
        asm.dz_va_lo = 0;
        asm.dz_va_hi = 0;
    }
    if space.tlb_tag() != tag_before {
        // COW break or demand materialization replaced/populated page frames;
        // drop all other cached user-page translations (including any cached
        // `DEMAND_ZERO_PAGE` entries for fault-around neighbors).
        asm.dz_va_lo = 0;
        asm.dz_va_hi = 0;
        if asm.user2_va_page == page_va {
            asm.user2_va_page = usize::MAX;
        }
        if asm.iov_va_page == page_va {
            asm.iov_va_page = usize::MAX;
        }
        if asm.clock_va_page == page_va {
            asm.clock_va_page = usize::MAX;
        }
        asm.stat_valid = 0;
        ctx.extra_valid_mask = 0;
        ctx.cached_space_tlb_tag = space.tlb_tag();
    }
    if asm.user_va_page != usize::MAX && asm.user_va_page != page_va {
        asm.user2_va_page = asm.user_va_page;
        asm.user2_pa_rw = asm.user_pa_rw;
    }
    asm.user_va_page = page_va;
    asm.user_pa_rw = pa_rw;
    let slot = (page_va >> 12) & 31;
    ctx.extra_va_pages[slot] = page_va;
    ctx.extra_pa_rw[slot] = pa_rw;
    ctx.extra_valid_mask |= 1u32 << slot;
    Some(((pa_rw & !(PAGE - 1)) + (addr & (PAGE - 1))) as *mut u8)
}

#[inline(never)]
unsafe fn resolve_express_iov_slow(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    space: &UserAddressSpace<'_, '_>,
    addr: usize,
    len: usize,
) -> Option<*const u8> {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let pa_rw = space.resolve_private_read_page(addr, len)?;
    ctx.non_pipe_caches_dirty = true;
    let page_va = addr & !(PAGE - 1);
    let pa_page = pa_rw & !(PAGE - 1);
    asm.iov_va_page = page_va;
    asm.iov_pa = pa_page;
    Some((pa_page + (addr & (PAGE - 1))) as *const u8)
}

/// Cold fallback for multi-file-page or >4 KiB cross-page express reads (up to
/// 64 KiB, covering `lmbench bw_file_rd` and `glibc` stdio reads).
#[inline(never)]
unsafe fn express_read_cross_multi(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    space: &mut UserAddressSpace<'_, '_>,
    pos: u64,
    buf: usize,
    count: usize,
) -> Option<usize> {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let file_len = unsafe { *asm.file_len_ptr } as u64;
    if pos >= file_len {
        return None;
    }
    let avail = (file_len - pos).min(count as u64) as usize;
    // Zero-copy COW `read()` for page-aligned 16–64 KiB reads (`lmbench bw_file_rd`):
    // borrows RAMFS physical frames read-only into `space` via tight L0 PTE updates
    // + targeted <=64 KiB VA flush, avoiding the 64 KiB byte copy without affecting
    // smaller (`iozone -r 1k`) reads.
    if (16384..=65536).contains(&avail)
        && ((pos as usize) & (PAGE - 1)) == 0
        && (buf & (PAGE - 1)) == 0
        && (avail & (PAGE - 1)) == 0
    {
        let page_count = avail >> 12;
        let mut borrowed: [Option<
            alloc::rc::Rc<gensokyo::mm::owned::OwnedFrames<'static, 'static>>,
        >; 16] = [const { None }; 16];
        // SAFETY: `cached_ram_node` is a live RAMFS regular file on the sole hart
        // with SIE=0; returned `Rc`s belong to the family's `FramePool`.
        if unsafe {
            gensokyo::fs::ramfs::RawFileNode::try_borrow_cow_pages(
                ctx.cached_ram_node,
                (pos as usize) >> 12,
                page_count,
                &mut borrowed[..page_count],
            )
        } {
            // SAFETY: `borrowed` frames come from `space`'s `FramePool` and
            // `space` drops before `FramePool` drops.
            if let Ok(true) =
                unsafe { space.try_install_cow_slice(buf, &mut borrowed[..page_count]) }
            {
                asm.mtime_synced = 0;
                invalidate_express_user_pages(ctx, asm);
                flush_pending_tlb(space);
                return Some(avail);
            }
        }
    }
    let mut segs = [(core::ptr::null_mut::<u8>(), 0usize); 17];
    let mut nsegs = 0usize;
    let mut off = 0usize;
    while off < avail {
        let addr = buf + off;
        let chunk = (avail - off).min(PAGE - (addr & (PAGE - 1)));
        let dst = match lookup_cached_write_page(ctx, asm, addr) {
            Some(p) => p,
            None => unsafe { resolve_express_write_slow(ctx, asm, space, addr, chunk)? },
        };
        segs[nsegs] = (dst, chunk);
        nsegs += 1;
        off += chunk;
    }
    if ((pos as usize) & (PAGE - 1)) == 0 && (buf & (PAGE - 1)) == 0 && (avail & (PAGE - 1)) == 0 {
        let base_page = (pos as usize) >> 12;
        let file_ptrs = asm.file_ptrs;
        for (i, &(dst, _)) in segs[..nsegs].iter().enumerate() {
            // SAFETY: `pos + avail <= file_len`, all `segs` are validated writable
            // private user pages disjoint from RAMFS backing pages.
            let src = unsafe { *file_ptrs.add(base_page + i) };
            unsafe { gensokyo::mm::phys::fast_copy_nonoverlapping(src, dst, PAGE) };
        }
        return Some(avail);
    }
    let raw_node = ctx.cached_ram_node;
    let mut done = 0usize;
    for &(dst, chunk) in &segs[..nsegs] {
        let got = match unsafe {
            gensokyo::fs::ramfs::RawFileNode::express_read_at(
                raw_node,
                pos + done as u64,
                dst,
                chunk,
            )
        } {
            Some(n) if n <= chunk => n,
            _ if done > 0 => break,
            _ => return None,
        };
        done += got;
        if got < chunk {
            break;
        }
    }
    Some(done)
}

/// Outlined cross-page express read (`count <= 65536`, covering glibc 4 KiB
/// unaligned stdio buffers and `lmbench bw_file_rd` 64 KiB reads) on a cached
/// regular RAM file using 2-slot LRU cache.
/// Pre-resolves every touched user page before copying any byte so a trailing
/// guard page faults cleanly without partially modifying earlier bytes.
#[inline(never)]
unsafe fn express_read_cross(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    space: &mut UserAddressSpace<'_, '_>,
    pos: u64,
    buf: usize,
    count: usize,
) -> Option<usize> {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    if count > 65536 || buf.checked_add(count).is_none() {
        return None;
    }
    // Lean 2-user-page / 1-file-page fast path (100% of glibc 4 KiB fread/freread).
    let file_off = (pos as usize) & (PAGE - 1);
    let file_len = unsafe { *asm.file_len_ptr } as u64;
    if count <= PAGE && file_off + count <= PAGE && pos + count as u64 <= file_len {
        let c0 = PAGE - (buf & (PAGE - 1));
        let c1 = count - c0;
        let d0 = match lookup_cached_write_page(ctx, asm, buf) {
            Some(p) => p,
            None => unsafe { resolve_express_write_slow(ctx, asm, space, buf, c0)? },
        };
        let d1 = match lookup_cached_write_page(ctx, asm, buf + c0) {
            Some(p) => p,
            None => unsafe { resolve_express_write_slow(ctx, asm, space, buf + c0, c1)? },
        };
        let page_ptr = unsafe { *asm.file_ptrs.add((pos as usize) >> 12) };
        unsafe {
            gensokyo::mm::phys::fast_copy_nonoverlapping(page_ptr.add(file_off), d0, c0);
            gensokyo::mm::phys::fast_copy_nonoverlapping(page_ptr.add(file_off + c0), d1, c1);
        }
        return Some(count);
    }
    unsafe { express_read_cross_multi(ctx, asm, space, pos, buf, count) }
}

/// Cold fallback for multi-file-page, growing, or >4 KiB cross-page express writes.
#[inline(never)]
unsafe fn express_write_cross_multi(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    space: &UserAddressSpace<'_, '_>,
    pos: u64,
    buf: usize,
    count: usize,
) -> Option<usize> {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let mut segs = [(core::ptr::null::<u8>(), 0usize); 5];
    let mut nsegs = 0usize;
    let mut off = 0usize;
    while off < count {
        let addr = buf + off;
        let chunk = (count - off).min(PAGE - (addr & (PAGE - 1)));
        let src = match lookup_cached_read_page(ctx, asm, addr) {
            Some(p) => p,
            None => unsafe { resolve_express_read_slow(ctx, asm, space, addr, chunk)? },
        };
        if gensokyo::mm::user::is_demand_zero_ptr(src) {
            record_express_dz_window(asm, addr, chunk);
        }
        segs[nsegs] = (src, chunk);
        nsegs += 1;
        off += chunk;
    }
    let raw_node = ctx.cached_ram_node;
    let done = match unsafe {
        gensokyo::fs::ramfs::RawFileNode::express_write_segs(raw_node, pos, &segs[..nsegs], count)
    } {
        Some(n) => n,
        None => {
            unsafe { refresh_express_file_meta(ctx, asm) };
            return None;
        }
    };
    if done > 0
        && (pos > 0 || asm.file_cap != 0)
        && ((pos + done as u64) as usize > asm.file_cap || asm.mtime_synced == 0)
    {
        unsafe { refresh_express_file_meta(ctx, asm) };
    }
    Some(done)
}

/// Outlined cross-page express write (`count <= 16384`, covering glibc 4 KiB
/// unaligned stdio buffers and `lat_fs 10k` writes) on a cached regular RAM
/// file using the 2-slot LRU user page cache.
/// Pre-resolves every touched user page before mutating file contents.
#[inline(never)]
unsafe fn express_write_cross(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    space: &UserAddressSpace<'_, '_>,
    pos: u64,
    buf: usize,
    count: usize,
) -> Option<usize> {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    if count > 16384 || buf.checked_add(count).is_none() {
        return None;
    }
    // Lean 2-user-page / 1-file-page fast path (100% of glibc 4 KiB frewrite,
    // 15/16 of sequential fwrite after batch growth, and `lat_fs 4k` unaligned
    // stack writes onto freshly created empty files where `asm.file_cap == 0`).
    let file_off = (pos as usize) & (PAGE - 1);
    let end = pos as usize + count;
    if count <= PAGE && file_off + count <= PAGE {
        if asm.file_cap == 0 && pos == 0 {
            let c0 = PAGE - (buf & (PAGE - 1));
            let c1 = count - c0;
            let s0 = match lookup_cached_read_page(ctx, asm, buf) {
                Some(p) => p,
                None => unsafe { resolve_express_read_slow(ctx, asm, space, buf, c0)? },
            };
            let s1 = match lookup_cached_read_page(ctx, asm, buf + c0) {
                Some(p) => p,
                None => unsafe { resolve_express_read_slow(ctx, asm, space, buf + c0, c1)? },
            };
            if gensokyo::mm::user::is_demand_zero_ptr(s0) {
                record_express_dz_window(asm, buf, c0);
            }
            if gensokyo::mm::user::is_demand_zero_ptr(s1) {
                record_express_dz_window(asm, buf + c0, c1);
            }
            if let Some(n) = unsafe {
                gensokyo::fs::ramfs::RawFileNode::express_write_pair_at0(
                    ctx.cached_ram_node,
                    s0,
                    c0,
                    s1,
                    c1,
                )
            } {
                return Some(n);
            }
        } else if asm.mtime_synced != 0 {
            let file_len = unsafe { *asm.file_len_ptr };
            let direct_ok = end <= file_len || (pos as usize == file_len && end <= asm.file_cap);
            if direct_ok {
                let c0 = PAGE - (buf & (PAGE - 1));
                let c1 = count - c0;
                let s0 = match lookup_cached_read_page(ctx, asm, buf) {
                    Some(p) => p,
                    None => unsafe { resolve_express_read_slow(ctx, asm, space, buf, c0)? },
                };
                let s1 = match lookup_cached_read_page(ctx, asm, buf + c0) {
                    Some(p) => p,
                    None => unsafe { resolve_express_read_slow(ctx, asm, space, buf + c0, c1)? },
                };
                if end > file_len {
                    unsafe { *asm.file_len_ptr = end };
                }
                let page_ptr = unsafe { *asm.file_ptrs.add((pos as usize) >> 12) };
                unsafe {
                    gensokyo::mm::phys::fast_copy_nonoverlapping(s0, page_ptr.add(file_off), c0);
                    gensokyo::mm::phys::fast_copy_nonoverlapping(
                        s1,
                        page_ptr.add(file_off + c0),
                        c1,
                    );
                }
                return Some(count);
            }
        }
    }
    // Fast multi-page page-aligned direct copy (`lmdd bs=8k` and aligned <= 16 KiB
    // RAMFS writes) when `mtime` is synced and within `file_cap`; primes the 2-slot
    // user page cache so subsequent 8 KiB writes hit pure-asm `.Lasm_write_check_8k`.
    if count > PAGE
        && file_off == 0
        && (buf & (PAGE - 1)) == 0
        && (count & (PAGE - 1)) == 0
        && asm.mtime_synced != 0
    {
        let file_len = unsafe { *asm.file_len_ptr };
        let direct_ok = end <= file_len || (pos as usize == file_len && end <= asm.file_cap);
        if direct_ok {
            let pages = count >> 12;
            let mut srcs = [core::ptr::null::<u8>(); 4];
            for (i, slot) in srcs[..pages].iter_mut().enumerate() {
                let addr = buf + (i << 12);
                *slot = match lookup_cached_read_page(ctx, asm, addr) {
                    Some(p) => p,
                    None => unsafe { resolve_express_read_slow(ctx, asm, space, addr, PAGE)? },
                };
            }
            if end > file_len {
                unsafe { *asm.file_len_ptr = end };
            }
            let base_page = (pos as usize) >> 12;
            let file_ptrs = asm.file_ptrs;
            for (i, &src) in srcs[..pages].iter().enumerate() {
                // SAFETY: `end <= file_cap` and all `srcs` are validated readable user pages.
                let dst = unsafe { *file_ptrs.add(base_page + i) };
                unsafe { gensokyo::mm::phys::fast_copy_nonoverlapping(src, dst, PAGE) };
            }
            return Some(count);
        }
    }
    unsafe { express_write_cross_multi(ctx, asm, space, pos, buf, count) }
}

/// Outlined express `readv`/`writev`/`preadv`/`pwritev` on a cached regular RAM
/// file with a dedicated 3-slot user page cache (`iov` stack + 2 data pages)
/// and a streamlined 2-iov fast path for musl `fread`/`fwrite`.
#[inline(never)]
unsafe fn express_vec_io(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    space: &mut UserAddressSpace<'_, '_>,
    nr: usize,
    iov_ptr: usize,
    iovcnt_arg: usize,
    off_arg: usize,
) -> Option<i64> {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let iovcnt = iovcnt_arg as u32 as i32;
    if !(1..=4).contains(&iovcnt) {
        return None;
    }
    let is_write = matches!(nr, 66 | 70);
    let is_pos = matches!(nr, 69 | 70);
    if is_write {
        if asm.cached_flags & 3 == 0 || asm.cached_flags & 0x400 != 0 {
            return None;
        }
    } else if asm.cached_flags & 3 == 1 {
        return None;
    }
    let pos = if is_pos {
        let off = off_arg as i64;
        if off < 0 {
            return None;
        }
        off as u64
    } else {
        unsafe { (*ctx.cached_desc).offset }
    };
    let nvec = iovcnt as usize;
    let iov_bytes = nvec * 16;
    if (iov_ptr & (PAGE - 1)) + iov_bytes > PAGE {
        return None;
    }
    let iov_page = iov_ptr & !(PAGE - 1);
    let iov_src = if iov_page == asm.iov_va_page {
        (asm.iov_pa + (iov_ptr & (PAGE - 1))) as *const u8
    } else {
        unsafe { resolve_express_iov_slow(ctx, asm, space, iov_ptr, iov_bytes)? }
    };
    // Streamlined 2-iov musl stdio fast paths:
    // (a) `iov[0].len == 0` with single-page `iov[1]` (cross-file-page readv / growing writev);
    // (b) `readv` with two non-empty single-page iovs (`musl` `fread` `-r 1k` `1023+1024`
    //     and `-r 4k` `4095+1024 = 5119`), pre-validating BOTH pages before copying.
    if nvec == 2 && !is_pos {
        let (base0, len0, base1, len1) = unsafe {
            (
                core::ptr::read_unaligned(iov_src as *const usize),
                core::ptr::read_unaligned(iov_src.add(8) as *const usize),
                core::ptr::read_unaligned(iov_src.add(16) as *const usize),
                core::ptr::read_unaligned(iov_src.add(24) as *const usize),
            )
        };
        if !is_write
            && len0 != 0
            && len1 != 0
            && len0 <= PAGE
            && len1 <= PAGE
            && base0.checked_add(len0).is_some()
            && base1.checked_add(len1).is_some()
            && (base0 & (PAGE - 1)) + len0 <= PAGE
            && (base1 & (PAGE - 1)) + len1 <= PAGE
        {
            let total2 = len0 + len1;
            let end = pos.checked_add(total2 as u64)?;
            if end > i64::MAX as u64 {
                return None;
            }
            if pos >= unsafe { *asm.file_len_ptr } as u64 {
                return Some(0);
            }
            let d0 = match lookup_cached_write_page(ctx, asm, base0) {
                Some(p) => p,
                None => unsafe { resolve_express_write_slow(ctx, asm, space, base0, len0)? },
            };
            let d1 = match lookup_cached_write_page(ctx, asm, base1) {
                Some(p) => p,
                None => unsafe { resolve_express_write_slow(ctx, asm, space, base1, len1)? },
            };
            let raw_node = ctx.cached_ram_node;
            let g0 = unsafe {
                gensokyo::fs::ramfs::RawFileNode::express_read_at(raw_node, pos, d0, len0)?
            };
            let mut done2 = g0;
            if g0 == len0 && (pos + g0 as u64) < unsafe { *asm.file_len_ptr } as u64 {
                let g1 = unsafe {
                    gensokyo::fs::ramfs::RawFileNode::express_read_at(
                        raw_node,
                        pos + g0 as u64,
                        d1,
                        len1,
                    )?
                };
                done2 += g1;
            }
            unsafe { (*ctx.cached_desc).offset = pos + done2 as u64 };
            return Some(done2 as i64);
        }
        if len0 == 0
            && len1 != 0
            && len1 <= PAGE
            && base1.checked_add(len1).is_some()
            && (base1 & (PAGE - 1)) + len1 <= PAGE
        {
            let end = pos.checked_add(len1 as u64)?;
            if end > i64::MAX as u64 || (is_write && end > asm.fsize_limit) {
                return None;
            }
            let raw_node = ctx.cached_ram_node;
            let got = if is_write {
                asm.file_zero_cap = 0;
                asm.stat_valid = 0;
                let src = match lookup_cached_read_page(ctx, asm, base1) {
                    Some(p) => p,
                    None => unsafe { resolve_express_read_slow(ctx, asm, space, base1, len1)? },
                };
                let Some(n) = (unsafe {
                    gensokyo::fs::ramfs::RawFileNode::express_write_at(raw_node, pos, src, len1)
                }) else {
                    unsafe { refresh_express_file_meta(ctx, asm) };
                    return None;
                };
                if (pos + n as u64) as usize > asm.file_cap || asm.mtime_synced == 0 {
                    unsafe { refresh_express_file_meta(ctx, asm) };
                }
                n
            } else if pos >= unsafe { *asm.file_len_ptr } as u64 {
                0
            } else {
                let dst = match lookup_cached_write_page(ctx, asm, base1) {
                    Some(p) => p,
                    None => unsafe { resolve_express_write_slow(ctx, asm, space, base1, len1)? },
                };
                unsafe {
                    gensokyo::fs::ramfs::RawFileNode::express_read_at(raw_node, pos, dst, len1)?
                }
            };
            unsafe { (*ctx.cached_desc).offset = pos + got as u64 };
            return Some(got as i64);
        }
    }
    let mut iovs = [(0usize, 0usize); 4];
    let mut total = 0usize;
    // Preserve bounded 4096-byte short-readv contract on `readv`; larger reads
    // fall back to `read_vector_file`.
    let max_total = if !is_write && !is_pos {
        4096
    } else if is_pos {
        65536
    } else {
        1_048_576
    };
    for (i, slot) in iovs[..nvec].iter_mut().enumerate() {
        // SAFETY: `iov_src` points to validated readable user memory of `nvec * 16` bytes.
        let (base, len) = unsafe {
            let p = iov_src.add(i * 16);
            let b = core::ptr::read_unaligned(p as *const usize);
            let l = core::ptr::read_unaligned(p.add(8) as *const usize);
            (b, l)
        };
        total = total.checked_add(len)?;
        if len > isize::MAX as usize || total > max_total {
            return None;
        }
        if len != 0 {
            base.checked_add(len)?;
            if is_pos && (base & (PAGE - 1)) + len > PAGE {
                return None;
            }
        }
        *slot = (base, len);
    }
    if total == 0 {
        return Some(0);
    }
    let end = pos.checked_add(total as u64)?;
    if end > i64::MAX as u64 || (is_write && end > asm.fsize_limit) {
        return None;
    }
    let mut done = 0usize;
    let raw_node = ctx.cached_ram_node;
    if is_write {
        asm.file_zero_cap = 0;
        asm.stat_valid = 0;
        'w: for &(base, len) in &iovs[..nvec] {
            if len == 0 {
                continue;
            }
            if (base & (PAGE - 1)) + len <= PAGE {
                let src = match lookup_cached_read_page(ctx, asm, base) {
                    Some(p) => p,
                    None => {
                        match unsafe { resolve_express_read_slow(ctx, asm, space, base, len) } {
                            Some(p) => p,
                            None if done > 0 => break 'w,
                            None => return None,
                        }
                    }
                };
                let got = match unsafe {
                    gensokyo::fs::ramfs::RawFileNode::express_write_at(
                        raw_node,
                        pos + done as u64,
                        src,
                        len,
                    )
                } {
                    Some(n) if n <= len => n,
                    _ if done > 0 => break 'w,
                    _ => {
                        unsafe { refresh_express_file_meta(ctx, asm) };
                        return None;
                    }
                };
                done += got;
                if got < len {
                    break 'w;
                }
                continue;
            }
            if len > PAGE {
                if done > 0 {
                    break 'w;
                }
                return None;
            }
            // Cross-page write vector (<= 4 KiB, 2 pages): validate both pages
            // before mutating file contents.
            let c0 = PAGE - (base & (PAGE - 1));
            let c1 = len - c0;
            let s0 = match lookup_cached_read_page(ctx, asm, base) {
                Some(p) => p,
                None => match unsafe { resolve_express_read_slow(ctx, asm, space, base, c0) } {
                    Some(p) => p,
                    None if done > 0 => break 'w,
                    None => return None,
                },
            };
            let s1 = match lookup_cached_read_page(ctx, asm, base + c0) {
                Some(p) => p,
                None => {
                    match unsafe { resolve_express_read_slow(ctx, asm, space, base + c0, c1) } {
                        Some(p) => p,
                        None if done > 0 => break 'w,
                        None => return None,
                    }
                }
            };
            for &(src, chunk) in &[(s0, c0), (s1, c1)] {
                let got = match unsafe {
                    gensokyo::fs::ramfs::RawFileNode::express_write_at(
                        raw_node,
                        pos + done as u64,
                        src,
                        chunk,
                    )
                } {
                    Some(n) if n <= chunk => n,
                    _ if done > 0 => break 'w,
                    _ => {
                        unsafe { refresh_express_file_meta(ctx, asm) };
                        return None;
                    }
                };
                done += got;
                if got < chunk {
                    break 'w;
                }
            }
        }
        if done > 0 && ((pos + done as u64) as usize > asm.file_cap || asm.mtime_synced == 0) {
            unsafe { refresh_express_file_meta(ctx, asm) };
        }
    } else {
        'r: for &(base, len) in &iovs[..nvec] {
            if len == 0 {
                continue;
            }
            // EOF ignores unmapped vector pointers (Linux/readv-probe contract).
            if pos + done as u64 >= unsafe { *asm.file_len_ptr } as u64 {
                break 'r;
            }
            if (base & (PAGE - 1)) + len <= PAGE {
                let dst = match lookup_cached_write_page(ctx, asm, base) {
                    Some(p) => p,
                    None => {
                        match unsafe { resolve_express_write_slow(ctx, asm, space, base, len) } {
                            Some(p) => p,
                            None if done > 0 => break 'r,
                            None => return None,
                        }
                    }
                };
                let got = match unsafe {
                    gensokyo::fs::ramfs::RawFileNode::express_read_at(
                        raw_node,
                        pos + done as u64,
                        dst,
                        len,
                    )
                } {
                    Some(n) if n <= len => n,
                    _ if done > 0 => break 'r,
                    _ => return None,
                };
                done += got;
                if got < len {
                    break 'r;
                }
                continue;
            }
            if len > PAGE {
                if done > 0 {
                    break 'r;
                }
                return None;
            }
            // Cross-page read vector (<= 4 KiB, 2 pages): pre-validate BOTH
            // pages before copying any byte so a trailing guard page leaves
            // the first page completely untouched (readv-probe contract).
            let c0 = PAGE - (base & (PAGE - 1));
            let c1 = len - c0;
            let d0 = match lookup_cached_write_page(ctx, asm, base) {
                Some(p) => p,
                None => match unsafe { resolve_express_write_slow(ctx, asm, space, base, c0) } {
                    Some(p) => p,
                    None if done > 0 => break 'r,
                    None => return None,
                },
            };
            let d1 = match lookup_cached_write_page(ctx, asm, base + c0) {
                Some(p) => p,
                None => {
                    match unsafe { resolve_express_write_slow(ctx, asm, space, base + c0, c1) } {
                        Some(p) => p,
                        None if done > 0 => break 'r,
                        None => return None,
                    }
                }
            };
            for &(dst, chunk) in &[(d0, c0), (d1, c1)] {
                let got = match unsafe {
                    gensokyo::fs::ramfs::RawFileNode::express_read_at(
                        raw_node,
                        pos + done as u64,
                        dst,
                        chunk,
                    )
                } {
                    Some(n) if n <= chunk => n,
                    _ if done > 0 => break 'r,
                    _ => return None,
                };
                done += got;
                if got < chunk {
                    break 'r;
                }
            }
        }
    }
    if !is_pos {
        unsafe { (*ctx.cached_desc).offset = pos + done as u64 };
    }
    Some(done as i64)
}

#[inline(never)]
unsafe fn express_lseek_rust(ctx: &mut FastFileCtx, a1: usize, a2: usize) -> Option<i64> {
    let off = a1 as i64;
    let next = match a2 as u32 {
        0 => {
            if off < 0 {
                return None;
            }
            off
        }
        1 => {
            let cur = unsafe { (*ctx.cached_desc).offset };
            if cur > i64::MAX as u64 {
                return None;
            }
            let n = (cur as i64).checked_add(off)?;
            if n < 0 {
                return None;
            }
            n
        }
        2 => {
            let len = unsafe { gensokyo::fs::ramfs::RawFileNode::express_len(ctx.cached_ram_node) };
            let n = (len as i64).checked_add(off)?;
            if n < 0 {
                return None;
            }
            n
        }
        _ => return None,
    };
    unsafe { (*ctx.cached_desc).offset = next as u64 };
    Some(next)
}

#[inline(never)]
unsafe fn express_read_rust(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a1: usize,
    a2: usize,
    a3: usize,
    nr: usize,
) -> Option<i64> {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    if asm.cached_flags & 3 == 1 {
        return None;
    }
    let count = a2;
    if count == 0 {
        if nr == 67 && (a3 as i64) < 0 {
            return None;
        }
        return Some(0);
    }
    let pos = if nr == 67 {
        let off = a3 as i64;
        if off < 0 {
            return None;
        }
        off as u64
    } else {
        unsafe { (*ctx.cached_desc).offset }
    };
    if pos
        .checked_add(count as u64)
        .is_none_or(|end| end > i64::MAX as u64)
    {
        return None;
    }
    let space = unsafe { &mut *ctx.space };
    let got = if (a1 & (PAGE - 1)) + count <= PAGE {
        let dst = match lookup_cached_write_page(ctx, asm, a1) {
            Some(p) => p,
            None => unsafe { resolve_express_write_slow(ctx, asm, space, a1, count)? },
        };
        unsafe {
            gensokyo::fs::ramfs::RawFileNode::express_read_at(ctx.cached_ram_node, pos, dst, count)?
        }
    } else {
        unsafe { express_read_cross(ctx, asm, space, pos, a1, count)? }
    };
    if nr == 63 {
        unsafe { (*ctx.cached_desc).offset = pos + got as u64 };
    }
    Some(got as i64)
}

#[inline(never)]
unsafe fn express_write_rust(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a1: usize,
    a2: usize,
    a3: usize,
    nr: usize,
) -> Option<i64> {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    if asm.cached_flags & 3 == 0 || asm.cached_flags & 0x400 != 0 {
        return None;
    }
    let count = a2;
    if count == 0 {
        if nr == 68 && (a3 as i64) < 0 {
            return None;
        }
        return Some(0);
    }
    let pos = if nr == 68 {
        let off = a3 as i64;
        if off < 0 {
            return None;
        }
        off as u64
    } else {
        unsafe { (*ctx.cached_desc).offset }
    };
    let end = pos.checked_add(count as u64)?;
    if end > i64::MAX as u64 || end > asm.fsize_limit {
        return None;
    }
    let space = unsafe { &*ctx.space };
    let was_fresh_create = pos == 0 && asm.file_cap == 0;
    asm.file_zero_cap = 0;
    let got = if (a1 & (PAGE - 1)) + count <= PAGE {
        let src = match lookup_cached_read_page(ctx, asm, a1) {
            Some(p) => p,
            None => unsafe { resolve_express_read_slow(ctx, asm, space, a1, count)? },
        };
        if gensokyo::mm::user::is_demand_zero_ptr(src) {
            record_express_dz_window(asm, a1, count);
        }
        let Some(n) = (unsafe {
            gensokyo::fs::ramfs::RawFileNode::express_write_at(ctx.cached_ram_node, pos, src, count)
        }) else {
            unsafe { refresh_express_file_meta(ctx, asm) };
            return None;
        };
        if (pos > 0 || asm.file_cap != 0)
            && ((pos + n as u64) as usize > asm.file_cap || asm.mtime_synced == 0)
        {
            unsafe { refresh_express_file_meta(ctx, asm) };
        }
        n
    } else {
        unsafe { express_write_cross(ctx, asm, space, pos, a1, count)? }
    };
    if was_fresh_create && got > 0 {
        ctx.create_write_hint = true;
    }
    if nr == 64 {
        unsafe { (*ctx.cached_desc).offset = pos + got as u64 };
    }
    asm.stat_valid = 0;
    Some(got as i64)
}

/// Outlined caller-saved express lane for `mkdirat` (34), `unlinkat` (35),
/// `openat` (56), and `close` (57) on regular RAMFS / non-`/proc` descriptors.
/// Outlined lean caller-saved express lane for `unlinkat(dirfd, path, 0)` on
/// cached pure-RAMFS directories (`lat_fs` `benchmark_rm`). Kept separate from
/// `express_fs_meta` so its prologue spills minimal registers and avoids the
/// 448-byte `dispatch_fast_path_io` frame on the 99% cache-hit path.
#[inline(never)]
unsafe fn express_unlink_fast(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    prof_t0: u64,
) -> ExpressResult {
    let files = unsafe { &mut *ctx.files };
    let space = unsafe { &mut *ctx.space };
    ctx.non_pipe_caches_dirty = true;
    if (a2 as u32) == 0 {
        if let Some(v) = files.try_express_unlinkat_fast(
            space,
            a0 as u32 as i32,
            a1,
            ctx.locks_empty,
            ctx.no_hooks,
            ctx.no_specials,
            &mut ctx.cache,
        ) {
            asm.stat_valid = 0;
            asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
            // A successful parent change has just looked up the first
            // child and refreshed the private pathname translation. Reuse
            // those checks to prepare the new directory without requiring
            // another trip through the Rust leaf. No entry is removed here.
            #[cfg(not(feature = "perf-profile"))]
            if v == 0 && ctx.fs_leaf_ok && asm.enabled != 0 && asm.budget > asm.heavy_step {
                // SAFETY: the caller flushed the previous run before taking
                // any slice borrows. Sole hart, interrupts disabled.
                let ur = unsafe { &mut *crate::user::UNLINK_RUN_CTX.0.get() };
                if crate::file::Files::try_arm_unlink_run(&ctx.cache, ur) {
                    asm.enabled = 0;
                }
            }
            crate::perf_prof::record_fast_syscall(
                35,
                crate::perf_prof::now().wrapping_sub(prof_t0),
            );
            return ExpressResult::handled(v);
        }
    }
    unsafe { express_fs_meta(ctx, asm, a0, a1, a2, a3, 35, prof_t0) }
}

/// Outlined caller-saved express lane for `mkdirat` (34), `unlinkat` (35) slow
/// misses, `openat` (56), and `close` (57) on regular RAMFS / non-`/proc` descriptors.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
unsafe fn express_fs_meta(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    nr: usize,
    prof_t0: u64,
) -> ExpressResult {
    let files = unsafe { &mut *ctx.files };
    ctx.non_pipe_caches_dirty = true;
    let val = if nr == 57 {
        let fd_i32 = a0 as u32 as i32;
        if fd_i32 >= 0 && (fd_i32 as usize) == asm.cached_fd && asm.file_zero_cap != 0 {
            unsafe {
                gensokyo::fs::ramfs::RawFileNode::demote_unused_zero_inline(ctx.cached_ram_node);
            }
            asm.file_zero_cap = 0;
            asm.file_zero_mask = 0;
            ctx.create_write_hint = false;
        }
        let Some(v) =
            files.try_express_close(fd_i32, ctx.locks_empty, ctx.allow_ipc_fast, ctx.no_hooks)
        else {
            return ExpressResult::FALLBACK;
        };
        if v == 0 {
            invalidate_express_fd_slot(ctx, asm, fd_i32 as usize);
        }
        v
    } else if nr == 56 {
        let pool = unsafe { &*ctx.pool };
        let space = unsafe { &mut *ctx.space };
        let flags = a2 as u32;
        // Gate `try_express_openat_fast` on `O_CREAT` (0x40) so read-only
        // `open("/tmp/XXX")` (`simple_open_close`) goes straight to
        // `SliceLookup` in `dispatch_fast_path_io` with zero miss overhead.
        if (flags & 0x40) != 0 && ctx.locks_empty && ctx.no_hooks && ctx.no_specials {
            if let Some((v, prearm)) = files.try_express_openat_fast(
                pool,
                space,
                a0 as u32 as i32,
                a1,
                flags,
                a3 as u32,
                ctx.nofile,
                &mut ctx.cache,
            ) {
                if let Some((desc_ptr, raw_node, status_flags, created)) = prearm {
                    prearm_express_ram_fd(
                        ctx,
                        asm,
                        v as usize,
                        desc_ptr,
                        raw_node,
                        status_flags,
                        created.then_some((core::ptr::null(), 0usize, 0u8)),
                    );
                } else if v >= 0 {
                    invalidate_express_fd(ctx, asm);
                } else {
                    asm.stat_valid = 0;
                }
                asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
                crate::perf_prof::record_fast_syscall(
                    56,
                    crate::perf_prof::now().wrapping_sub(prof_t0),
                );
                return ExpressResult::handled(v);
            }
        }
        let fs = unsafe { &mut *ctx.fs };
        let req = crate::syscall::FileRequest {
            number: 56,
            args: [a0, a1, a2, a3, 0, 0],
        };
        let Some(v) = files.dispatch_fast_path_io(
            pool,
            fs,
            space,
            req,
            ctx.nofile,
            ctx.locks_empty,
            ctx.no_hooks,
            ctx.no_specials,
            &mut ctx.cache,
        ) else {
            return ExpressResult::FALLBACK;
        };
        if v >= 0 {
            let fd_usize = v as usize;
            let prearmed = (|| -> bool {
                // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `OpenFiles`.
                let Some(desc_ptr) = (unsafe { files.raw_description_ptr(fd_usize) }) else {
                    return false;
                };
                let desc = unsafe { &*desc_ptr };
                let crate::file::Target::Node {
                    node: crate::file::Node::Memory(handle),
                    ..
                } = &desc.object
                else {
                    return false;
                };
                let Some(raw_node) = handle.raw_file_node() else {
                    return false;
                };
                unsafe {
                    prearm_express_ram_fd(
                        ctx,
                        asm,
                        fd_usize,
                        desc_ptr,
                        raw_node,
                        desc.status_flags,
                        None,
                    );
                }
                true
            })();
            if !prearmed {
                invalidate_express_fd(ctx, asm);
            }
        } else {
            asm.stat_valid = 0;
        }
        v
    } else {
        let pool = unsafe { &*ctx.pool };
        let fs = unsafe { &mut *ctx.fs };
        let space = unsafe { &mut *ctx.space };
        let req = crate::syscall::FileRequest {
            number: nr,
            args: [a0, a1, a2, a3, 0, 0],
        };
        let Some(v) = files.dispatch_fast_path_io(
            pool,
            fs,
            space,
            req,
            ctx.nofile,
            ctx.locks_empty,
            ctx.no_hooks,
            ctx.no_specials,
            &mut ctx.cache,
        ) else {
            return ExpressResult::FALLBACK;
        };
        asm.stat_valid = 0;
        v
    };
    asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
    crate::perf_prof::record_fast_syscall(nr, crate::perf_prof::now().wrapping_sub(prof_t0));
    ExpressResult::handled(val)
}

/// Outlined caller-saved express lane for `clock_gettime` (113) and
/// `gettimeofday` (169) using the 2-slot user page cache (zero page-table walks).
#[inline(never)]
unsafe fn express_clock_rust(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a0: usize,
    a1: usize,
    nr: usize,
    prof_t0: u64,
) -> ExpressResult {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let (dst_va, sec, sub) = if nr == 113 {
        let clock_id = a0 as u32 as i32;
        if !matches!(clock_id, 0..=9) || a1 == 0 || (a1 & (PAGE - 1)) + 16 > PAGE {
            return ExpressResult::FALLBACK;
        }
        let res = if matches!(clock_id, 0 | 5 | 8) {
            crate::wall_clock::now()
        } else {
            crate::arch::time::CLOCK.now_timespec_signed()
        };
        let Ok((s, ns)) = res else {
            return ExpressResult::FALLBACK;
        };
        (a1, s, ns)
    } else {
        if a0 == 0 || a1 != 0 || (a0 & (PAGE - 1)) + 16 > PAGE {
            return ExpressResult::FALLBACK;
        }
        let Ok((s, ns)) = crate::wall_clock::now() else {
            return ExpressResult::FALLBACK;
        };
        (a0, s, ns / 1_000)
    };
    let space = unsafe { &mut *ctx.space };
    let page_va = dst_va & !(PAGE - 1);
    let off = dst_va & (PAGE - 1);
    let dst = if page_va == asm.clock_va_page && (asm.clock_pa_rw & 1) != 0 {
        ((asm.clock_pa_rw & !(PAGE - 1)) + off) as *mut u8
    } else {
        let tag_before = space.tlb_tag();
        let Some(pa_rw) = space.resolve_private_write_page(dst_va, 16) else {
            return ExpressResult::FALLBACK;
        };
        flush_pending_tlb(space);
        if page_va >= asm.dz_va_lo && page_va < asm.dz_va_hi {
            asm.dz_va_lo = 0;
            asm.dz_va_hi = 0;
        }
        if space.tlb_tag() != tag_before {
            asm.dz_va_lo = 0;
            asm.dz_va_hi = 0;
            if asm.user_va_page == page_va {
                asm.user_va_page = usize::MAX;
            }
            if asm.user2_va_page == page_va {
                asm.user2_va_page = usize::MAX;
            }
            let extra_slot = (page_va >> 12) & 31;
            if ((ctx.extra_valid_mask >> extra_slot) & 1) != 0
                && ctx.extra_va_pages[extra_slot] == page_va
            {
                ctx.extra_valid_mask &= !(1u32 << extra_slot);
            }
            if asm.iov_va_page == page_va {
                asm.iov_va_page = usize::MAX;
            }
            asm.stat_valid = 0;
        }
        ctx.non_pipe_caches_dirty = true;
        asm.clock_va_page = page_va;
        asm.clock_pa_rw = pa_rw;
        ((pa_rw & !(PAGE - 1)) + off) as *mut u8
    };
    // SAFETY: `dst` is validated writable private user RAM of length 16.
    unsafe {
        core::ptr::write_unaligned(dst as *mut i64, sec);
        core::ptr::write_unaligned(dst.add(8) as *mut i64, sub);
    }
    crate::perf_prof::record_fast_syscall(nr, crate::perf_prof::now().wrapping_sub(prof_t0));
    ExpressResult::handled(0)
}

/// Outlined caller-saved express lane for immediately-ready `pselect6` (72)
/// (`iperf3` UDP/TCP, `lmbench Select on 100 fd's`, `netperf`).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
unsafe fn express_pselect6_rust(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    prof_t0: u64,
) -> ExpressResult {
    let files = unsafe { &*ctx.files };
    let space = unsafe { &mut *ctx.space };
    let tag_before = space.tlb_tag();
    ctx.non_pipe_caches_dirty = true;
    let Some((val, prime)) =
        files.dispatch_fast_pselect6_express(space, [a0, a1, a2, a3, a4, a5], &mut ctx.cache)
    else {
        return ExpressResult::FALLBACK;
    };
    if space.tlb_tag() != tag_before {
        unsafe { invalidate_express_user_pages(ctx, asm) };
        flush_pending_tlb(space);
    } else if let Some(info) = prime {
        let sel = unsafe { &mut *crate::user::SELECT_ASM_CTX.0.get() };
        sel.nfds = info.nfds;
        sel.set_va = info.set_va;
        sel.set_pa = info.set_pa;
        sel.ts_va = info.ts_va;
        sel.ts_pa = info.ts_pa;
        sel.sig_va = info.sig_va;
        sel.sig_pa = info.sig_pa;
        sel.w0 = info.w0;
        sel.w1 = info.w1;
        sel.w0_out = info.w0_out;
        sel.w1_out = info.w1_out;
        sel.ready_count = info.ready_count;
        sel.set_is_write = u8::from(info.set_is_write);
        sel.two_words = u8::from(info.two_words);
        asm.stat_valid |= 4;
    }
    // Charge 1 unit when ready so `iperf` UDP batches cleanly without thrashing
    // on `single_waiter` (watchdog stride still bounds every 256 calls).
    let cost = if ctx.shared_heavy_cost > 1 { 2 } else { 1 };
    asm.budget = asm.budget.saturating_sub(cost);
    crate::perf_prof::record_fast_syscall(72, crate::perf_prof::now().wrapping_sub(prof_t0));
    ExpressResult::handled(val)
}

/// Caller-saved express handler for `rt_sigprocmask(135)` when no signals are
/// pending and `set`/`oldset` fit within single user pages.
#[inline(never)]
unsafe fn express_sigprocmask_rust(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    prof_t0: u64,
) -> ExpressResult {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    if a3 != 8 || ctx.signals.is_null() || ctx.thread_signals.is_null() {
        return ExpressResult::FALLBACK;
    }
    let sig = unsafe { &*ctx.signals };
    let thread_sig = unsafe { &mut *ctx.thread_signals };
    if sig.pending_mask() != 0 || thread_sig.pending_mask() != 0 {
        return ExpressResult::FALLBACK;
    }
    let how = a0 as u32 as i32;
    let incoming = if a1 != 0 {
        if !matches!(how, 0..=2) || (a1 & (PAGE - 1)) + 8 > PAGE {
            return ExpressResult::FALLBACK;
        }
        let space = unsafe { &*ctx.space };
        let Some(src) = (match lookup_cached_read_page(ctx, asm, a1) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_read_slow(ctx, asm, space, a1, 8) },
        }) else {
            return ExpressResult::FALLBACK;
        };
        // SAFETY: `src` is validated readable user RAM of length 8.
        Some(unsafe { core::ptr::read_unaligned(src as *const u64) })
    } else {
        None
    };
    let old_dst = if a2 != 0 {
        if (a2 & (PAGE - 1)) + 8 > PAGE {
            return ExpressResult::FALLBACK;
        }
        let space = unsafe { &mut *ctx.space };
        let Some(dst) = (match lookup_cached_write_page(ctx, asm, a2) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_write_slow(ctx, asm, space, a2, 8) },
        }) else {
            return ExpressResult::FALLBACK;
        };
        dst
    } else {
        core::ptr::null_mut()
    };
    let Ok(old_mask) =
        gensokyo::task::signal::SignalState::apply_sigprocmask_raw(thread_sig, how, incoming)
    else {
        return ExpressResult::FALLBACK;
    };
    if !old_dst.is_null() {
        // SAFETY: `old_dst` is validated private-writable user RAM of length 8.
        unsafe { core::ptr::write_unaligned(old_dst as *mut u64, old_mask) };
    }
    asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
    crate::perf_prof::record_fast_syscall(135, crate::perf_prof::now().wrapping_sub(prof_t0));
    ExpressResult::handled(0)
}

/// Caller-saved express handler for non-blocking `futex(98)` fast cases:
/// - `FUTEX_WAKE` / `FUTEX_WAKE_BITSET` when zero threads in the family are
///   in `State::FutexWaiting` (validates `uaddr` and returns `0` inline);
/// - `FUTEX_WAIT` / `FUTEX_WAIT_BITSET` (`timeout == NULL`) when `*uaddr != val`
///   (returns `-EAGAIN` inline without scheduler round-trip).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
unsafe fn express_futex_rust(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a5: usize,
    prof_t0: u64,
) -> ExpressResult {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    if (a0 & 3) != 0 || (a0 & (PAGE - 1)) + 4 > PAGE {
        return ExpressResult::FALLBACK;
    }
    let op_raw = a1 as u32 as i32;
    let cmd = op_raw & !0x80;
    let is_wake = cmd == 1 || (cmd == 10 && (a5 as u32) != 0);
    let is_wait = cmd == 0 || ((cmd == 9 || cmd == (9 | 0x100)) && (a5 as u32) != 0);
    if is_wake {
        let count_i32 = a2 as u32 as i32;
        if count_i32 < 0 {
            return ExpressResult::FALLBACK;
        }
        let bit = 1u64 << (((a0 >> 2) ^ (a0 >> 8)) & 63);
        let space = unsafe { &*ctx.space };
        if (ctx.futex_waiter_bloom & bit) == 0 {
            let valid = match lookup_cached_read_page(ctx, asm, a0) {
                Some(_) => true,
                None => unsafe { resolve_express_read_slow(ctx, asm, space, a0, 4) }.is_some(),
            };
            if !valid {
                return ExpressResult::FALLBACK;
            }
            asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
            crate::perf_prof::record_fast_syscall(
                98,
                crate::perf_prof::now().wrapping_sub(prof_t0),
            );
            return ExpressResult::handled(0);
        }
        // Contended `FUTEX_WAKE` / `FUTEX_WAKE_BITSET` inline wake: marks
        // matching sibling waiters `State::Ready` in-trap without saving a full
        // TrapFrame or unwinding to `run_family`. Non-private ops are eligible
        // whenever no shared mappings or shared futexes exist in this space.
        let private = (op_raw & 0x80) != 0;
        let state_ptr = unsafe { *DIRECT_SWITCH_CTX.0.get() };
        if state_ptr.is_null() {
            return ExpressResult::FALLBACK;
        }
        let dctx = unsafe { &mut *state_ptr };
        if !dctx.allow_futex_switch {
            return ExpressResult::FALLBACK;
        }
        let family = unsafe { &mut *dctx.family };
        if !private && (family.ever_shared_futex || space.has_any_shared_pages()) {
            return ExpressResult::FALLBACK;
        }
        let valid = match lookup_cached_read_page(ctx, asm, a0) {
            Some(_) => true,
            None => unsafe { resolve_express_read_slow(ctx, asm, space, a0, 4) }.is_some(),
        };
        if !valid {
            return ExpressResult::FALLBACK;
        }
        let a_idx = dctx.current_idx;
        let Some(a_proc_idx) = family.threads[a_idx].as_ref().map(|t| t.proc_idx) else {
            return ExpressResult::FALLBACK;
        };
        let Some((pid, incarnation, image)) = family.processes[a_proc_idx]
            .as_ref()
            .map(|p| (p.tgid, p.incarnation, p.futex_image))
        else {
            return ExpressResult::FALLBACK;
        };
        let key = FutexKey::Private {
            pid,
            incarnation,
            image,
            address: a0,
            private_flag: private,
        };
        let bitset = if cmd == 1 { u32::MAX } else { a5 as u32 };
        let (woken, first) = family.wake_futex(key, count_i32 as usize, bitset);
        ctx.futex_waiter_bloom = family.futex_waiter_bloom;
        asm.futex_waiter_bloom = family.futex_waiter_bloom;
        if woken > 0 {
            dctx.ready_delta += woken as isize;
            dctx.last_futex_woke = if woken == 1 { first } else { None };
            #[cfg(feature = "disk-suite")]
            if dctx.slice_deadline.is_none() {
                if let Some(q) = dctx.slice_quantum {
                    let dl = Some(crate::arch::time::ticks().saturating_add(q));
                    dctx.slice_deadline = dl;
                    crate::arch::watchdog::publish_alarm(dl, None);
                }
            }
        }
        asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
        crate::perf_prof::record_fast_syscall(98, crate::perf_prof::now().wrapping_sub(prof_t0));
        return ExpressResult::handled(woken as i64);
    }
    if is_wait && a3 == 0 {
        let space = unsafe { &*ctx.space };
        let Some(ptr) = (match lookup_cached_read_page(ctx, asm, a0) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_read_slow(ctx, asm, space, a0, 4) },
        }) else {
            return ExpressResult::FALLBACK;
        };
        // SAFETY: `ptr` is validated 4-byte-aligned readable user RAM.
        let cur = unsafe { core::ptr::read_unaligned(ptr as *const u32) };
        if cur != a2 as u32 {
            asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
            crate::perf_prof::record_fast_syscall(
                98,
                crate::perf_prof::now().wrapping_sub(prof_t0),
            );
            return ExpressResult::handled(-11);
        }
    }
    ExpressResult::FALLBACK
}

/// Handle a caller-saved express UDP `write(64)` or `read(63)` (including
/// 2-page-straddling user buffers) against a cached datagram descriptor.
#[inline(never)]
unsafe fn express_udp_io(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    desc_ptr: *mut gensokyo::fd::Description<crate::file::Target>,
    a1: usize,
    a2: usize,
    nr: usize,
    prof_t0: u64,
) -> ExpressResult {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    if !matches!(nr, 63 | 64) || a2 == 0 || a2 > PAGE || a1.checked_add(a2).is_none() {
        return ExpressResult::FALLBACK;
    }
    let desc = unsafe { &*desc_ptr };
    let crate::file::Target::Socket(socket) = &desc.object else {
        return ExpressResult::FALLBACK;
    };
    let page_off = a1 & (PAGE - 1);
    let head_len = a2.min(PAGE - page_off);
    let tail_len = a2 - head_len;
    if nr == 64 && (desc.status_flags & 3) != 0 {
        let space = unsafe { &*ctx.space };
        let Some(p1) = (match lookup_cached_read_page(ctx, asm, a1) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_read_slow(ctx, asm, space, a1, head_len) },
        }) else {
            return ExpressResult::FALLBACK;
        };
        let tail_slice: &[u8] = if tail_len != 0 {
            let va2 = a1 + head_len;
            let Some(p2) = (match lookup_cached_read_page(ctx, asm, va2) {
                Some(p) => Some(p),
                None => unsafe { resolve_express_read_slow(ctx, asm, space, va2, tail_len) },
            }) else {
                return ExpressResult::FALLBACK;
            };
            // SAFETY: `p2` is validated readable user RAM of length `tail_len`.
            unsafe { core::slice::from_raw_parts(p2, tail_len) }
        } else {
            &[]
        };
        // SAFETY: `p1` is validated readable user RAM of length `head_len`.
        let head_slice = unsafe { core::slice::from_raw_parts(p1, head_len) };
        if let Some((n, near_full)) = socket
            .borrow()
            .try_express_udp_write(head_slice, tail_slice)
        {
            if near_full {
                asm.budget = 0;
            } else {
                let cost = if ctx.shared_heavy_cost > 1 { 2 } else { 1 };
                asm.budget = asm.budget.saturating_sub(cost);
            }
            crate::perf_prof::record_fast_syscall(
                nr,
                crate::perf_prof::now().wrapping_sub(prof_t0),
            );
            return ExpressResult::handled(n as i64);
        }
        return ExpressResult::FALLBACK;
    }
    if nr == 63 && (desc.status_flags & 3) != 1 {
        let space = unsafe { &mut *ctx.space };
        let Some(p1) = (match lookup_cached_write_page(ctx, asm, a1) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_write_slow(ctx, asm, space, a1, head_len) },
        }) else {
            return ExpressResult::FALLBACK;
        };
        let tail_slice: &mut [u8] = if tail_len != 0 {
            let va2 = a1 + head_len;
            let Some(p2) = (match lookup_cached_write_page(ctx, asm, va2) {
                Some(p) => Some(p),
                None => unsafe { resolve_express_write_slow(ctx, asm, space, va2, tail_len) },
            }) else {
                return ExpressResult::FALLBACK;
            };
            // SAFETY: `p2` is validated writable user RAM of length `tail_len`,
            // on a distinct physical page from `p1`.
            unsafe { core::slice::from_raw_parts_mut(p2, tail_len) }
        } else {
            &mut []
        };
        // SAFETY: `p1` is validated writable user RAM of length `head_len`.
        let head_slice = unsafe { core::slice::from_raw_parts_mut(p1, head_len) };
        if let Some(n) = socket
            .borrow_mut()
            .try_express_udp_read(head_slice, tail_slice)
        {
            let cost = if ctx.shared_heavy_cost > 1 { 2 } else { 1 };
            asm.budget = asm.budget.saturating_sub(cost);
            crate::perf_prof::record_fast_syscall(
                nr,
                crate::perf_prof::now().wrapping_sub(prof_t0),
            );
            return ExpressResult::handled(n as i64);
        }
    }
    ExpressResult::FALLBACK
}

/// Caller-saved express handler for `rt_sigaction(134)` (`lmbench Signal
/// handler installation`) when single-threaded (or query-only) and `act`/`oldact`
/// fit within single user pages.
#[inline(never)]
unsafe fn express_sigaction_rust(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    prof_t0: u64,
) -> ExpressResult {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    const BYTES: usize = gensokyo::task::signal::SIGACTION_BYTES;
    if a3 != 8
        || ctx.signals.is_null()
        || ctx.thread_signals.is_null()
        || (!ctx.single_threaded && a1 != 0)
    {
        return ExpressResult::FALLBACK;
    }
    let incoming = if a1 != 0 {
        if (a1 & (PAGE - 1)) + BYTES > PAGE {
            return ExpressResult::FALLBACK;
        }
        let space = unsafe { &*ctx.space };
        let Some(src) = (match lookup_cached_read_page(ctx, asm, a1) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_read_slow(ctx, asm, space, a1, BYTES) },
        }) else {
            return ExpressResult::FALLBACK;
        };
        // SAFETY: `src` is validated readable user RAM of length `BYTES` (24 B).
        let (handler, flags, mask) = unsafe {
            (
                core::ptr::read_unaligned(src as *const u64),
                core::ptr::read_unaligned(src.add(8) as *const u64),
                core::ptr::read_unaligned(src.add(16) as *const u64)
                    & !gensokyo::task::signal::UNMASKABLE_SIG_MASK,
            )
        };
        Some(gensokyo::task::signal::SigAction {
            handler,
            flags,
            mask,
        })
    } else {
        None
    };
    let old_dst = if a2 != 0 {
        if (a2 & (PAGE - 1)) + BYTES > PAGE {
            return ExpressResult::FALLBACK;
        }
        let space = unsafe { &mut *ctx.space };
        let Some(dst) = (match lookup_cached_write_page(ctx, asm, a2) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_write_slow(ctx, asm, space, a2, BYTES) },
        }) else {
            return ExpressResult::FALLBACK;
        };
        dst
    } else {
        core::ptr::null_mut()
    };
    let sig = unsafe { &mut *ctx.signals };
    let signum = a0 as u32 as i32;
    let Ok(previous) = sig.apply_sigaction_raw(signum, incoming) else {
        return ExpressResult::FALLBACK;
    };
    if ctx.single_threaded {
        ctx.non_pipe_caches_dirty = true;
        asm.sig_actions_ptr = sig.actions_ptr();
    }
    if a1 != 0 && (1..=64).contains(&signum) && sig.is_ignored(signum as u8) {
        let thread_sig = unsafe { &mut *ctx.thread_signals };
        thread_sig.discard_pending(signum as u8);
    }
    if !old_dst.is_null() {
        // SAFETY: `old_dst` is validated private-writable user RAM of length `BYTES` (24 B).
        unsafe {
            core::ptr::write_unaligned(old_dst as *mut u64, previous.handler);
            core::ptr::write_unaligned(old_dst.add(8) as *mut u64, previous.flags);
            core::ptr::write_unaligned(old_dst.add(16) as *mut u64, previous.mask);
        }
    }
    asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
    crate::perf_prof::record_fast_syscall(134, crate::perf_prof::now().wrapping_sub(prof_t0));
    ExpressResult::handled(0)
}

/// Caller-saved express handler for `fstat(80)`, `newfstatat(79)`, and
/// `statx(291)` (`lmbench Simple fstat` / `Simple stat` across musl & glibc on
/// both RV64 and LA64) writing directly to a cached single-page user buffer.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
unsafe fn express_stat_rust(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    nr: usize,
    prof_t0: u64,
) -> ExpressResult {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let (stat_va, stat_len) = match nr {
        80 => (a1, 128usize),
        79 => (a2, 128usize),
        291 => (a4, 256usize),
        _ => return ExpressResult::FALLBACK,
    };
    if stat_va == 0 || (stat_va & (PAGE - 1)) + stat_len > PAGE {
        return ExpressResult::FALLBACK;
    }
    let space = unsafe { &mut *ctx.space };
    let Some(dst) = (match lookup_cached_write_page(ctx, asm, stat_va) {
        Some(p) => Some(p),
        None => unsafe { resolve_express_write_slow(ctx, asm, space, stat_va, stat_len) },
    }) else {
        return ExpressResult::FALLBACK;
    };
    let files = unsafe { &*ctx.files };
    let fs = unsafe { &mut *ctx.fs };
    ctx.non_pipe_caches_dirty = true;
    let res = match nr {
        80 => {
            let fd_i32 = a0 as u32 as i32;
            if fd_i32 < 0 {
                return ExpressResult::FALLBACK;
            }
            unsafe { files.dispatch_express_fstat(fs, fd_i32 as usize, dst, ctx.no_specials) }
        }
        79 => unsafe {
            files.dispatch_express_fstatat(
                fs,
                space,
                a0 as u32 as i32,
                a1,
                a3 as u32,
                dst,
                ctx.no_specials,
                &mut ctx.cache,
            )
        },
        291 => unsafe {
            files.dispatch_express_statx(
                fs,
                space,
                a0 as u32 as i32,
                a1,
                a2 as u32,
                a3 as u32,
                dst,
                ctx.no_specials,
                &mut ctx.cache,
            )
        },
        _ => None,
    };
    let Some(hit) = res else {
        return ExpressResult::FALLBACK;
    };
    let val = match hit {
        crate::file::ExpressStatHit::Uncacheable(v) => v,
        crate::file::ExpressStatHit::Fd { empty_pa } => {
            // Prime pure-assembly `STAT_ASM_CTX` slot 0 (fd / AT_EMPTY_PATH).
            let st = unsafe { &mut *crate::user::STAT_ASM_CTX.0.get() };
            st.fd_cached = i64::from(a0 as u32 as i32);
            st.fd_nr = nr;
            st.fd_empty_va = if nr == 80 { 0 } else { a1 };
            st.fd_empty_pa = empty_pa;
            st.fd_flags = match nr {
                79 => a3 as u32,
                291 => a2 as u32,
                _ => 0,
            };
            st.fd_mask = if nr == 291 { a3 as u32 } else { 0 };
            // SAFETY: `dst` is validated user RAM of length `stat_len` (128 or 256),
            // disjoint from static `STAT_ASM_CTX.fd_buf`.
            unsafe { core::ptr::copy_nonoverlapping(dst, st.fd_buf.as_mut_ptr(), stat_len) };
            asm.stat_valid |= 1;
            0
        }
        crate::file::ExpressStatHit::AbsPath {
            path_pa_page,
            path_len,
        } => {
            let off = a1 & (PAGE - 1);
            let lead = off & 7;
            let aligned_off = off & !7;
            let total_len = path_len + 1; // include terminating NUL
            if lead + total_len <= 48 && aligned_off + 48 <= PAGE {
                let aligned_pa = path_pa_page + aligned_off;
                // SAFETY: `aligned_off + 48 <= PAGE` inside the validated readable
                // user page `path_pa_page`, so reading 48 aligned bytes cannot fault.
                let raw_bytes = unsafe { core::slice::from_raw_parts(aligned_pa as *const u8, 48) };
                let mut masks = [0u8; 48];
                let mut exps = [0u8; 48];
                for idx in lead..(lead + total_len) {
                    masks[idx] = 0xff;
                    exps[idx] = raw_bytes[idx];
                }
                let st = unsafe { &mut *crate::user::STAT_ASM_CTX.0.get() };
                st.path_nr = nr;
                st.path_dirfd = i64::from(a0 as u32 as i32);
                st.path_va = a1;
                st.path_pa_aligned = aligned_pa;
                st.path_flags = if nr == 79 { a3 as u32 } else { a2 as u32 };
                st.path_mask = if nr == 291 { a3 as u32 } else { 0 };
                for w in 0..6 {
                    let base = w * 8;
                    st.path_mask_words[w] =
                        u64::from_le_bytes(masks[base..base + 8].try_into().unwrap());
                    st.path_exp_words[w] =
                        u64::from_le_bytes(exps[base..base + 8].try_into().unwrap());
                }
                // SAFETY: `dst` is validated user RAM of length `stat_len`,
                // disjoint from static `STAT_ASM_CTX.path_buf`.
                unsafe { core::ptr::copy_nonoverlapping(dst, st.path_buf.as_mut_ptr(), stat_len) };
                asm.stat_valid |= 2;
            }
            0
        }
    };
    asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
    crate::perf_prof::record_fast_syscall(nr, crate::perf_prof::now().wrapping_sub(prof_t0));
    ExpressResult::handled(val)
}

/// Caller-saved express handler for `brk(214)` when shadow tables are not active
/// (`libcbench-musl`/`glibc` allocator bursts).
#[inline(never)]
unsafe fn express_brk_rust(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    requested: usize,
    prof_t0: u64,
) -> ExpressResult {
    use gensokyo::mm::user::HeapChange;
    if ctx.space.is_null() {
        return ExpressResult::FALLBACK;
    }
    let space = unsafe { &mut *ctx.space };
    if space.uses_shadow_tables() {
        return ExpressResult::FALLBACK;
    }
    let Some(current) = space.break_address() else {
        return ExpressResult::handled(-14);
    };
    let val = if requested == 0 {
        current as i64
    } else {
        let change = space.set_break(requested);
        // Growing or unchanged `brk` never retires frames or modifies live PTEs.
        let need_flush = requested < current
            || matches!(change, Ok(HeapChange::RolledBack { .. }) | Err(_))
            || space.retired_frames() > 0
            || space.take_tlb_dirty();
        if need_flush {
            unsafe { invalidate_express_user_pages(ctx, asm) };
            crate::arch::paging::flush_asid(space.asid());
            // SAFETY: ASID TLB was just flushed on the sole hart with SIE=0, so no
            // stale entry can reach retired frames.
            unsafe { space.release_retired() };
        }
        match change {
            Ok(
                HeapChange::Changed { break_address }
                | HeapChange::Unchanged { break_address }
                | HeapChange::Refused { break_address, .. }
                | HeapChange::RolledBack { break_address, .. },
            ) => break_address as i64,
            Err(_) => return ExpressResult::FALLBACK,
        }
    };
    asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
    crate::perf_prof::record_fast_syscall(214, crate::perf_prof::now().wrapping_sub(prof_t0));
    ExpressResult::handled(val)
}

/// Caller-saved express handler for loopback TCP/UDP `sendto(206)` and
/// `recvfrom(207)` with `flags == 0` (`netperf` TCP/UDP STREAM & RR hot path).
/// Supports connected TCP (`addr == NULL`) and both connected & unconnected
/// loopback UDP (optional 16-byte `sockaddr_in` `dest_addr`/`src_addr`).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
unsafe fn express_socket_io(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    nr: usize,
    prof_t0: u64,
) -> ExpressResult {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    if a3 != 0 || a2 == 0 || a2 > PAGE || a1.checked_add(a2).is_none() {
        return ExpressResult::FALLBACK;
    }
    let fd_i32 = a0 as u32 as i32;
    if fd_i32 < 0 {
        return ExpressResult::FALLBACK;
    }
    let fd = fd_i32 as usize;
    let desc_ptr = if fd == ctx.cached_sock_fd && !ctx.cached_sock_desc.is_null() {
        ctx.cached_sock_desc
    } else {
        let files = unsafe { &*ctx.files };
        let Some(ptr) = (unsafe { files.raw_description_ptr(fd) }) else {
            return ExpressResult::FALLBACK;
        };
        if !matches!(unsafe { &(*ptr).object }, crate::file::Target::Socket(_)) {
            return ExpressResult::FALLBACK;
        }
        ctx.non_pipe_caches_dirty = true;
        ctx.cached_sock_fd = fd;
        ctx.cached_sock_desc = ptr;
        ptr
    };
    let desc = unsafe { &*desc_ptr };
    let crate::file::Target::Socket(socket) = &desc.object else {
        return ExpressResult::FALLBACK;
    };
    if socket.borrow().is_datagram() {
        let page_off = a1 & (PAGE - 1);
        let head_len = a2.min(PAGE - page_off);
        let tail_len = a2 - head_len;
        if nr == 206 {
            let space = unsafe { &*ctx.space };
            let mut dest_raw = [0u8; 16];
            let dest_opt = if a4 != 0 {
                if a5 < 16 || (a4 & (PAGE - 1)) + 16 > PAGE {
                    return ExpressResult::FALLBACK;
                }
                let Some(ap) = (match lookup_cached_read_page(ctx, asm, a4) {
                    Some(p) => Some(p),
                    None => unsafe { resolve_express_read_slow(ctx, asm, space, a4, 16) },
                }) else {
                    return ExpressResult::FALLBACK;
                };
                // SAFETY: `ap` is validated readable user RAM of length 16.
                unsafe { core::ptr::copy_nonoverlapping(ap, dest_raw.as_mut_ptr(), 16) };
                Some(&dest_raw)
            } else {
                None
            };
            let Some(p1) = (match lookup_cached_read_page(ctx, asm, a1) {
                Some(p) => Some(p),
                None => unsafe { resolve_express_read_slow(ctx, asm, space, a1, head_len) },
            }) else {
                return ExpressResult::FALLBACK;
            };
            let tail_slice: &[u8] = if tail_len != 0 {
                let va2 = a1 + head_len;
                let Some(p2) = (match lookup_cached_read_page(ctx, asm, va2) {
                    Some(p) => Some(p),
                    None => unsafe { resolve_express_read_slow(ctx, asm, space, va2, tail_len) },
                }) else {
                    return ExpressResult::FALLBACK;
                };
                // SAFETY: `p2` is validated readable user RAM of length `tail_len`.
                unsafe { core::slice::from_raw_parts(p2, tail_len) }
            } else {
                &[]
            };
            // SAFETY: `p1` is validated readable user RAM of length `head_len`.
            let head_slice = unsafe { core::slice::from_raw_parts(p1, head_len) };
            if let Some((n, near_full)) = socket
                .borrow()
                .try_express_udp_write_to(dest_opt, head_slice, tail_slice)
            {
                if near_full {
                    asm.budget = 0;
                } else {
                    let cost = if ctx.shared_heavy_cost > 1 { 2 } else { 1 };
                    asm.budget = asm.budget.saturating_sub(cost);
                }
                crate::perf_prof::record_fast_syscall(
                    206,
                    crate::perf_prof::now().wrapping_sub(prof_t0),
                );
                return ExpressResult::handled(n as i64);
            }
            return ExpressResult::FALLBACK;
        }
        // UDP recvfrom(207) with optional `src_addr`/`addrlen`.
        let space = unsafe { &mut *ctx.space };
        let (addr_dst, len_dst, copy_addr_len) = if a4 != 0 {
            if a5 == 0 || (a4 & (PAGE - 1)) + 16 > PAGE || (a5 & (PAGE - 1)) + 4 > PAGE {
                return ExpressResult::FALLBACK;
            }
            let Some(lp) = (match lookup_cached_write_page(ctx, asm, a5) {
                Some(p) => Some(p),
                None => unsafe { resolve_express_write_slow(ctx, asm, space, a5, 4) },
            }) else {
                return ExpressResult::FALLBACK;
            };
            // SAFETY: `lp` is validated writable user RAM of length 4.
            let raw_len = unsafe { core::ptr::read_unaligned(lp as *const i32) };
            let Ok(user_len) = usize::try_from(raw_len) else {
                return ExpressResult::FALLBACK;
            };
            let copy_len = user_len.min(16);
            let Some(ap) = (match lookup_cached_write_page(ctx, asm, a4) {
                Some(p) => Some(p),
                None => unsafe { resolve_express_write_slow(ctx, asm, space, a4, copy_len.max(1)) },
            }) else {
                return ExpressResult::FALLBACK;
            };
            (ap, lp, copy_len)
        } else {
            (core::ptr::null_mut(), core::ptr::null_mut(), 0)
        };
        let Some(p1) = (match lookup_cached_write_page(ctx, asm, a1) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_write_slow(ctx, asm, space, a1, head_len) },
        }) else {
            return ExpressResult::FALLBACK;
        };
        let tail_slice: &mut [u8] = if tail_len != 0 {
            let va2 = a1 + head_len;
            let Some(p2) = (match lookup_cached_write_page(ctx, asm, va2) {
                Some(p) => Some(p),
                None => unsafe { resolve_express_write_slow(ctx, asm, space, va2, tail_len) },
            }) else {
                return ExpressResult::FALLBACK;
            };
            // SAFETY: `p2` is validated writable user RAM on a distinct page from `p1`.
            unsafe { core::slice::from_raw_parts_mut(p2, tail_len) }
        } else {
            &mut []
        };
        // SAFETY: `p1` is validated writable user RAM of length `head_len`.
        let head_slice = unsafe { core::slice::from_raw_parts_mut(p1, head_len) };
        let mut sock = socket.borrow_mut();
        if addr_dst.is_null() {
            if let Some(n) = sock.try_express_udp_read(head_slice, tail_slice) {
                let cost = if ctx.shared_heavy_cost > 1 { 2 } else { 1 };
                asm.budget = asm.budget.saturating_sub(cost);
                crate::perf_prof::record_fast_syscall(
                    207,
                    crate::perf_prof::now().wrapping_sub(prof_t0),
                );
                return ExpressResult::handled(n as i64);
            }
        } else if let Some((n, from_bytes)) =
            sock.try_express_udp_read_with_addr(head_slice, tail_slice)
        {
            // SAFETY: validated writable user RAM for `copy_addr_len <= 16` and `4` bytes.
            unsafe {
                if copy_addr_len != 0 {
                    core::ptr::copy_nonoverlapping(from_bytes.as_ptr(), addr_dst, copy_addr_len);
                }
                core::ptr::write_unaligned(len_dst as *mut u32, 16);
            }
            let cost = if ctx.shared_heavy_cost > 1 { 2 } else { 1 };
            asm.budget = asm.budget.saturating_sub(cost);
            crate::perf_prof::record_fast_syscall(
                207,
                crate::perf_prof::now().wrapping_sub(prof_t0),
            );
            return ExpressResult::handled(n as i64);
        }
        if (desc.status_flags & 0x800) == 0 && !sock.has_timeout() {
            sock.set_read_waiter(ctx.current_thread_idx);
            ctx.express_pre_wait = true;
        }
        return ExpressResult::FALLBACK;
    }
    if a4 != 0 {
        return ExpressResult::FALLBACK;
    }
    let cost = if ctx.shared_heavy_cost > 1 { 2 } else { 1 };
    let page_off = a1 & (PAGE - 1);
    let head_len = a2.min(PAGE - page_off);
    let tail_len = a2 - head_len;
    if nr == 206 {
        let space = unsafe { &*ctx.space };
        let Some(p1) = (match lookup_cached_read_page(ctx, asm, a1) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_read_slow(ctx, asm, space, a1, head_len) },
        }) else {
            return ExpressResult::FALLBACK;
        };
        let tail_slice: &[u8] = if tail_len != 0 {
            let va2 = a1 + head_len;
            let Some(p2) = (match lookup_cached_read_page(ctx, asm, va2) {
                Some(p) => Some(p),
                None => unsafe { resolve_express_read_slow(ctx, asm, space, va2, tail_len) },
            }) else {
                return ExpressResult::FALLBACK;
            };
            // SAFETY: `p2` is validated readable user RAM of length `tail_len`.
            unsafe { core::slice::from_raw_parts(p2, tail_len) }
        } else {
            &[]
        };
        // SAFETY: `p1` is validated readable user RAM of length `head_len`.
        let head_slice = unsafe { core::slice::from_raw_parts(p1, head_len) };
        let waiter = if (desc.status_flags & 0x800) == 0 {
            Some(ctx.current_thread_idx)
        } else {
            None
        };
        match socket
            .borrow_mut()
            .try_express_stream_write(head_slice, tail_slice, waiter)
        {
            Some(Ok((n, near_full))) => {
                if near_full {
                    asm.budget = 0;
                } else {
                    asm.budget = asm.budget.saturating_sub(cost);
                }
                crate::perf_prof::record_fast_syscall(
                    206,
                    crate::perf_prof::now().wrapping_sub(prof_t0),
                );
                return ExpressResult::handled(n as i64);
            }
            Some(Err(())) if waiter.is_some() => {
                ctx.express_pre_wait = true;
                return ExpressResult::FALLBACK;
            }
            _ => return ExpressResult::FALLBACK,
        }
    }
    let space = unsafe { &mut *ctx.space };
    let Some(p1) = (match lookup_cached_write_page(ctx, asm, a1) {
        Some(p) => Some(p),
        None => unsafe { resolve_express_write_slow(ctx, asm, space, a1, head_len) },
    }) else {
        return ExpressResult::FALLBACK;
    };
    let tail_slice: &mut [u8] = if tail_len != 0 {
        let va2 = a1 + head_len;
        let Some(p2) = (match lookup_cached_write_page(ctx, asm, va2) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_write_slow(ctx, asm, space, va2, tail_len) },
        }) else {
            return ExpressResult::FALLBACK;
        };
        // SAFETY: `p2` is validated writable user RAM on a distinct page from `p1`.
        unsafe { core::slice::from_raw_parts_mut(p2, tail_len) }
    } else {
        &mut []
    };
    // SAFETY: `p1` is validated writable user RAM of length `head_len`.
    let head_slice = unsafe { core::slice::from_raw_parts_mut(p1, head_len) };
    let mut sock = socket.borrow_mut();
    if let Some(n) = sock.try_express_stream_read(head_slice, tail_slice) {
        asm.budget = asm.budget.saturating_sub(cost);
        crate::perf_prof::record_fast_syscall(207, crate::perf_prof::now().wrapping_sub(prof_t0));
        return ExpressResult::handled(n as i64);
    }
    if (desc.status_flags & 0x800) == 0 && !sock.has_timeout() {
        sock.set_read_waiter(ctx.current_thread_idx);
        ctx.express_pre_wait = true;
    }
    ExpressResult::FALLBACK
}

/// Dispatch non-`62..=70` caller-saved express syscalls (`clock_gettime`,
/// `gettimeofday`, `pselect6`, `sendto`, `recvfrom`, `fstat`, `newfstatat`,
/// `statx`, `rt_sigaction`, `rt_sigprocmask`, `futex`, `unlinkat`, `openat`,
/// `close`) out-of-line so `riscv64_express_io`/`loongarch64_express_io` stay
/// compact.
/// Caller-saved express handler for `getsockopt(209)` / `setsockopt(208)`
/// (`netperf TCP_CRR` hot path) using `ctx.cached_sock_fd` and the 2-slot user
/// page cache (0 page-table walks vs 5 in canonical `socket_io`), falling back
/// cleanly to `files.express_socket_ctrl` for non-i32 options or error paths.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
unsafe fn express_sockopt_rust(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    nr: usize,
    prof_t0: u64,
) -> ExpressResult {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let fd_i32 = a0 as u32 as i32;
    if fd_i32 >= 0 {
        let fd = fd_i32 as usize;
        let desc_ptr = if fd == ctx.cached_sock_fd && !ctx.cached_sock_desc.is_null() {
            Some(ctx.cached_sock_desc)
        } else {
            let files = unsafe { &*ctx.files };
            unsafe { files.raw_description_ptr(fd) }.filter(|&ptr| {
                if matches!(unsafe { &(*ptr).object }, crate::file::Target::Socket(_)) {
                    ctx.non_pipe_caches_dirty = true;
                    ctx.cached_sock_fd = fd;
                    ctx.cached_sock_desc = ptr;
                    true
                } else {
                    false
                }
            })
        };
        if let Some(ptr) = desc_ptr {
            let desc = unsafe { &*ptr };
            if (desc.status_flags & 0x200000) == 0 {
                if let crate::file::Target::Socket(socket) = &desc.object {
                    let level = a1 as u32 as i32;
                    let opt = a2 as u32 as i32;
                    if nr == 209 {
                        if a3 != 0
                            && a4 != 0
                            && (a3 & (PAGE - 1)) + 4 <= PAGE
                            && (a4 & (PAGE - 1)) + 4 <= PAGE
                        {
                            let space = unsafe { &mut *ctx.space };
                            let len_p = match lookup_cached_write_page(ctx, asm, a4) {
                                Some(p) => Some(p),
                                None => unsafe {
                                    resolve_express_write_slow(ctx, asm, space, a4, 4)
                                },
                            };
                            let val_p = match lookup_cached_write_page(ctx, asm, a3) {
                                Some(p) => Some(p),
                                None => unsafe {
                                    resolve_express_write_slow(ctx, asm, space, a3, 4)
                                },
                            };
                            if let (Some(lp), Some(vp)) = (len_p, val_p) {
                                // SAFETY: `lp` and `vp` validated private-writable 4-byte user RAM.
                                let raw_len =
                                    unsafe { core::ptr::read_unaligned(lp as *const i32) };
                                if raw_len >= 4 {
                                    if let Some(val) =
                                        socket.borrow().express_getsockopt_i32(level, opt)
                                    {
                                        unsafe {
                                            core::ptr::write_unaligned(vp as *mut i32, val);
                                            core::ptr::write_unaligned(lp as *mut u32, 4u32);
                                        }
                                        asm.budget =
                                            asm.budget.saturating_sub(ctx.shared_heavy_cost);
                                        crate::perf_prof::record_fast_syscall(
                                            209,
                                            crate::perf_prof::now().wrapping_sub(prof_t0),
                                        );
                                        return ExpressResult::handled(0);
                                    }
                                }
                            }
                        }
                    } else if a4 >= 4 && a3 != 0 && (a3 & (PAGE - 1)) + 4 <= PAGE {
                        let space = unsafe { &*ctx.space };
                        let val_p = match lookup_cached_read_page(ctx, asm, a3) {
                            Some(p) => Some(p),
                            None => unsafe { resolve_express_read_slow(ctx, asm, space, a3, 4) },
                        };
                        if let Some(vp) = val_p {
                            // SAFETY: `vp` validated readable 4-byte user RAM.
                            let val = unsafe { core::ptr::read_unaligned(vp as *const i32) };
                            if socket
                                .borrow_mut()
                                .express_setsockopt_i32(level, opt, val)
                                .is_some()
                            {
                                asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
                                crate::perf_prof::record_fast_syscall(
                                    208,
                                    crate::perf_prof::now().wrapping_sub(prof_t0),
                                );
                                return ExpressResult::handled(0);
                            }
                        }
                    }
                }
            }
        }
    }
    unsafe { express_socket_ctrl_rust(ctx, asm, a0, a1, a2, a3, a4, 0, nr, prof_t0) }
}

/// Caller-saved express handler for socket control syscalls (`198` `socket`,
/// `200` `bind`, `203` `connect`, plus cold fallbacks for `208`/`209`).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
unsafe fn express_socket_ctrl_rust(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    nr: usize,
    prof_t0: u64,
) -> ExpressResult {
    if ctx.rt_deadline != 0 {
        return ExpressResult::FALLBACK;
    }
    let files = unsafe { &mut *ctx.files };
    let fs = unsafe { &mut *ctx.fs };
    let pool = unsafe { &*ctx.pool };
    let space = unsafe { &mut *ctx.space };
    let tag_before = space.tlb_tag();
    let req = crate::syscall::FileRequest {
        number: nr,
        args: [a0, a1, a2, a3, a4, a5],
    };
    let Some(val) = files.express_socket_ctrl(fs, pool, space, req, ctx.nofile, &mut ctx.pre_wait)
    else {
        if space.tlb_tag() != tag_before || space.needs_tlb_flush() {
            unsafe { invalidate_express_user_pages(ctx, asm) };
            flush_pending_tlb(space);
        }
        return ExpressResult::FALLBACK;
    };
    if space.tlb_tag() != tag_before || space.needs_tlb_flush() {
        unsafe { invalidate_express_user_pages(ctx, asm) };
        flush_pending_tlb(space);
    }
    if nr == 198 && val >= 0 {
        let new_fd = val as usize;
        unsafe { invalidate_express_fd_slot(ctx, asm, new_fd) };
        if let Some(ptr) = unsafe { files.raw_description_ptr(new_fd) } {
            ctx.cached_sock_fd = new_fd;
            ctx.cached_sock_desc = ptr;
        }
    }
    asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
    crate::perf_prof::record_fast_syscall(nr, crate::perf_prof::now().wrapping_sub(prof_t0));
    ExpressResult::handled(val)
}

/// Caller-saved express handler for stream-socket `read(63)` / `write(64)`
/// (`iperf3` TCP hot path) bypassing full 32-GPR traps and `try_fast_file_syscall`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
unsafe fn express_stream_socket_io(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    fd: usize,
    desc_ptr: *mut gensokyo::fd::Description<crate::file::Target>,
    a1: usize,
    a2: usize,
    nr: usize,
    prof_t0: u64,
) -> ExpressResult {
    if ctx.rt_deadline != 0 {
        return ExpressResult::FALLBACK;
    }
    // If `cached_sock_fd` was primed by `socket(198)`/`setsockopt(208)` for a
    // datagram socket, promote it into `udp_cache` so `iperf` UDP uses the lean
    // zero-page-walk `express_udp_io` lane.
    if let crate::file::Target::Socket(socket) = unsafe { &(*desc_ptr).object } {
        if socket.borrow().is_datagram() {
            if fd < usize::from(u16::MAX) {
                let udp_slot = fd & 15;
                ctx.udp_cache_fds[udp_slot] = fd as u16;
                ctx.udp_cache_descs[udp_slot] = desc_ptr;
                ctx.udp_cache_mask |= 1u16 << udp_slot;
            }
            return unsafe { express_udp_io(ctx, asm, desc_ptr, a1, a2, nr, prof_t0) };
        }
    }
    let files = unsafe { &*ctx.files };
    let space = unsafe { &mut *ctx.space };
    let tag_before = space.tlb_tag();
    let res = unsafe {
        files.express_stream_socket_rw(space, desc_ptr, fd, a1, a2, nr, ctx.current_thread_idx)
    };
    if space.tlb_tag() != tag_before || space.needs_tlb_flush() {
        unsafe { invalidate_express_user_pages(ctx, asm) };
        flush_pending_tlb(space);
    }
    match res {
        Some(Ok(val)) => {
            // Stream sockets match `try_fast_file_syscall` accounting (no pipe
            // `.min(63)` truncation) so `iperf3 -P 5` fills all parallel sockets
            // in one burst without premature forced yields.
            let cost = if ctx.single_waiter {
                8
            } else {
                ctx.shared_heavy_cost
            };
            asm.budget = asm.budget.saturating_sub(cost);
            crate::perf_prof::record_fast_syscall(
                nr,
                crate::perf_prof::now().wrapping_sub(prof_t0),
            );
            ExpressResult::handled(val)
        }
        Some(Err(true)) => {
            ctx.express_pre_wait = true;
            ExpressResult::FALLBACK
        }
        _ => ExpressResult::FALLBACK,
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
unsafe fn express_non_io_rust(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    nr: usize,
    prof_t0: u64,
) -> ExpressResult {
    match nr {
        56 | 57 | 34 => unsafe { express_fs_meta(ctx, asm, a0, a1, a2, a3, nr, prof_t0) },
        35 => unsafe { express_unlink_fast(ctx, asm, a0, a1, a2, a3, prof_t0) },
        113 | 169 => unsafe { express_clock_rust(ctx, asm, a0, a1, nr, prof_t0) },
        72 => unsafe { express_pselect6_rust(ctx, asm, a0, a1, a2, a3, a4, a5, prof_t0) },
        198 | 200 | 203 => unsafe {
            express_socket_ctrl_rust(ctx, asm, a0, a1, a2, a3, a4, a5, nr, prof_t0)
        },
        206 | 207 => unsafe { express_socket_io(ctx, asm, a0, a1, a2, a3, a4, a5, nr, prof_t0) },
        208 | 209 => unsafe { express_sockopt_rust(ctx, asm, a0, a1, a2, a3, a4, nr, prof_t0) },
        79 | 80 | 291 => unsafe { express_stat_rust(ctx, asm, a0, a1, a2, a3, a4, nr, prof_t0) },
        134 => unsafe { express_sigaction_rust(ctx, asm, a0, a1, a2, a3, prof_t0) },
        135 => unsafe { express_sigprocmask_rust(ctx, asm, a0, a1, a2, a3, prof_t0) },
        98 => unsafe { express_futex_rust(ctx, asm, a0, a1, a2, a3, a5, prof_t0) },
        99 => {
            if ctx.thread_state.is_null() {
                return ExpressResult::FALLBACK;
            }
            // SAFETY: sole hart, SIE=0; `ctx.thread_state` points to the live
            // running thread's `ThreadState` for this slice.
            let ok = unsafe { (*ctx.thread_state).set_robust_list(a0, a1) };
            asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
            crate::perf_prof::record_fast_syscall(
                99,
                crate::perf_prof::now().wrapping_sub(prof_t0),
            );
            ExpressResult::handled(if ok { 0 } else { -22 })
        }
        214 => unsafe { express_brk_rust(ctx, asm, a0, prof_t0) },
        215 => {
            if ctx.rt_deadline == 0 && !ctx.space.is_null() && asm.budget > 0 {
                let space = unsafe { &mut *ctx.space };
                if !space.uses_shadow_tables() {
                    if let Ok(()) = unsafe { space.unmap_region(a0, a1) } {
                        let lo = a0 & !(gensokyo::mm::paging::PAGE_SIZE - 1);
                        let hi = a0.saturating_add(a1.saturating_add(4095) & !4095);
                        if space.needs_tlb_flush() {
                            unsafe { invalidate_express_user_pages_range(ctx, asm, lo, hi) };
                            flush_pending_tlb(space);
                        }
                        asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
                        crate::perf_prof::record_fast_syscall(
                            215,
                            crate::perf_prof::now().wrapping_sub(prof_t0),
                        );
                        return ExpressResult::handled(0);
                    }
                }
            }
            let req = crate::syscall::MemoryRequest {
                number: 215,
                args: [a0, a1, a2, a3, a4, a5],
            };
            match try_fast_memory_syscall(req) {
                Some(val) => {
                    crate::perf_prof::record_fast_syscall(
                        215,
                        crate::perf_prof::now().wrapping_sub(prof_t0),
                    );
                    ExpressResult::handled(val)
                }
                None => ExpressResult::FALLBACK,
            }
        }
        222 => {
            // Fast path for non-fixed `MAP_PRIVATE | MAP_ANONYMOUS` (`flags == 0x22`),
            // bypassing `files.memory()` and full user-page cache invalidation.
            if a3 == 0x22
                && (a2 & !7) == 0
                && a1 != 0
                && a1 <= gensokyo::mm::user::MAX_MAP_BYTES
                && (a5 & 4095) == 0
                && ctx.rt_deadline == 0
                && !ctx.space.is_null()
                && asm.budget > 0
            {
                let rounded = a1.checked_add(4095).map(|v| v & !4095);
                if rounded.and_then(|r| a5.checked_add(r)).is_some() {
                    let space = unsafe { &mut *ctx.space };
                    if !space.uses_shadow_tables() {
                        let permissions = gensokyo::mm::paging::Permissions {
                            read: a2 & 1 != 0 || a2 & 2 != 0,
                            write: a2 & 2 != 0,
                            execute: a2 & 4 != 0,
                            user: true,
                            device: false,
                        };
                        if let Ok(address) = space.find_mapping(a0, a1) {
                            // SAFETY: sole hart with SIE=0; fresh non-fixed private anonymous VMA.
                            if unsafe { space.map_anonymous_private_free(address, a1, permissions) }
                                .is_ok()
                            {
                                if space.needs_tlb_flush() {
                                    flush_pending_tlb(space);
                                }
                                asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
                                crate::perf_prof::record_fast_syscall(
                                    222,
                                    crate::perf_prof::now().wrapping_sub(prof_t0),
                                );
                                return ExpressResult::handled(address as i64);
                            }
                        }
                    }
                }
            }
            let req = crate::syscall::MemoryRequest {
                number: 222,
                args: [a0, a1, a2, a3, a4, a5],
            };
            match try_fast_memory_syscall(req) {
                Some(val) => {
                    crate::perf_prof::record_fast_syscall(
                        222,
                        crate::perf_prof::now().wrapping_sub(prof_t0),
                    );
                    ExpressResult::handled(val)
                }
                None => ExpressResult::FALLBACK,
            }
        }
        233 => {
            if ctx.rt_deadline == 0 && !ctx.space.is_null() && asm.budget > 0 {
                let space = unsafe { &mut *ctx.space };
                if !space.uses_shadow_tables() {
                    let advice = a2 as u32 as i32;
                    let res = match advice {
                        4 => Some(space.madvise_range(a0, a1, true)),
                        8 => Some(space.madvise_free_range(a0, a1)),
                        0 | 1 | 2 | 3 | 14 | 15 | 16 | 17 => {
                            Some(space.madvise_range(a0, a1, false))
                        }
                        _ => None,
                    };
                    if let Some(Ok(())) = res {
                        if space.needs_tlb_flush() {
                            let lo = a0 & !(gensokyo::mm::paging::PAGE_SIZE - 1);
                            let hi = a0.saturating_add(a1.saturating_add(4095) & !4095);
                            unsafe { invalidate_express_user_pages_range(ctx, asm, lo, hi) };
                            flush_pending_tlb(space);
                        }
                        asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
                        crate::perf_prof::record_fast_syscall(
                            233,
                            crate::perf_prof::now().wrapping_sub(prof_t0),
                        );
                        return ExpressResult::handled(0);
                    }
                }
            }
            let req = crate::syscall::MemoryRequest {
                number: 233,
                args: [a0, a1, a2, a3, a4, a5],
            };
            match try_fast_memory_syscall(req) {
                Some(val) => {
                    crate::perf_prof::record_fast_syscall(
                        233,
                        crate::perf_prof::now().wrapping_sub(prof_t0),
                    );
                    ExpressResult::handled(val)
                }
                None => ExpressResult::FALLBACK,
            }
        }
        226 => {
            let req = crate::syscall::MemoryRequest {
                number: 226,
                args: [a0, a1, a2, a3, a4, a5],
            };
            match try_fast_memory_syscall(req) {
                Some(val) => {
                    crate::perf_prof::record_fast_syscall(
                        226,
                        crate::perf_prof::now().wrapping_sub(prof_t0),
                    );
                    ExpressResult::handled(val)
                }
                None => ExpressResult::FALLBACK,
            }
        }
        _ => ExpressResult::FALLBACK,
    }
}

/// Outlined helper for single-page express pipe `read(63)` / `write(64)` so
/// `try_express_io` keeps a minimal prologue and register save footprint.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
unsafe fn express_pipe_io(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    fd: usize,
    desc_ptr: *mut gensokyo::fd::Description<crate::file::Target>,
    a1: usize,
    a2: usize,
    nr: usize,
    prof_t0: u64,
) -> ExpressResult {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    if matches!(nr, 63 | 64)
        && a2 > 0
        && a2 <= PAGE
        && (a1 & (PAGE - 1)) + a2 <= PAGE
        && a1.checked_add(a2).is_some()
    {
        // Under `CALL_QUANTUM_SINGLE = 2048`, charge 32 for pipe I/O when a peer
        // is blocked (`2048 / 32 = 64` calls) so pipe fairness stays unchanged.
        let cost = if ctx.single_waiter {
            32
        } else {
            ctx.shared_heavy_cost
        };
        let desc = unsafe { &*desc_ptr };
        if let crate::file::Target::Pipe(pipe) = &desc.object {
            if nr == 64 && (desc.status_flags & 3) != 0 && pipe.is_writer() {
                let space = unsafe { &*ctx.space };
                let src_ptr = if (a1 & !(PAGE - 1)) == asm.user_va_page {
                    Some(((asm.user_pa_rw & !(PAGE - 1)) + (a1 & (PAGE - 1))) as *const u8)
                } else {
                    unsafe { resolve_express_read_slow(ctx, asm, space, a1, a2) }
                };
                if let Some(p) = src_ptr {
                    let write_res = if a2 <= 8 {
                        // SAFETY: `p` is validated readable user RAM of length `a2 <= 8`,
                        // disjoint from the pipe ring on sole hart with SIE=0.
                        match unsafe { pipe.try_write_small_empty(p, a2) } {
                            Some(n) => Ok(n),
                            None => {
                                // SAFETY: `p` is validated readable user RAM of length `a2`.
                                let src = unsafe { core::slice::from_raw_parts(p, a2) };
                                pipe.write(src, true)
                            }
                        }
                    } else {
                        // Larger pipe writes may grow `Ring::bytes` via `ensure_capacity`;
                        // disarm cached raw buffer pointer first.
                        asm.pipe_w_fd = crate::user::EXPRESS_INVALID_FD;
                        // SAFETY: `p` is validated readable user RAM of length `a2`.
                        let src = unsafe { core::slice::from_raw_parts(p, a2) };
                        pipe.write(src, true)
                    };
                    match write_res {
                        Ok(n) => {
                            if a2 <= 8 {
                                if let Some(ptrs) = pipe.small_write_ptrs() {
                                    asm.pipe_w_fd = fd;
                                    asm.pipe_w_buf = ptrs.buf;
                                    asm.pipe_w_len_ptr = ptrs.len_ptr;
                                    asm.pipe_w_head_ptr = ptrs.head_ptr;
                                    asm.pipe_w_cow_ptr = ptrs.cow_ptr;
                                    asm.pipe_w_readers_ptr = ptrs.readers_ptr;
                                    asm.pipe_w_waiter_ptr = ptrs.waiter_ptr;
                                    let dptr = unsafe { *DIRECT_SWITCH_CTX.0.get() };
                                    if !dptr.is_null() {
                                        let dctx = unsafe { &*dptr };
                                        let a_idx = dctx.current_idx;
                                        let fam = unsafe { &*dctx.family };
                                        if let Some(at) = fam.threads[a_idx].as_ref() {
                                            if let Some(ap) = fam.processes[at.proc_idx].as_ref() {
                                                if let Some(af) = ap.files.as_ref() {
                                                    let pwc =
                                                        unsafe { &mut *PIPE_WRITE_CACHE.0.get() };
                                                    pwc[a_idx & 127] = PipeWriteCacheEntry {
                                                        family_gen: dctx.family_gen,
                                                        tid_idx: a_idx as u16,
                                                        proc_idx: at.proc_idx as u16,
                                                        incarnation: ap.incarnation,
                                                        fd_gen: af.fd_gen(),
                                                        w_fd: fd,
                                                        w_desc: desc_ptr,
                                                    };
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            asm.budget = if ctx.single_waiter
                                && gensokyo::pipe::peek_pipe_wake_hint().is_some()
                            {
                                // A pipe write that actually woke a blocked peer caps the
                                // remaining slice budget so subsequent non-waking fast syscalls
                                // still yield within 64 calls without penalizing self-pipes
                                // (e.g. `lmbench lat_ctx` `benchmark_overhead`).
                                asm.budget.saturating_sub(cost).min(63)
                            } else {
                                asm.budget.saturating_sub(cost)
                            };
                            crate::perf_prof::record_fast_syscall(
                                nr,
                                crate::perf_prof::now().wrapping_sub(prof_t0),
                            );
                            return ExpressResult::handled(n as i64);
                        }
                        Err(gensokyo::pipe::Error::WouldBlock)
                            if (desc.status_flags & 0x800) == 0 =>
                        {
                            pipe.set_write_waiter(ctx.current_thread_idx);
                            ctx.express_pre_wait = true;
                            return ExpressResult::FALLBACK;
                        }
                        _ => return ExpressResult::FALLBACK,
                    }
                }
                return ExpressResult::FALLBACK;
            }
            if nr == 63 && (desc.status_flags & 3) != 1 && pipe.is_reader() {
                if pipe.readable_bytes() == 0 {
                    if !pipe.has_writers() {
                        asm.budget = asm.budget.saturating_sub(cost);
                        crate::perf_prof::record_fast_syscall(
                            nr,
                            crate::perf_prof::now().wrapping_sub(prof_t0),
                        );
                        return ExpressResult::handled(0);
                    }
                    if (desc.status_flags & 0x800) == 0 {
                        pipe.set_read_waiter(ctx.current_thread_idx);
                        ctx.express_pre_wait = true;
                    }
                    return ExpressResult::FALLBACK;
                }
                let space = unsafe { &mut *ctx.space };
                let dst_ptr = if (a1 & !(PAGE - 1)) == asm.user_va_page && (asm.user_pa_rw & 1) != 0
                {
                    Some(((asm.user_pa_rw & !(PAGE - 1)) + (a1 & (PAGE - 1))) as *mut u8)
                } else {
                    unsafe { resolve_express_write_slow(ctx, asm, space, a1, a2) }
                };
                if let Some(p) = dst_ptr {
                    let read_res = if a2 <= 8 {
                        // SAFETY: `p` is validated private-writable user RAM of length `a2 <= 8`,
                        // disjoint from the pipe ring on sole hart with SIE=0.
                        match unsafe { pipe.try_take_small(p, a2) } {
                            Some(n) => Ok(n),
                            None => {
                                // SAFETY: `p` is validated private-writable user RAM of length `a2`.
                                let dst = unsafe { core::slice::from_raw_parts_mut(p, a2) };
                                pipe.take_into(dst)
                            }
                        }
                    } else {
                        // SAFETY: `p` is validated private-writable user RAM of length `a2`.
                        let dst = unsafe { core::slice::from_raw_parts_mut(p, a2) };
                        pipe.take_into(dst)
                    };
                    if let Ok(n) = read_res {
                        if n > 0 {
                            asm.budget = if ctx.single_waiter
                                && gensokyo::pipe::peek_pipe_wake_hint().is_some()
                            {
                                asm.budget.saturating_sub(cost).min(63)
                            } else {
                                asm.budget.saturating_sub(cost)
                            };
                            crate::perf_prof::record_fast_syscall(
                                nr,
                                crate::perf_prof::now().wrapping_sub(prof_t0),
                            );
                            return ExpressResult::handled(n as i64);
                        }
                    }
                }
                return ExpressResult::FALLBACK;
            }
        }
    }
    ExpressResult::FALLBACK
}

/// Publish verified unlinks before a fault can replace the pathname page
/// or a signal handler / ordinary syscall can observe directory contents.
#[inline(always)]
pub(crate) fn finish_unlinks_on_user_trap() {
    #[cfg(not(feature = "perf-profile"))]
    // SAFETY: both user trap entries run with interrupts off on the sole
    // hart, before borrowing any slice state. Only a live guard arms limit.
    unsafe {
        if (*crate::user::UNLINK_RUN_CTX.0.get()).limit != 0 {
            flush_unlink_run_if_active(
                &mut *FAST_FILE_CTX.0.get(),
                &mut *crate::user::EXPRESS_ASM_CTX.0.get(),
                true,
            );
        }
    }
}

/// Synchronously commit any trap-verified unlinks buffered in `UNLINK_RUN_CTX`
/// and optionally restore `EXPRESS_ASM_CTX.enabled = 1` when remaining inside
/// the active slice.
#[inline(always)]
unsafe fn flush_unlink_run_if_active(
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    restore_enabled: bool,
) {
    #[cfg(not(feature = "perf-profile"))]
    {
        let ur = &mut *crate::user::UNLINK_RUN_CTX.0.get();
        if ur.limit != 0 {
            let start_hint = ur.start_hint;
            let done = ur.done;
            ur.limit = 0;
            ur.done = 0;
            if done != 0 {
                crate::file::Files::commit_unlink_run(&ctx.cache, start_hint, done);
                asm.stat_valid = 0;
                ctx.non_pipe_caches_dirty = true;
            }
            if restore_enabled && !ctx.files.is_null() && ctx.no_hooks && ctx.rt_deadline == 0 {
                asm.enabled = 1;
            }
        }
    }
    #[cfg(feature = "perf-profile")]
    let _ = (ctx, asm, restore_enabled);
}

/// Direct 1-hop zero-call express leaf for `unlinkat(dirfd, path, 0)`
/// (`lmbench lat_fs` `benchmark_rm`) invoked directly from `trap.S`
/// `.Ltry_express_fs_leaf`. Returns `FALLBACK` on any miss so `trap.S` reloads
/// args from `TrapFrame` and dispatches to `express_io` without any non-tail
/// call or `ra` spill on the 99.9% hit path.
#[inline(always)]
pub fn try_express_unlink(path_va: usize) -> ExpressResult {
    // SAFETY: sole hart, SIE=0; invoked solely from `trap.S` `.Ltry_express_fs_leaf`
    // after `asm.enabled == 1` (or `UNLINK_RUN_CTX.limit != 0`) has verified
    // `!ctx.files.is_null()`, `ctx.no_hooks`, `ctx.rt_deadline == 0`, and `asm.budget > 0`.
    unsafe {
        let ctx = &mut *FAST_FILE_CTX.0.get();
        let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
        #[cfg(not(feature = "perf-profile"))]
        {
            let ur = &mut *crate::user::UNLINK_RUN_CTX.0.get();
            // Only the flags-zero unlink entry can arrive here with a
            // live cursor. Keep the same deadline and budget as trap.S.
            #[cfg(feature = "disk-suite")]
            let alarm = crate::arch::watchdog::has_fatal_alarm();
            #[cfg(not(feature = "disk-suite"))]
            let alarm = false;
            if ur.done < ur.limit
                && !alarm
                && asm.budget > asm.heavy_step
                && crate::file::Files::retry_unlink_run(&*ctx.space, path_va, &mut ctx.cache, ur)
                    .is_some()
            {
                asm.budget -= asm.heavy_step;
                return ExpressResult::handled(0);
            }
        }
        flush_unlink_run_if_active(ctx, asm, true);
        #[cfg(feature = "disk-suite")]
        if crate::arch::watchdog::has_fatal_alarm() {
            return ExpressResult::FALLBACK;
        }
        #[cfg(not(feature = "perf-profile"))]
        {
            if ctx.fs_leaf_ok && asm.enabled != 0 && asm.budget != 0 {
                ctx.non_pipe_caches_dirty = true;
                let files = &*ctx.files;
                let space = &*ctx.space;
                if let Some(v) = files.try_express_unlinkat_leaf(space, path_va, &ctx.cache) {
                    asm.stat_valid = 0;
                    asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
                    if asm.budget > asm.heavy_step {
                        let ur = &mut *crate::user::UNLINK_RUN_CTX.0.get();
                        if crate::file::Files::try_arm_unlink_run(&ctx.cache, ur) {
                            asm.enabled = 0;
                        }
                    }
                    return ExpressResult::handled(v);
                }
            }
        }
        #[cfg(feature = "perf-profile")]
        let _ = path_va;
        ExpressResult::FALLBACK
    }
}

/// Direct 1-hop zero-call express leaf for `openat(dirfd, path, flags, mode)`
/// (`lat_fs` `benchmark_mk`) invoked directly from `trap.S`
/// `.Ltry_express_fs_leaf`. Returns `FALLBACK` on any miss so `trap.S` reloads
/// args from `TrapFrame` and dispatches to `express_io` with minimal spills.
#[inline(always)]
pub fn try_express_openat(path_va: usize, flags: usize, mode: usize) -> ExpressResult {
    // SAFETY: sole hart, SIE=0; invoked solely from `trap.S` `.Ltry_express_fs_leaf`
    // after `asm.enabled == 1` has verified `!ctx.files.is_null()`, `ctx.no_hooks`,
    // `ctx.rt_deadline == 0`, and `asm.budget > 0`.
    unsafe {
        #[cfg(feature = "disk-suite")]
        if crate::arch::watchdog::has_fatal_alarm() {
            return ExpressResult::FALLBACK;
        }
        #[cfg(not(feature = "perf-profile"))]
        {
            let ctx = &mut *FAST_FILE_CTX.0.get();
            let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
            if ctx.fs_leaf_ok && (flags as u32 & 0x40) != 0 {
                ctx.non_pipe_caches_dirty = true;
                let files = &mut *ctx.files;
                let pool = &*ctx.pool;
                let space = &*ctx.space;
                if let Some((
                    fd,
                    desc_ptr,
                    raw_node,
                    status_flags,
                    promoted_ptrs,
                    zero_cap,
                    zero_mask,
                )) = files.try_express_openat_leaf(
                    pool,
                    space,
                    path_va,
                    flags as u32,
                    mode as u32,
                    ctx.nofile,
                    &mut ctx.cache,
                    ctx.create_write_hint,
                ) {
                    prearm_express_ram_fd(
                        ctx,
                        asm,
                        fd,
                        desc_ptr,
                        raw_node,
                        status_flags,
                        Some((promoted_ptrs, zero_cap, zero_mask)),
                    );
                    asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
                    return ExpressResult::handled(fd as i64);
                }
            }
        }
        #[cfg(feature = "perf-profile")]
        let _ = (path_va, flags, mode);
        ExpressResult::FALLBACK
    }
}

/// Direct 1-hop zero-call express leaf for `close(fd)` (`lat_fs` and
/// `Simple open/close`) invoked directly from `trap.S` `.Ltry_express_fs_leaf`.
/// Keeps zero stack frame and zero callee-saved spills on the 99.9% hit path;
/// returns `FALLBACK` when `fd != cached_fd` or `file_zero_cap != 0` (unused
/// pre-promoted file closed without write) so `express_io` handles slow paths.
#[inline(always)]
pub fn try_express_close(a0: usize) -> ExpressResult {
    // SAFETY: sole hart, SIE=0; invoked solely from `trap.S` `.Ltry_express_fs_leaf`
    // after `asm.enabled == 1` has verified `!ctx.files.is_null()`, `ctx.no_hooks`,
    // `ctx.rt_deadline == 0`, and `asm.budget > 0`.
    unsafe {
        #[cfg(feature = "disk-suite")]
        if crate::arch::watchdog::has_fatal_alarm() {
            return ExpressResult::FALLBACK;
        }
        #[cfg(not(feature = "perf-profile"))]
        {
            let ctx = &mut *FAST_FILE_CTX.0.get();
            let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
            // Negative `i32` sign-extends to `>= 0xffff_ffff_8000_0000`, which
            // can never equal `asm.cached_fd` (`< MAX_FDS` or `1 << 32`).
            let fd = (a0 as u32 as i32) as usize;
            if fd == asm.cached_fd && ctx.locks_empty && asm.file_zero_cap == 0 {
                ctx.non_pipe_caches_dirty = true;
                let files = &mut *ctx.files;
                if let Some(v) = files.try_express_close_cached_leaf(fd) {
                    ctx.cache.invalidate_fds();
                    asm.stat_valid = 0;
                    asm.cached_fd = crate::user::EXPRESS_INVALID_FD;
                    asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
                    return ExpressResult::handled(v);
                }
            }
        }
        #[cfg(feature = "perf-profile")]
        let _ = a0;
        ExpressResult::FALLBACK
    }
}

/// Rust express syscall entry invoked from `trap.S` on pure-asm cache misses,
/// file growth, cross-page/unaligned buffers, `readv`/`writev`, `unlinkat`/
/// `openat`/`close`, `pselect6`, `clock_gettime`/`gettimeofday`, UDP I/O, or
/// `perf-profile`.
///
/// Uses direct branches to outlined handlers (no jump table, minimal prologue).
#[inline(always)]
pub fn try_express_io(
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    nr: usize,
) -> ExpressResult {
    // SAFETY: sole hart, SIE=0; pointers in `FAST_FILE_CTX` and `EXPRESS_ASM_CTX`
    // are non-null only while `FastFileGuard` is live on `run_family`'s stack.
    unsafe {
        let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
        let ctx = &mut *FAST_FILE_CTX.0.get();
        flush_unlink_run_if_active(ctx, asm, true);
        #[cfg(feature = "disk-suite")]
        {
            if asm.enabled == 0 {
                let next_stride = asm.watchdog_stride.wrapping_add(1);
                asm.watchdog_stride = next_stride;
                if next_stride == 0 {
                    return ExpressResult::FALLBACK;
                }
            }
            if crate::arch::watchdog::has_fatal_alarm() {
                return ExpressResult::FALLBACK;
            }
        }
        let prof_t0 = crate::perf_prof::now();
        if ctx.rt_deadline != 0 && crate::arch::time::ticks() >= ctx.rt_deadline {
            return ExpressResult::FALLBACK;
        }
        if ctx.files.is_null() || asm.budget == 0 || !ctx.no_hooks {
            return ExpressResult::FALLBACK;
        }
        if nr.wrapping_sub(62) > 8 {
            ctx.non_pipe_caches_dirty = true;
            return express_non_io_rust(ctx, asm, a0, a1, a2, a3, a4, a5, nr, prof_t0);
        }
        let fd_i32 = a0 as u32 as i32;
        if fd_i32 < 0 {
            return ExpressResult::FALLBACK;
        }
        let fd = fd_i32 as usize;
        if fd == asm.pipe_w_fd {
            // Any fallback out of `.Lasm_pipe_write_small` into Rust disarms
            // the cached raw pipe ring pointer before `pipe.write` / `writev`
            // can grow `Ring::bytes`.
            asm.pipe_w_fd = crate::user::EXPRESS_INVALID_FD;
        }
        let udp_slot = fd & 15;
        if ((ctx.udp_cache_mask >> udp_slot) & 1) != 0
            && usize::from(ctx.udp_cache_fds[udp_slot]) == fd
        {
            return express_udp_io(ctx, asm, ctx.udp_cache_descs[udp_slot], a1, a2, nr, prof_t0);
        }
        if fd == ctx.cached_sock_fd && !ctx.cached_sock_desc.is_null() && matches!(nr, 63 | 64) {
            return express_stream_socket_io(
                ctx,
                asm,
                fd,
                ctx.cached_sock_desc,
                a1,
                a2,
                nr,
                prof_t0,
            );
        }
        if fd != asm.cached_fd {
            const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
            match populate_express_fd_cache(ctx, asm, fd) {
                ExpressFdKind::CachedRam => {}
                ExpressFdKind::Udp(desc_ptr) => {
                    ctx.non_pipe_caches_dirty = true;
                    if fd < usize::from(u16::MAX) {
                        ctx.udp_cache_fds[udp_slot] = fd as u16;
                        ctx.udp_cache_descs[udp_slot] = desc_ptr;
                        ctx.udp_cache_mask |= 1u16 << udp_slot;
                    }
                    return express_udp_io(ctx, asm, desc_ptr, a1, a2, nr, prof_t0);
                }
                ExpressFdKind::StreamSock(desc_ptr) => {
                    ctx.non_pipe_caches_dirty = true;
                    ctx.cached_sock_fd = fd;
                    ctx.cached_sock_desc = desc_ptr;
                    if matches!(nr, 63 | 64) {
                        return express_stream_socket_io(
                            ctx, asm, fd, desc_ptr, a1, a2, nr, prof_t0,
                        );
                    }
                    return ExpressResult::FALLBACK;
                }
                ExpressFdKind::Pipe(desc_ptr) => {
                    return express_pipe_io(ctx, asm, fd, desc_ptr, a1, a2, nr, prof_t0);
                }
                ExpressFdKind::Other => {
                    ctx.non_pipe_caches_dirty = true;
                    // Prime user_va_page/user_pa_rw for pure-assembly `/dev/null` write
                    // and `/dev/zero` 1-byte read so subsequent calls hit pure-asm express.
                    if fd < 64 {
                        let bit = 1u64 << fd;
                        if nr == 64
                            && (asm.null_write_fd_mask & bit) != 0
                            && a2 > 0
                            && a2 <= PAGE
                            && (a1 & (PAGE - 1)) + a2 <= PAGE
                        {
                            let space = &*ctx.space;
                            if (a1 & !(PAGE - 1)) == asm.user_va_page
                                || resolve_express_read_slow(ctx, asm, space, a1, a2).is_some()
                            {
                                asm.budget = asm.budget.saturating_sub(asm.budget_step);
                                crate::perf_prof::record_fast_syscall(
                                    nr,
                                    crate::perf_prof::now().wrapping_sub(prof_t0),
                                );
                                return ExpressResult::handled(a2 as i64);
                            }
                        } else if nr == 63 && (asm.zero_read_fd_mask & bit) != 0 && a2 == 1 {
                            let space = &mut *ctx.space;
                            let dst = if (a1 & !(PAGE - 1)) == asm.user_va_page
                                && (asm.user_pa_rw & 1) != 0
                            {
                                Some(
                                    ((asm.user_pa_rw & !(PAGE - 1)) + (a1 & (PAGE - 1))) as *mut u8,
                                )
                            } else {
                                resolve_express_write_slow(ctx, asm, space, a1, 1)
                            };
                            if let Some(p) = dst {
                                *p = 0;
                                asm.budget = asm.budget.saturating_sub(asm.budget_step);
                                crate::perf_prof::record_fast_syscall(
                                    nr,
                                    crate::perf_prof::now().wrapping_sub(prof_t0),
                                );
                                return ExpressResult::handled(1);
                            }
                        }
                    }
                    return ExpressResult::FALLBACK;
                }
            }
        }
        let val = if nr == 65 || nr == 66 || nr == 69 || nr == 70 {
            let space = &mut *ctx.space;
            let Some(n) = express_vec_io(ctx, asm, space, nr, a1, a2, a3) else {
                return ExpressResult::FALLBACK;
            };
            n
        } else if nr == 63 || nr == 67 {
            let Some(n) = express_read_rust(ctx, asm, a1, a2, a3, nr) else {
                return ExpressResult::FALLBACK;
            };
            n
        } else if nr == 64 || nr == 68 {
            let Some(n) = express_write_rust(ctx, asm, a1, a2, a3, nr) else {
                return ExpressResult::FALLBACK;
            };
            n
        } else if nr == 62 {
            let Some(n) = express_lseek_rust(ctx, a1, a2) else {
                return ExpressResult::FALLBACK;
            };
            n
        } else {
            return ExpressResult::FALLBACK;
        };
        asm.budget = asm.budget.saturating_sub(asm.budget_step);
        crate::perf_prof::record_fast_syscall(nr, crate::perf_prof::now().wrapping_sub(prof_t0));
        ExpressResult::handled(val)
    }
}

/// Attempt to service non-blocking `rt_sigaction(134)` / `rt_sigprocmask(135)`
/// inline inside the trap handler when no cross-thread or pending-signal
/// side effects require unwinding to `run_family`.
pub fn try_fast_signal_syscall(request: crate::syscall::SignalRequest) -> Option<i64> {
    // SAFETY: sole hart, SIE=0; pointers are non-null only while `FastFileGuard`
    // is live on `run_family`'s suspended stack frame, and user mode is frozen.
    unsafe {
        let ctx = &mut *FAST_FILE_CTX.0.get();
        let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
        if ctx.signals.is_null() || ctx.thread_signals.is_null() || asm.budget == 0 {
            return None;
        }
        let sig = &mut *ctx.signals;
        let thread_sig = &mut *ctx.thread_signals;
        let space = &mut *ctx.space;
        let a = request.args;
        match request.number {
            134 => {
                // Multi-threaded ignore must discard per-thread pending across
                // sibling threads; fall back only when that could happen.
                if !ctx.single_threaded && a[1] != 0 {
                    return None;
                }
                let signum = a[0] as u32 as i32;
                let rc = sig.rt_sigaction(space, signum, a[1], a[2], a[3]);
                if rc == 0
                    && a[1] != 0
                    && (1..=64).contains(&signum)
                    && sig.is_ignored(signum as u8)
                {
                    thread_sig.discard_pending(signum as u8);
                }
                asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
                flush_pending_tlb(space);
                Some(rc)
            }
            135 => {
                // `rt_sigprocmask` only mutates the calling thread's own signal
                // mask, so it is safe in-trap even in multi-threaded processes.
                // Fall back only if any signal is pending (unblocking may require
                // immediate delivery).
                if sig.pending_mask() != 0 || thread_sig.pending_mask() != 0 {
                    return None;
                }
                let rc =
                    sig.rt_sigprocmask_for(thread_sig, space, a[0] as u32 as i32, a[1], a[2], a[3]);
                asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
                flush_pending_tlb(space);
                Some(rc)
            }
            _ => None,
        }
    }
}

const BULK_PIPE_MAX_PAGES: usize = 16;

/// Stack-resident page-base cache for direct in-trap mismatched-offset bulk
/// pipe rendezvous. Every entry is keyed by `(proc_idx, incarnation, tlb_tag, va, pages)`
/// so process exit, slot reuse, `munmap`, `mprotect`, `fork` COW, and `brk`
/// shrink automatically invalidate stale translations.
struct BulkPipeCache {
    /// On a protected hit neither array is a writable capability. The
    /// two tags certify equality for this exact pair of private ranges.
    protected: bool,
    // Retry less often when protection fails or is immediately broken.
    // These counters never certify equality or bypass a translation check.
    reuse_streak: u8,
    cooldown: u16,
    delay: u16,
    src_proc: u16,
    src_pages: u8,
    src_incarnation: usize,
    src_tag: u64,
    src_va: usize,
    src_bases: [usize; BULK_PIPE_MAX_PAGES],
    dst_proc: u16,
    dst_pages: u8,
    dst_incarnation: usize,
    dst_tag: u64,
    dst_va: usize,
    dst_bases: [usize; BULK_PIPE_MAX_PAGES + 1],
}

impl BulkPipeCache {
    fn back_off(&mut self) {
        self.protected = false;
        self.src_pages = 0;
        self.dst_pages = 0;
        // A series of successful reuses amortized the protection work.
        // Start the next burst with a short observation window. Only
        // repeated short-lived protections justify exponential backoff.
        if self.reuse_streak >= 8 {
            self.delay = 0;
        }
        self.reuse_streak = 0;
        self.delay = self.delay.saturating_mul(4).clamp(32, 4096);
        self.cooldown = self.delay;
    }

    /// Transfer a whole number of aligned source pages to an unaligned
    /// destination. Both syscall directions use the same translation rules.
    /// The caller has verified distinct processes, the actual waiting peer,
    /// lengths and capacity. Queue and scheduling effects remain with it.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn transfer(
        &mut self,
        family: &mut Family<'_, '_, '_, '_>,
        from: usize,
        src: usize,
        to: usize,
        dst: usize,
        pages: usize,
        active: usize,
    ) -> bool {
        const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
        let off = dst & (PAGE - 1);
        if pages == 0 || pages > BULK_PIPE_MAX_PAGES || off == 0 || !src.is_multiple_of(PAGE) {
            return false;
        }
        let Ok([Some(writer), Some(reader)]) = family.processes.get_disjoint_mut([from, to]) else {
            return false;
        };
        let (Some(source), Some(target)) = (writer.space.as_mut(), reader.space.as_mut()) else {
            return false;
        };
        let src_hit = self.src_proc == from as u16
            && self.src_incarnation == writer.incarnation
            && self.src_tag == source.tlb_tag()
            && self.src_va == src
            && usize::from(self.src_pages) == pages;
        let dst_hit = self.dst_proc == to as u16
            && self.dst_incarnation == reader.incarnation
            && self.dst_tag == target.tlb_tag()
            && self.dst_va == dst
            && usize::from(self.dst_pages) == pages;
        if self.protected {
            if src_hit && dst_hit {
                // Both private byte ranges still have their post-copy
                // protections. No write or remap could preserve both tags.
                self.reuse_streak = self.reuse_streak.saturating_add(1);
                return true;
            }
            // A protected destination is read-only. Never use its old
            // physical bases on a miss, even if only the source changed.
            self.back_off();
        }
        if !src_hit || self.src_pages == 0 {
            // On a partial translation failure no old key can match a
            // mixture of old and new physical addresses.
            self.src_pages = 0;
            for i in 0..pages {
                let Some(base) = source.resolve_private_read_page(src + i * PAGE, PAGE) else {
                    return false;
                };
                self.src_bases[i] = base & !(PAGE - 1);
            }
            self.src_proc = from as u16;
            self.src_incarnation = writer.incarnation;
            self.src_tag = source.tlb_tag();
            self.src_va = src;
            self.src_pages = pages as u8;
        }
        if !dst_hit || self.dst_pages == 0 {
            self.dst_pages = 0;
            let mut cursor = gensokyo::mm::user::UserL0Cursor::new();
            for i in 0..=pages {
                let va = if i == 0 { dst } else { dst - off + i * PAGE };
                let len = if i == 0 {
                    PAGE - off
                } else if i == pages {
                    off
                } else {
                    PAGE
                };
                let Some(base) = cursor.resolve_private_write_page_base(target, va, len) else {
                    if active == to && target.needs_tlb_flush() {
                        flush_pending_tlb(target);
                    }
                    return false;
                };
                self.dst_bases[i] = base;
            }
            if active == to && target.needs_tlb_flush() {
                flush_pending_tlb(target);
            }
            self.dst_proc = to as u16;
            self.dst_incarnation = reader.incarnation;
            self.dst_tag = target.tlb_tag();
            self.dst_va = dst;
            self.dst_pages = pages as u8;
        }
        // SAFETY: single hart with interrupts off. Every source page and
        // both destination fragments were validated. Writable private
        // frames in a distinct address space cannot alias a source frame.
        unsafe {
            gensokyo::mm::phys::copy_pages_offset(
                self.src_bases.as_ptr(),
                self.dst_bases.as_ptr(),
                pages,
                off,
            )
        };
        if self.cooldown != 0 {
            self.cooldown -= 1;
        } else if src_hit && dst_hit {
            // Only protect repeated transfers, after a real completed copy.
            // Failure is harmless: keep the bytes and forget both arrays.
            self.protected = source.protect_private_span(src, pages, false)
                && target.protect_private_span(dst - off, pages + 1, true);
            if self.protected {
                self.src_tag = source.tlb_tag();
                self.dst_tag = target.tlb_tag();
            } else {
                self.back_off();
            }
            invalidate_express_user_pages_global();
            if source.needs_tlb_flush() {
                flush_pending_tlb(source);
            }
            if target.needs_tlb_flush() {
                flush_pending_tlb(target);
            }
        }
        true
    }

    const fn new() -> Self {
        Self {
            protected: false,
            reuse_streak: 0,
            cooldown: 0,
            delay: 0,
            src_proc: u16::MAX,
            src_pages: 0,
            src_incarnation: 0,
            src_tag: u64::MAX,
            src_va: usize::MAX,
            src_bases: [0; BULK_PIPE_MAX_PAGES],
            dst_proc: u16::MAX,
            dst_pages: 0,
            dst_incarnation: 0,
            dst_tag: u64::MAX,
            dst_va: usize::MAX,
            dst_bases: [0; BULK_PIPE_MAX_PAGES + 1],
        }
    }
}

static FAMILY_RUN_GEN: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);

#[derive(Clone, Copy)]
struct PipeWriteCacheEntry {
    family_gen: u64,
    incarnation: usize,
    fd_gen: u64,
    w_fd: usize,
    w_desc: *mut gensokyo::fd::Description<crate::file::Target>,
    tid_idx: u16,
    proc_idx: u16,
}

impl PipeWriteCacheEntry {
    const EMPTY: Self = Self {
        family_gen: 0,
        incarnation: 0,
        fd_gen: 0,
        w_fd: crate::user::EXPRESS_INVALID_FD,
        w_desc: core::ptr::null_mut(),
        tid_idx: u16::MAX,
        proc_idx: u16::MAX,
    };
}

struct PipeWriteCacheCell(core::cell::UnsafeCell<[PipeWriteCacheEntry; 128]>);
// SAFETY: accessed exclusively on the sole hart with SIE=0 / CRMD.IE=0.
unsafe impl Sync for PipeWriteCacheCell {}

static PIPE_WRITE_CACHE: PipeWriteCacheCell = PipeWriteCacheCell(core::cell::UnsafeCell::new(
    [PipeWriteCacheEntry::EMPTY; 128],
));

struct DirectSwitchState {
    family: *mut Family<'static, 'static, 'static, 'static>,
    family_gen: u64,
    id_cache: *mut [Option<(u32, u32, gensokyo::task::ProcessIdentity)>; 128],
    pipe_read_cache: *mut [(u16, u64, usize, usize); 128],
    bulk_pipe_cache: *mut BulkPipeCache,
    /// Pending ready peer `(peer_thread_idx, pipe_shared_id, peer_fd, peer_is_writer)`
    /// left runnable after a direct in-trap bulk pipe rendezvous so the active
    /// endpoint's immediate follow-up blocking I/O hands straight back to it.
    bulk_ready_peer: Option<(usize, usize, i32, bool)>,
    current_idx: usize,
    cursor: usize,
    direct_io_handoffs: usize,
    handoff_limit: usize,
    futex_handoffs: usize,
    futex_handoff_limit: usize,
    quantum_limit: usize,
    min_timer_deadline: Option<u64>,
    #[cfg(feature = "disk-suite")]
    slice_deadline: Option<u64>,
    #[cfg(feature = "disk-suite")]
    slice_quantum: Option<u64>,
    last_futex_woke: Option<usize>,
    ready_delta: isize,
    allow_pipe_switch: bool,
    allow_futex_switch: bool,
    allow_thread_ops: bool,
}

struct DirectSwitchCell(core::cell::UnsafeCell<*mut DirectSwitchState>);
unsafe impl Sync for DirectSwitchCell {}

static DIRECT_SWITCH_CTX: DirectSwitchCell =
    DirectSwitchCell(core::cell::UnsafeCell::new(core::ptr::null_mut()));

struct DirectSwitchGuard;

impl DirectSwitchGuard {
    /// # Safety
    /// `state` and all pointers stored inside it must stay live and exclusively
    /// owned by the suspended `run_family` frame until this guard is dropped.
    #[inline]
    unsafe fn arm(state: *mut DirectSwitchState) -> Self {
        unsafe { *DIRECT_SWITCH_CTX.0.get() = state };
        Self
    }
}

impl Drop for DirectSwitchGuard {
    #[inline]
    fn drop(&mut self) {
        unsafe { *DIRECT_SWITCH_CTX.0.get() = core::ptr::null_mut() };
    }
}

/// Out-of-line direct in-trap bulk pipe rendezvous for mismatched-offset
/// large transfers (`lmbench bw_pipe`: 64 KiB `write` at offset 0 into a
/// blocked `read` at offset 128, and the reader's follow-up blocking `read`
/// returning directly to the ready writer). Kept `#[inline(never)]` so the
/// 1..8-byte `lat_ctx`/`lat_pipe` switch path incurs zero extra spills.
///
/// # Safety
/// Sole hart with interrupts disabled inside a user trap while `DirectSwitchGuard`
/// is armed; `fp_source_slot` points to the arch `*_USER_FP_SOURCE` static.
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
#[inline(never)]
unsafe fn try_in_trap_bulk_pipe_switch(
    dctx: &mut DirectSwitchState,
    frame_regs: &mut [usize; 32],
    frame_pc: &mut usize,
    a_req: crate::syscall::FileRequest,
    fp_source_slot: *mut usize,
    park_a_fp: impl FnOnce(),
) -> bool {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    #[cfg(feature = "disk-suite")]
    if (dctx.direct_io_handoffs & 7) == 7 && crate::arch::watchdog::expired().is_some() {
        return false;
    }
    let a_idx = dctx.current_idx;
    let family = unsafe { &mut *dctx.family };
    let a_proc_idx = {
        let Some(at) = family.threads[a_idx].as_ref() else {
            return false;
        };
        if at.context.is_none() {
            return false;
        }
        at.proc_idx
    };
    let cur_gen = crate::arch::paging::current_asid_gen();

    if a_req.number == 63 {
        let a_fd = a_req.args[0] as u32 as i32;
        let a_buf = a_req.args[1];
        let a_cnt = a_req.args[2];
        if a_fd < 0 || a_cnt < gensokyo::pipe::COW_MIN_BYTES || a_buf.checked_add(a_cnt).is_none() {
            return false;
        }
        // Direction R2: Reader A finished its short loop and called blocking
        // `read(63)` on the empty pipe after a W1 rendezvous left Writer B ready.
        if let Some((b_idx, peer_shared_id, b_wr_fd, true)) = dctx.bulk_ready_peer {
            if b_idx == a_idx || b_idx >= family.thread_high {
                return false;
            }
            let b_proc_idx = {
                let Some(bt) = family.threads[b_idx].as_ref() else {
                    return false;
                };
                if bt.proc_idx == a_proc_idx
                    || !matches!(bt.state, State::Ready)
                    || bt.signals.pending_mask() != 0
                    || bt.context.is_none()
                {
                    return false;
                }
                let Some(bp) = family.processes[bt.proc_idx].as_ref() else {
                    return false;
                };
                if bp.stopped_signal.is_some()
                    || bp.signals.pending_mask() != 0
                    || bp.cred_dirty
                    || bp.files.is_none()
                {
                    return false;
                }
                let Some(b_space) = bp.space.as_ref() else {
                    return false;
                };
                if b_space.asid() == 0 || b_space.asid_gen() != cur_gen || b_space.needs_tlb_flush()
                {
                    return false;
                }
                bt.proc_idx
            };
            let a_desc_ptr = {
                let Some(a_files) = family.processes[a_proc_idx]
                    .as_ref()
                    .and_then(|p| p.files.as_ref())
                else {
                    return false;
                };
                let Some(ptr) = (unsafe { a_files.raw_description_ptr(a_fd as usize) }) else {
                    return false;
                };
                let desc = unsafe { &*ptr };
                if (desc.status_flags & 3) == 1 || (desc.status_flags & 0x800) != 0 {
                    return false;
                }
                let crate::file::Target::Pipe(pipe) = &desc.object else {
                    return false;
                };
                if !pipe.is_reader()
                    || pipe.shared_id() != peer_shared_id
                    || pipe.readable_bytes() != 0
                    || !pipe.has_writers()
                {
                    return false;
                }
                ptr
            };
            // Commit: park Reader A with `read_waiter = a_idx`, resume ready Writer B.
            if let crate::file::Target::Pipe(pipe) = unsafe { &(*a_desc_ptr).object } {
                pipe.set_read_waiter(a_idx as u16);
            }
            dctx.bulk_ready_peer = None;
            {
                let at = family.threads[a_idx].as_mut().expect("bulk a thread");
                let a_ctx = at.context.as_mut().expect("bulk a ctx");
                // SAFETY: aligned non-overlapping 32-word register arrays.
                unsafe {
                    gensokyo::mm::phys::copy_regs_256(
                        frame_regs.as_ptr(),
                        a_ctx.registers.as_mut_ptr(),
                    );
                }
                a_ctx.pc = frame_pc.wrapping_add(4);
                at.state = State::FileWaiting(a_req, None);
            }
            family.file_blocks = family.file_blocks.saturating_add(1);
            let (
                b_ctx_ptr,
                b_tid,
                b_altstack_flags,
                b_thread_signals_ptr,
                b_thread_state_ptr,
                b_signal_frames_ptr,
            ) = {
                let bt = family.threads[b_idx].as_mut().expect("bulk b thread");
                let b_ctx = bt.context.as_mut().expect("bulk b ctx");
                // SAFETY: aligned non-overlapping 32-word register arrays.
                unsafe {
                    gensokyo::mm::phys::copy_regs_256(
                        b_ctx.registers.as_ptr(),
                        frame_regs.as_mut_ptr(),
                    );
                }
                *frame_pc = b_ctx.pc;
                (
                    b_ctx as *mut UserContext,
                    bt.tid,
                    bt.altstack_flags,
                    &mut bt.signals as *mut gensokyo::task::signal::ThreadSignals,
                    &mut bt.thread as *mut gensokyo::task::thread::ThreadState,
                    &mut bt.signal_frames as *mut [usize; 4],
                )
            };
            let b_non_ram = if (0..64).contains(&b_wr_fd) {
                1u64 << (b_wr_fd as usize)
            } else {
                0
            };
            unsafe {
                switch_trap_globals_to_peer(
                    family,
                    dctx,
                    b_idx,
                    b_proc_idx,
                    b_ctx_ptr,
                    b_tid,
                    b_altstack_flags,
                    b_thread_signals_ptr,
                    b_thread_state_ptr,
                    b_signal_frames_ptr,
                    usize::MAX,
                    0,
                    b_non_ram,
                    crate::user::EXPRESS_INVALID_FD,
                    fp_source_slot,
                    park_a_fp,
                );
            }
            dctx.ready_delta -= 1;
            return true;
        }
        // Direction R1: Reader A calls blocking `read(63)` on an empty pipe at
        // non-zero page offset while Writer B in a distinct process is blocked
        // in `FileWaiting(write(64))` with a page-aligned bulk buffer (`bw_pipe`
        // steady state after the initial buffered write).
        if dctx.bulk_ready_peer.is_some() {
            return false;
        }
        let a_off = a_buf & (PAGE - 1);
        if a_off == 0 {
            return false;
        }
        let (a_desc_ptr, a_shared_id, a_cap, b_idx) = {
            let Some(ap) = family.processes[a_proc_idx].as_ref() else {
                return false;
            };
            let Some(a_files) = ap.files.as_ref() else {
                return false;
            };
            let Some(ptr) = (unsafe { a_files.raw_description_ptr(a_fd as usize) }) else {
                return false;
            };
            let desc = unsafe { &*ptr };
            if (desc.status_flags & 3) == 1 || (desc.status_flags & 0x800) != 0 {
                return false;
            }
            let crate::file::Target::Pipe(pipe) = &desc.object else {
                return false;
            };
            if !pipe.is_reader() || !pipe.has_writers() || pipe.readable_bytes() != 0 {
                return false;
            }
            let Some(waiter) = pipe
                .peek_write_waiter()
                .or_else(gensokyo::pipe::peek_io_wake_hint)
            else {
                return false;
            };
            (ptr, pipe.shared_id(), pipe.capacity(), waiter)
        };
        if b_idx == a_idx || b_idx >= family.thread_high {
            return false;
        }
        let (b_proc_idx, b_req) = {
            let Some(bt) = family.threads[b_idx].as_ref() else {
                return false;
            };
            if bt.proc_idx == a_proc_idx || bt.signals.pending_mask() != 0 || bt.context.is_none() {
                return false;
            }
            let State::FileWaiting(req, None) = bt.state else {
                return false;
            };
            let b_buf = req.args[1];
            let b_cnt = req.args[2];
            if req.number != 64
                || b_cnt < gensokyo::pipe::COW_MIN_BYTES
                || b_cnt > a_cnt
                || b_cnt > a_cap
                || b_cnt > BULK_PIPE_MAX_PAGES * PAGE
                || (b_cnt & (PAGE - 1)) != 0
                || (b_buf & (PAGE - 1)) != 0
                || b_buf.checked_add(b_cnt).is_none()
            {
                return false;
            }
            let b_fd = req.args[0] as u32 as i32;
            if b_fd < 0 {
                return false;
            }
            let Some(bp) = family.processes[bt.proc_idx].as_ref() else {
                return false;
            };
            if bp.stopped_signal.is_some()
                || bp.signals.pending_mask() != 0
                || bp.cred_dirty
                || bp.files.is_none()
            {
                return false;
            }
            let Some(b_space) = bp.space.as_ref() else {
                return false;
            };
            if b_space.asid() == 0 || b_space.asid_gen() != cur_gen || b_space.needs_tlb_flush() {
                return false;
            }
            let b_files = bp.files.as_ref().expect("b files checked");
            let Some(b_ptr) = (unsafe { b_files.raw_description_ptr(b_fd as usize) }) else {
                return false;
            };
            let b_desc = unsafe { &*b_ptr };
            if (b_desc.status_flags & 3) == 0 || (b_desc.status_flags & 0x800) != 0 {
                return false;
            }
            let crate::file::Target::Pipe(b_pipe) = &b_desc.object else {
                return false;
            };
            if !b_pipe.is_writer() || b_pipe.shared_id() != a_shared_id {
                return false;
            }
            (bt.proc_idx, req)
        };
        let b_buf = b_req.args[1];
        let b_cnt = b_req.args[2];
        let b_fd = b_req.args[0] as u32 as i32;
        let take_pages = b_cnt / PAGE;
        let cache = unsafe { &mut *dctx.bulk_pipe_cache };

        if !cache.transfer(
            family, b_proc_idx, b_buf, a_proc_idx, a_buf, take_pages, a_proc_idx,
        ) {
            return false;
        }

        // Commit: clear waiter, complete Reader A (`Ready`, ret = `b_cnt`),
        // wake Writer B (`Ready`, ret = `b_cnt`), and switch directly into B.
        if let crate::file::Target::Pipe(pipe) = unsafe { &(*a_desc_ptr).object } {
            pipe.clear_write_waiter();
        }
        gensokyo::pipe::clear_io_wake_hint();
        {
            let at = family.threads[a_idx].as_mut().expect("bulk a thread");
            let a_ctx = at.context.as_mut().expect("bulk a ctx");
            // SAFETY: aligned non-overlapping 32-word register arrays.
            unsafe {
                gensokyo::mm::phys::copy_regs_256(
                    frame_regs.as_ptr(),
                    a_ctx.registers.as_mut_ptr(),
                );
            }
            a_ctx.set_return(b_cnt);
            a_ctx.pc = frame_pc.wrapping_add(4);
        }
        let (
            b_ctx_ptr,
            b_tid,
            b_altstack_flags,
            b_thread_signals_ptr,
            b_thread_state_ptr,
            b_signal_frames_ptr,
        ) = {
            let bt = family.threads[b_idx].as_mut().expect("bulk b thread");
            bt.state = State::Ready;
            let b_ctx = bt.context.as_mut().expect("bulk b ctx");
            b_ctx.set_return(b_cnt);
            // SAFETY: aligned non-overlapping 32-word register arrays.
            unsafe {
                gensokyo::mm::phys::copy_regs_256(
                    b_ctx.registers.as_ptr(),
                    frame_regs.as_mut_ptr(),
                );
            }
            *frame_pc = b_ctx.pc;
            (
                b_ctx as *mut UserContext,
                bt.tid,
                bt.altstack_flags,
                &mut bt.signals as *mut gensokyo::task::signal::ThreadSignals,
                &mut bt.thread as *mut gensokyo::task::thread::ThreadState,
                &mut bt.signal_frames as *mut [usize; 4],
            )
        };
        let b_non_ram = if (0..64).contains(&b_fd) {
            1u64 << (b_fd as usize)
        } else {
            0
        };
        unsafe {
            switch_trap_globals_to_peer(
                family,
                dctx,
                b_idx,
                b_proc_idx,
                b_ctx_ptr,
                b_tid,
                b_altstack_flags,
                b_thread_signals_ptr,
                b_thread_state_ptr,
                b_signal_frames_ptr,
                usize::MAX,
                0,
                b_non_ram,
                crate::user::EXPRESS_INVALID_FD,
                fp_source_slot,
                park_a_fp,
            );
        }
        dctx.bulk_ready_peer = Some((a_idx, a_shared_id, a_fd, false));
        dctx.ready_delta += 1;
        return true;
    }

    if a_req.number != 64 {
        return false;
    }
    let a_fd = a_req.args[0] as u32 as i32;
    let a_buf = a_req.args[1];
    let a_cnt = a_req.args[2];
    if a_fd < 0
        || !(gensokyo::pipe::COW_MIN_BYTES..=BULK_PIPE_MAX_PAGES * PAGE).contains(&a_cnt)
        || (a_cnt & (PAGE - 1)) != 0
        || (a_buf & (PAGE - 1)) != 0
        || a_buf.checked_add(a_cnt).is_none()
    {
        return false;
    }
    // Direction W2: Writer A finished its short loop and called blocking
    // `write(64)` on the empty pipe after an R1 rendezvous left Reader B ready.
    if let Some((b_idx, peer_shared_id, b_rd_fd, false)) = dctx.bulk_ready_peer {
        if b_idx == a_idx || b_idx >= family.thread_high {
            return false;
        }
        let b_proc_idx = {
            let Some(bt) = family.threads[b_idx].as_ref() else {
                return false;
            };
            if bt.proc_idx == a_proc_idx
                || !matches!(bt.state, State::Ready)
                || bt.signals.pending_mask() != 0
                || bt.context.is_none()
            {
                return false;
            }
            let Some(bp) = family.processes[bt.proc_idx].as_ref() else {
                return false;
            };
            if bp.stopped_signal.is_some()
                || bp.signals.pending_mask() != 0
                || bp.cred_dirty
                || bp.files.is_none()
            {
                return false;
            }
            let Some(b_space) = bp.space.as_ref() else {
                return false;
            };
            if b_space.asid() == 0 || b_space.asid_gen() != cur_gen || b_space.needs_tlb_flush() {
                return false;
            }
            bt.proc_idx
        };
        let a_desc_ptr = {
            let Some(a_files) = family.processes[a_proc_idx]
                .as_ref()
                .and_then(|p| p.files.as_ref())
            else {
                return false;
            };
            let Some(ptr) = (unsafe { a_files.raw_description_ptr(a_fd as usize) }) else {
                return false;
            };
            let desc = unsafe { &*ptr };
            if (desc.status_flags & 3) == 0 || (desc.status_flags & 0x800) != 0 {
                return false;
            }
            let crate::file::Target::Pipe(pipe) = &desc.object else {
                return false;
            };
            if !pipe.is_writer()
                || pipe.shared_id() != peer_shared_id
                || pipe.readable_bytes() != 0
                || !pipe.has_readers()
                || a_cnt > pipe.capacity()
            {
                return false;
            }
            ptr
        };
        if let crate::file::Target::Pipe(pipe) = unsafe { &(*a_desc_ptr).object } {
            pipe.set_write_waiter(a_idx as u16);
        }
        dctx.bulk_ready_peer = None;
        {
            let at = family.threads[a_idx].as_mut().expect("bulk a thread");
            let a_ctx = at.context.as_mut().expect("bulk a ctx");
            // SAFETY: aligned non-overlapping 32-word register arrays.
            unsafe {
                gensokyo::mm::phys::copy_regs_256(
                    frame_regs.as_ptr(),
                    a_ctx.registers.as_mut_ptr(),
                );
            }
            a_ctx.pc = frame_pc.wrapping_add(4);
            at.state = State::FileWaiting(a_req, None);
        }
        family.file_blocks = family.file_blocks.saturating_add(1);
        let (
            b_ctx_ptr,
            b_tid,
            b_altstack_flags,
            b_thread_signals_ptr,
            b_thread_state_ptr,
            b_signal_frames_ptr,
        ) = {
            let bt = family.threads[b_idx].as_mut().expect("bulk b thread");
            let b_ctx = bt.context.as_mut().expect("bulk b ctx");
            // SAFETY: aligned non-overlapping 32-word register arrays.
            unsafe {
                gensokyo::mm::phys::copy_regs_256(
                    b_ctx.registers.as_ptr(),
                    frame_regs.as_mut_ptr(),
                );
            }
            *frame_pc = b_ctx.pc;
            (
                b_ctx as *mut UserContext,
                bt.tid,
                bt.altstack_flags,
                &mut bt.signals as *mut gensokyo::task::signal::ThreadSignals,
                &mut bt.thread as *mut gensokyo::task::thread::ThreadState,
                &mut bt.signal_frames as *mut [usize; 4],
            )
        };
        let b_non_ram = if (0..64).contains(&b_rd_fd) {
            1u64 << (b_rd_fd as usize)
        } else {
            0
        };
        unsafe {
            switch_trap_globals_to_peer(
                family,
                dctx,
                b_idx,
                b_proc_idx,
                b_ctx_ptr,
                b_tid,
                b_altstack_flags,
                b_thread_signals_ptr,
                b_thread_state_ptr,
                b_signal_frames_ptr,
                usize::MAX,
                0,
                b_non_ram,
                crate::user::EXPRESS_INVALID_FD,
                fp_source_slot,
                park_a_fp,
            );
        }
        dctx.ready_delta -= 1;
        return true;
    }

    // Direction W1: Writer A calls blocking `write(64)` with page-aligned
    // `a_cnt` in `[16 KiB, 64 KiB]` into an empty pipe while Reader B in a
    // distinct process is blocked in `FileWaiting(read(63))` at a non-zero
    // page offset (`b_cnt >= a_cnt`).
    if dctx.bulk_ready_peer.is_some() {
        return false;
    }
    let (a_desc_ptr, a_shared_id, b_idx) = {
        let Some(ap) = family.processes[a_proc_idx].as_ref() else {
            return false;
        };
        let Some(a_files) = ap.files.as_ref() else {
            return false;
        };
        let Some(ptr) = (unsafe { a_files.raw_description_ptr(a_fd as usize) }) else {
            return false;
        };
        let desc = unsafe { &*ptr };
        if (desc.status_flags & 3) == 0 || (desc.status_flags & 0x800) != 0 {
            return false;
        }
        let crate::file::Target::Pipe(pipe) = &desc.object else {
            return false;
        };
        if !pipe.is_writer()
            || !pipe.has_readers()
            || pipe.readable_bytes() != 0
            || a_cnt > pipe.capacity()
        {
            return false;
        }
        let Some(waiter) = pipe.peek_read_waiter() else {
            return false;
        };
        (ptr, pipe.shared_id(), waiter)
    };
    if b_idx == a_idx || b_idx >= family.thread_high {
        return false;
    }
    let (b_proc_idx, b_req) = {
        let Some(bt) = family.threads[b_idx].as_ref() else {
            return false;
        };
        if bt.proc_idx == a_proc_idx || bt.signals.pending_mask() != 0 || bt.context.is_none() {
            return false;
        }
        let State::FileWaiting(req, None) = bt.state else {
            return false;
        };
        if req.number != 63 || req.args[2] < a_cnt {
            return false;
        }
        let b_buf = req.args[1];
        if b_buf.is_multiple_of(PAGE) || b_buf.checked_add(a_cnt).is_none() {
            return false;
        }
        let b_fd = req.args[0] as u32 as i32;
        if b_fd < 0 {
            return false;
        }
        let Some(bp) = family.processes[bt.proc_idx].as_ref() else {
            return false;
        };
        if bp.stopped_signal.is_some()
            || bp.signals.pending_mask() != 0
            || bp.cred_dirty
            || bp.files.is_none()
        {
            return false;
        }
        let Some(b_space) = bp.space.as_ref() else {
            return false;
        };
        if b_space.asid() == 0 || b_space.asid_gen() != cur_gen || b_space.needs_tlb_flush() {
            return false;
        }
        let b_files = bp.files.as_ref().expect("b files checked");
        let Some(b_ptr) = (unsafe { b_files.raw_description_ptr(b_fd as usize) }) else {
            return false;
        };
        let b_desc = unsafe { &*b_ptr };
        if (b_desc.status_flags & 3) == 1 || (b_desc.status_flags & 0x800) != 0 {
            return false;
        }
        let crate::file::Target::Pipe(b_pipe) = &b_desc.object else {
            return false;
        };
        if !b_pipe.is_reader() || b_pipe.shared_id() != a_shared_id {
            return false;
        }
        (bt.proc_idx, req)
    };
    let take_pages = a_cnt / PAGE;
    let b_buf = b_req.args[1];
    let b_fd = b_req.args[0] as u32 as i32;
    let cache = unsafe { &mut *dctx.bulk_pipe_cache };

    if !cache.transfer(
        family, a_proc_idx, a_buf, b_proc_idx, b_buf, take_pages, a_proc_idx,
    ) {
        return false;
    }

    // Commit point: clear waiter, complete A's write (`Ready`, ret = `a_cnt`),
    // wake B (`Ready`, ret = `a_cnt`), and switch directly into B.
    if let crate::file::Target::Pipe(pipe) = unsafe { &(*a_desc_ptr).object } {
        pipe.clear_read_waiter();
    }
    gensokyo::pipe::clear_io_wake_hint();
    {
        let at = family.threads[a_idx].as_mut().expect("bulk a thread");
        let a_ctx = at.context.as_mut().expect("bulk a ctx");
        // SAFETY: aligned non-overlapping 32-word register arrays.
        unsafe {
            gensokyo::mm::phys::copy_regs_256(frame_regs.as_ptr(), a_ctx.registers.as_mut_ptr());
        }
        a_ctx.set_return(a_cnt);
        a_ctx.pc = frame_pc.wrapping_add(4);
    }
    let (
        b_ctx_ptr,
        b_tid,
        b_altstack_flags,
        b_thread_signals_ptr,
        b_thread_state_ptr,
        b_signal_frames_ptr,
    ) = {
        let bt = family.threads[b_idx].as_mut().expect("bulk b thread");
        bt.state = State::Ready;
        let b_ctx = bt.context.as_mut().expect("bulk b ctx");
        b_ctx.set_return(a_cnt);
        // SAFETY: aligned non-overlapping 32-word register arrays.
        unsafe {
            gensokyo::mm::phys::copy_regs_256(b_ctx.registers.as_ptr(), frame_regs.as_mut_ptr());
        }
        *frame_pc = b_ctx.pc;
        (
            b_ctx as *mut UserContext,
            bt.tid,
            bt.altstack_flags,
            &mut bt.signals as *mut gensokyo::task::signal::ThreadSignals,
            &mut bt.thread as *mut gensokyo::task::thread::ThreadState,
            &mut bt.signal_frames as *mut [usize; 4],
        )
    };
    let b_non_ram = if (0..64).contains(&b_fd) {
        1u64 << (b_fd as usize)
    } else {
        0
    };
    unsafe {
        switch_trap_globals_to_peer(
            family,
            dctx,
            b_idx,
            b_proc_idx,
            b_ctx_ptr,
            b_tid,
            b_altstack_flags,
            b_thread_signals_ptr,
            b_thread_state_ptr,
            b_signal_frames_ptr,
            usize::MAX,
            0,
            b_non_ram,
            crate::user::EXPRESS_INVALID_FD,
            fp_source_slot,
            park_a_fp,
        );
    }
    dctx.bulk_ready_peer = Some((a_idx, a_shared_id, a_fd, true));
    dctx.ready_delta += 1;
    true
}

/// Shared hardware root/ASID and trap-global switch sequence used by both
/// small-token and bulk in-trap pipe switches.
///
/// # Safety
/// Sole hart with interrupts disabled inside a user trap while `DirectSwitchGuard`
/// and `FastFileGuard` are armed; all peer pointers must belong to `family`.
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn switch_trap_globals_to_peer(
    family: &mut Family<'static, 'static, 'static, 'static>,
    dctx: &mut DirectSwitchState,
    b_idx: usize,
    b_proc_idx: usize,
    b_ctx_ptr: *mut UserContext,
    b_tid: ProcessId,
    b_altstack_flags: i32,
    b_thread_signals_ptr: *mut gensokyo::task::signal::ThreadSignals,
    b_thread_state_ptr: *mut gensokyo::task::thread::ThreadState,
    b_signal_frames_ptr: *mut [usize; 4],
    seed_va_page: usize,
    seed_pa_rw: usize,
    b_non_ram_fd_mask: u64,
    b_pipe_r_fd: usize,
    fp_source_slot: *mut usize,
    park_a_fp: impl FnOnce(),
) {
    let (
        b_roots,
        b_asid,
        b_space_ptr,
        b_files_ptr,
        b_signals_ptr,
        b_tgid,
        b_single_threaded,
        b_nofile,
        b_fsize_limit,
        b_incarnation,
        b_fd_gen,
    ) = {
        let bp = family.processes[b_proc_idx].as_mut().expect("b proc");
        let b_space = bp.space.as_mut().expect("b space");
        let b_roots = b_space.roots();
        let b_asid = b_space.asid();
        let b_space_ptr = b_space as *mut UserAddressSpace<'_, '_>;
        let b_files = bp.files.as_mut().expect("b files");
        let b_fsize_limit = b_files.fsize_limit();
        let b_fd_gen = b_files.fd_gen();
        let b_files_ptr = b_files as *mut crate::file::Files<'_>;
        (
            b_roots,
            b_asid,
            b_space_ptr,
            b_files_ptr,
            &mut bp.signals as *mut gensokyo::task::signal::SignalState,
            bp.tgid,
            bp.live_threads == 1,
            bp.nofile.soft(),
            b_fsize_limit,
            bp.incarnation,
            b_fd_gen,
        )
    };
    let id_cache = unsafe { &mut *dctx.id_cache };
    let id_slot = &mut id_cache[b_proc_idx & 127];
    let base_identity = match *id_slot {
        Some((gen, pid, id)) if gen == family.identity_gen && pid == b_tgid.get() => id,
        _ => {
            let id = *family
                .table
                .lookup(b_tgid)
                .expect("reserved switched identity");
            *id_slot = Some((family.identity_gen, b_tgid.get(), id));
            id
        }
    };
    let identity = base_identity.with_tid(b_tid);
    let b_ppid = identity.parent().map_or(0, ProcessId::get);
    gensokyo::task::current::publish(identity);

    park_a_fp();
    unsafe {
        family.active_roots.switch_in_trap(b_roots, b_asid);
        crate::user::set_active_user_space(b_space_ptr);
        crate::user::set_active_context_dst(b_ctx_ptr);
        fp_source_slot.write_volatile(b_ctx_ptr as usize);
        let ctx = &mut *FAST_FILE_CTX.0.get();
        ctx.files = b_files_ptr.cast();
        ctx.space = b_space_ptr.cast();
        ctx.signals = b_signals_ptr;
        ctx.thread_signals = b_thread_signals_ptr;
        ctx.thread_state = b_thread_state_ptr;
        ctx.signal_frames = b_signal_frames_ptr;
        ctx.current_tgid = b_tgid.get();
        ctx.current_tid = b_tid.get();
        ctx.current_thread_idx = b_idx as u16;
        ctx.express_pre_wait = false;
        ctx.altstack_flags = b_altstack_flags;
        ctx.single_threaded = b_single_threaded;
        ctx.nofile = b_nofile;
        ctx.fs_leaf_ok = false;
        ctx.create_write_hint = false;
        ctx.pre_wait = None;
        let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
        if ctx.non_pipe_caches_dirty {
            if asm.cached_fd != crate::user::EXPRESS_INVALID_FD {
                ctx.cached_desc = core::ptr::null_mut();
                ctx.cached_ram_node = core::ptr::null();
                asm.cached_fd = crate::user::EXPRESS_INVALID_FD;
                asm.desc_offset_ptr = core::ptr::null_mut();
                asm.file_ptrs = core::ptr::null();
                asm.file_len_ptr = core::ptr::null_mut();
                asm.file_cap = 0;
                asm.file_zero_cap = 0;
                asm.cached_flags = 0;
                asm.mtime_synced = 0;
            }
            asm.dz_va_lo = 0;
            asm.dz_va_hi = 0;
            ctx.udp_cache_mask = 0;
            ctx.cached_sock_fd = crate::user::EXPRESS_INVALID_FD;
            ctx.cached_sock_desc = core::ptr::null_mut();
            ctx.extra_valid_mask = 0;
            ctx.cached_space_tlb_tag = 0;
            ctx.cache.reset();
            if ctx.sig_cache.is_dirty() {
                ctx.sig_cache.reset();
            }
            asm.user2_va_page = usize::MAX;
            asm.user2_pa_rw = 0;
            asm.iov_va_page = usize::MAX;
            asm.iov_pa = 0;
            asm.clock_va_page = usize::MAX;
            asm.clock_pa_rw = 0;
            asm.null_write_fd_mask = 0;
            asm.zero_read_fd_mask = 0;
            asm.proc_sig_pending_ptr = core::ptr::null();
            asm.thread_sig_pending_ptr = core::ptr::null();
            asm.thread_sig_mask_ptr = core::ptr::null_mut();
            asm.sig_actions_ptr = core::ptr::null_mut();
            asm.stat_valid = 0;
            ctx.non_pipe_caches_dirty = false;
        }
        asm.user_va_page = seed_va_page;
        asm.user_pa_rw = seed_pa_rw;
        if (*b_space_ptr).needs_tlb_flush() {
            flush_pending_tlb(&mut *b_space_ptr);
        }
        asm.non_ram_fd_mask = b_non_ram_fd_mask;
        asm.pipe_r_fd = b_pipe_r_fd;
        // Re-arm peer's cached 1..=8B pipe write target only for small-pipe
        // handoffs (`b_pipe_r_fd != EXPRESS_INVALID_FD`), skipping the lookup
        // completely on socket (`netperf tcp_rr`/`udp_rr`) and bulk-pipe switches.
        if b_pipe_r_fd != crate::user::EXPRESS_INVALID_FD {
            let pw = &(*PIPE_WRITE_CACHE.0.get())[b_idx & 127];
            if pw.tid_idx == b_idx as u16
                && pw.proc_idx == b_proc_idx as u16
                && pw.family_gen == dctx.family_gen
                && pw.incarnation == b_incarnation
                && pw.fd_gen == b_fd_gen
            {
                let w_desc = &*pw.w_desc;
                if (w_desc.status_flags & 3) != 0 {
                    if let crate::file::Target::Pipe(pipe) = &w_desc.object {
                        if let Some(ptrs) = pipe.small_write_ptrs() {
                            asm.pipe_w_fd = pw.w_fd;
                            asm.pipe_w_buf = ptrs.buf;
                            asm.pipe_w_len_ptr = ptrs.len_ptr;
                            asm.pipe_w_head_ptr = ptrs.head_ptr;
                            asm.pipe_w_cow_ptr = ptrs.cow_ptr;
                            asm.pipe_w_readers_ptr = ptrs.readers_ptr;
                            asm.pipe_w_waiter_ptr = ptrs.waiter_ptr;
                        } else {
                            asm.pipe_w_fd = crate::user::EXPRESS_INVALID_FD;
                        }
                    } else {
                        asm.pipe_w_fd = crate::user::EXPRESS_INVALID_FD;
                    }
                } else {
                    asm.pipe_w_fd = crate::user::EXPRESS_INVALID_FD;
                }
            } else {
                asm.pipe_w_fd = crate::user::EXPRESS_INVALID_FD;
            }
        } else {
            asm.pipe_w_fd = crate::user::EXPRESS_INVALID_FD;
        }
        asm.budget = dctx.quantum_limit;
        asm.fsize_limit = b_fsize_limit;
        asm.cached_pid = b_tgid.get();
        asm.cached_ppid = b_ppid;
        asm.cached_tid = b_tid.get();
    }
    family.resumptions = family.resumptions.saturating_add(1);
    dctx.last_futex_woke = None;
    dctx.current_idx = b_idx;
    dctx.cursor = b_idx + 1;
    dctx.direct_io_handoffs += 1;
}

/// Attempt an in-trap direct context switch from the currently running thread
/// (which just blocked on an empty pipe `read(63)`) to the peer thread woken by
/// its immediately preceding pipe `write`, without unwinding `trap.S` or
/// re-entering `run_family`'s scheduler loop.
///
/// Returns `true` after updating `frame_regs`/`frame_pc`, hardware page-table
/// root/ASID, and all active slice globals so the trap handler can immediately
/// `RESUME` straight into the peer thread. Returns `false` on any edge case so
/// the caller falls back cleanly to the normal `UserEvent::File` unwind path.
///
/// # Safety
/// Sole hart with interrupts disabled inside a user trap while `DirectSwitchGuard`
/// is armed; `fp_source_slot` points to the arch `*_USER_FP_SOURCE` static.
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub unsafe fn try_in_trap_pipe_switch(
    frame_regs: &mut [usize; 32],
    frame_pc: &mut usize,
    a_req: crate::syscall::FileRequest,
    already_pre_wait: bool,
    fp_source_slot: *mut usize,
    park_a_fp: impl FnOnce(),
) -> bool {
    if !matches!(a_req.number, 63 | 64 | 207) {
        return false;
    }
    if a_req.number == 207 && !already_pre_wait {
        return false;
    }
    let state_ptr = unsafe { *DIRECT_SWITCH_CTX.0.get() };
    if state_ptr.is_null() {
        return false;
    }
    let dctx = unsafe { &mut *state_ptr };
    if !dctx.allow_pipe_switch || dctx.direct_io_handoffs >= dctx.handoff_limit {
        return false;
    }
    if let Some(dl) = dctx.min_timer_deadline {
        if crate::arch::time::ticks() >= dl {
            return false;
        }
    }
    if a_req.number == 64
        || (a_req.number == 63
            && !already_pre_wait
            && a_req.args[2] >= gensokyo::pipe::COW_MIN_BYTES)
    {
        return unsafe {
            try_in_trap_bulk_pipe_switch(
                dctx,
                frame_regs,
                frame_pc,
                a_req,
                fp_source_slot,
                park_a_fp,
            )
        };
    }
    if dctx.bulk_ready_peer.is_some() {
        return false;
    }
    #[cfg(feature = "disk-suite")]
    if (dctx.direct_io_handoffs & 63) == 63 && crate::arch::watchdog::expired().is_some() {
        return false;
    }
    let Some(b_idx) = gensokyo::pipe::peek_io_wake_hint() else {
        return false;
    };
    let a_idx = dctx.current_idx;
    let family = unsafe { &mut *dctx.family };
    if b_idx == a_idx || b_idx >= family.thread_high {
        return false;
    }
    let cur_gen = crate::arch::paging::current_asid_gen();
    let (b_proc_idx, b_req) = {
        let Some(bt) = family.threads[b_idx].as_ref() else {
            return false;
        };
        if bt.signals.pending_mask() != 0 {
            return false;
        }
        let State::FileWaiting(req, None) = bt.state else {
            return false;
        };
        if !matches!(req.number, 63 | 207) {
            return false;
        }
        if bt.context.is_none() {
            return false;
        }
        let Some(bp) = family.processes[bt.proc_idx].as_ref() else {
            return false;
        };
        if bp.stopped_signal.is_some() || bp.signals.pending_mask() != 0 || bp.cred_dirty {
            return false;
        }
        let Some(b_space) = bp.space.as_ref() else {
            return false;
        };
        if b_space.asid() == 0
            || b_space.asid_gen() != cur_gen
            || b_space.needs_tlb_flush()
            || bp.files.is_none()
        {
            return false;
        }
        (bt.proc_idx, req)
    };
    let a_proc_idx = {
        let Some(at) = family.threads[a_idx].as_ref() else {
            return false;
        };
        if at.context.is_none() {
            return false;
        }
        at.proc_idx
    };
    // When `read` bypassed `trap_express` directly via `non_ram_fd_mask`,
    // validate that Thread A's fd is an empty blocking pipe with live writers
    // before touching Thread B or mutating hardware state.
    let mut a_pipe_desc: *mut gensokyo::fd::Description<crate::file::Target> =
        core::ptr::null_mut();
    if !already_pre_wait {
        const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
        let a_fd = a_req.args[0] as u32 as i32;
        let a_buf = a_req.args[1];
        let a_cnt = a_req.args[2];
        if a_fd < 0
            || a_cnt == 0
            || a_cnt > PAGE
            || (a_buf & (PAGE - 1)) + a_cnt > PAGE
            || a_buf.checked_add(a_cnt).is_none()
        {
            return false;
        }
        let Some(a_files) = family.processes[a_proc_idx]
            .as_ref()
            .and_then(|p| p.files.as_ref())
        else {
            return false;
        };
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `OpenFiles`.
        let Some(desc_ptr) = (unsafe { a_files.raw_description_ptr(a_fd as usize) }) else {
            return false;
        };
        let desc = unsafe { &*desc_ptr };
        if (desc.status_flags & 3) == 1 || (desc.status_flags & 0x800) != 0 {
            return false;
        }
        let crate::file::Target::Pipe(pipe) = &desc.object else {
            return false;
        };
        if !pipe.is_reader() || pipe.readable_bytes() != 0 || !pipe.has_writers() {
            return false;
        }
        a_pipe_desc = desc_ptr;
    }
    // Complete Thread B's pending pipe read directly via the stack-resident cache
    // before mutating Thread A or hardware state.
    let pipe_cache = unsafe { &mut *dctx.pipe_read_cache };
    let slot = &mut pipe_cache[b_idx & 127];
    let mut entry = if slot.0 == b_idx as u16 {
        (slot.1, slot.2, slot.3)
    } else {
        (u64::MAX, usize::MAX, 0)
    };
    let got = {
        let bp = family.processes[b_proc_idx].as_mut().expect("b proc");
        let b_files = bp.files.as_ref().expect("b files");
        let b_space = bp.space.as_mut().expect("b space");
        match b_files.fast_pipe_handoff_read(b_space, b_req, &mut entry) {
            Some(v) => v,
            None => return false,
        }
    };
    gensokyo::pipe::clear_io_wake_hint();
    *slot = (b_idx as u16, entry.0, entry.1, entry.2);

    // Commit point: register Thread A as pipe waiter (if bypassed express), save
    // Thread A's integer registers + advanced PC (`ecall`/`syscall` + 4), park A.
    if !a_pipe_desc.is_null() {
        if let crate::file::Target::Pipe(pipe) = unsafe { &(*a_pipe_desc).object } {
            pipe.set_read_waiter(a_idx as u16);
        }
    }
    {
        let at = family.threads[a_idx].as_mut().expect("a thread");
        let a_ctx = at.context.as_mut().expect("a ctx");
        // SAFETY: aligned non-overlapping 32-word register arrays.
        unsafe {
            gensokyo::mm::phys::copy_regs_256(frame_regs.as_ptr(), a_ctx.registers.as_mut_ptr());
        }
        a_ctx.pc = frame_pc.wrapping_add(4);
        at.state = State::FileWaiting(a_req, None);
    }
    family.file_blocks = family.file_blocks.saturating_add(1);

    // Wake Thread B and copy its integer registers + return value into the live TrapFrame.
    let (
        b_ctx_ptr,
        b_tid,
        b_altstack_flags,
        b_thread_signals_ptr,
        b_thread_state_ptr,
        b_signal_frames_ptr,
    ) = {
        let bt = family.threads[b_idx].as_mut().expect("b thread");
        bt.state = State::Ready;
        let b_ctx = bt.context.as_mut().expect("b ctx");
        b_ctx.set_return(got as usize);
        // SAFETY: aligned non-overlapping 32-word register arrays.
        unsafe {
            gensokyo::mm::phys::copy_regs_256(b_ctx.registers.as_ptr(), frame_regs.as_mut_ptr());
        }
        *frame_pc = b_ctx.pc;
        (
            b_ctx as *mut UserContext,
            bt.tid,
            bt.altstack_flags,
            &mut bt.signals as *mut gensokyo::task::signal::ThreadSignals,
            &mut bt.thread as *mut gensokyo::task::thread::ThreadState,
            &mut bt.signal_frames as *mut [usize; 4],
        )
    };
    let b_rd_fd = b_req.args[0] as u32 as i32;
    let b_non_ram_fd_mask = if b_req.number == 63 && (0..64).contains(&b_rd_fd) {
        1u64 << (b_rd_fd as usize)
    } else {
        0
    };
    let b_pipe_r_fd = if b_req.number == 63 && b_rd_fd >= 0 {
        b_rd_fd as usize
    } else {
        crate::user::EXPRESS_INVALID_FD
    };
    unsafe {
        switch_trap_globals_to_peer(
            family,
            dctx,
            b_idx,
            b_proc_idx,
            b_ctx_ptr,
            b_tid,
            b_altstack_flags,
            b_thread_signals_ptr,
            b_thread_state_ptr,
            b_signal_frames_ptr,
            entry.1,
            entry.2 | 1,
            b_non_ram_fd_mask,
            b_pipe_r_fd,
            fp_source_slot,
            park_a_fp,
        );
    }
    true
}

/// Attempt an in-trap direct same-process context switch from the currently
/// running thread (blocking on untimed `FUTEX_WAIT_PRIVATE` /
/// `FUTEX_WAIT_BITSET_PRIVATE`) to a ready sibling thread in the SAME process.
///
/// Because both threads share the exact same `UserAddressSpace`, ASID, `Files`,
/// and process `SignalState`, this switch performs zero page-table root switches,
/// zero TLB flushes, and zero `FastFileGuard` teardown/re-arming — preserving
/// warm user-page and fd caches across contended mutex handoffs (`libcbench`
/// `b_malloc_thread_stress` / `b_malloc_thread_local`).
///
/// # Safety
/// Sole hart with interrupts disabled inside a user trap while `DirectSwitchGuard`
/// is armed; `switch_fp` saves outgoing FP (while `USER_FP_SOURCE` points to A),
/// updates `USER_FP_SOURCE` to the incoming `UserContext`, and restores B's FP
/// when B has hot FP state.
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub unsafe fn try_in_trap_futex_switch(
    frame_regs: &mut [usize; 32],
    frame_pc: &mut usize,
    args: [usize; 6],
    switch_fp: impl FnOnce(*const UserContext),
) -> bool {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let state_ptr = unsafe { *DIRECT_SWITCH_CTX.0.get() };
    if state_ptr.is_null() {
        return false;
    }
    let dctx = unsafe { &mut *state_ptr };
    if !dctx.allow_futex_switch || dctx.futex_handoffs >= dctx.futex_handoff_limit {
        return false;
    }
    if let Some(dl) = dctx.min_timer_deadline {
        if crate::arch::time::ticks() >= dl {
            return false;
        }
    }
    let uaddr = args[0];
    let op_raw = args[1] as u32 as i32;
    let val = args[2] as u32;
    let timeout = args[3];
    let val3 = args[5] as u32;
    let private = (op_raw & 0x80) != 0;
    if timeout != 0 || (uaddr & 3) != 0 || (uaddr & (PAGE - 1)) + 4 > PAGE {
        return false;
    }
    let cmd = op_raw & !0x80;
    let bitset = if cmd == 0 {
        u32::MAX
    } else if (cmd == 9 || cmd == (9 | 0x100)) && val3 != 0 {
        val3
    } else {
        return false;
    };
    #[cfg(feature = "disk-suite")]
    if (dctx.futex_handoffs & 31) == 31 {
        if crate::arch::watchdog::expired().is_some() {
            return false;
        }
        if let Some(dl) = dctx.slice_deadline {
            if crate::arch::time::ticks() >= dl {
                return false;
            }
        }
    }
    let ctx = unsafe { &mut *FAST_FILE_CTX.0.get() };
    let asm = unsafe { &mut *crate::user::EXPRESS_ASM_CTX.0.get() };
    if ctx.space.is_null() || asm.budget == 0 {
        return false;
    }
    let space = unsafe { &*ctx.space };
    let family = unsafe { &mut *dctx.family };
    if !private && (family.ever_shared_futex || space.has_any_shared_pages()) {
        return false;
    }
    let Some(ptr) = (match lookup_cached_read_page(ctx, asm, uaddr) {
        Some(p) => Some(p),
        None => unsafe { resolve_express_read_slow(ctx, asm, space, uaddr, 4) },
    }) else {
        return false;
    };
    // SAFETY: `ptr` is validated 4-byte-aligned readable user RAM.
    let cur = unsafe { core::ptr::read_unaligned(ptr as *const u32) };
    if cur != val {
        #[cfg(target_arch = "riscv64")]
        const ARG0_REG: usize = 10;
        #[cfg(target_arch = "loongarch64")]
        const ARG0_REG: usize = 4;
        frame_regs[ARG0_REG] = (-11isize) as usize;
        *frame_pc = frame_pc.wrapping_add(4);
        asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
        return true;
    }
    let a_idx = dctx.current_idx;
    let a_proc_idx = {
        let Some(at) = family.threads[a_idx].as_ref() else {
            return false;
        };
        if at.context.is_none() {
            return false;
        }
        at.proc_idx
    };
    let (pid, incarnation, image) = {
        let Some(proc) = family.processes[a_proc_idx].as_ref() else {
            return false;
        };
        if proc.stopped_signal.is_some() || proc.signals.pending_mask() != 0 || proc.cred_dirty {
            return false;
        }
        (proc.tgid, proc.incarnation, proc.futex_image)
    };
    let bound = family.thread_high;
    if bound <= 1 {
        return false;
    }
    let b_idx = dctx
        .last_futex_woke
        .take()
        .filter(|&cand| {
            cand != a_idx
                && cand < bound
                && family.threads[cand].as_ref().is_some_and(|t| {
                    t.proc_idx == a_proc_idx
                        && matches!(t.state, State::Ready)
                        && t.context.is_some()
                        && t.signals.pending_mask() == 0
                })
        })
        .or_else(|| {
            let start = dctx.cursor % bound;
            (0..bound).find_map(|off| {
                let cand = (start + off) % bound;
                (cand != a_idx
                    && family.threads[cand].as_ref().is_some_and(|t| {
                        t.proc_idx == a_proc_idx
                            && matches!(t.state, State::Ready)
                            && t.context.is_some()
                            && t.signals.pending_mask() == 0
                    }))
                .then_some(cand)
            })
        });
    let Some(b_idx) = b_idx else {
        return false;
    };

    // Commit point: save Thread A's integer registers + advanced PC and park A.
    let key = FutexKey::Private {
        pid,
        incarnation,
        image,
        address: uaddr,
        private_flag: private,
    };
    let seq = family.futex_seq;
    family.futex_seq = seq.wrapping_add(1);
    {
        let at = family.threads[a_idx].as_mut().expect("a futex thread");
        let a_ctx = at.context.as_mut().expect("a futex ctx");
        // SAFETY: aligned non-overlapping 32-word register arrays.
        unsafe {
            gensokyo::mm::phys::copy_regs_256(frame_regs.as_ptr(), a_ctx.registers.as_mut_ptr());
        }
        a_ctx.pc = frame_pc.wrapping_add(4);
        at.state = State::FutexWaiting {
            key,
            lease: None,
            bitset,
            deadline: None,
            sequence: seq,
        };
    }
    family.futex_waiter_count += 1;
    family.futex_waiter_bloom |= Family::futex_bloom_mask(&key);

    // Load sibling Thread B's integer registers & PC into the live TrapFrame.
    let (
        b_ctx_ptr,
        b_tid,
        b_altstack_flags,
        b_thread_signals_ptr,
        b_thread_state_ptr,
        b_signal_frames_ptr,
    ) = {
        let bt = family.threads[b_idx].as_mut().expect("b futex thread");
        bt.started = true;
        let b_ctx = bt.context.as_mut().expect("b futex ctx");
        // SAFETY: aligned non-overlapping 32-word register arrays.
        unsafe {
            gensokyo::mm::phys::copy_regs_256(b_ctx.registers.as_ptr(), frame_regs.as_mut_ptr());
        }
        *frame_pc = b_ctx.pc;
        (
            b_ctx as *mut UserContext,
            bt.tid,
            bt.altstack_flags,
            &mut bt.signals as *mut gensokyo::task::signal::ThreadSignals,
            &mut bt.thread as *mut gensokyo::task::thread::ThreadState,
            &mut bt.signal_frames as *mut [usize; 4],
        )
    };
    // Switch hardware FP ownership (save A if dirty, update `USER_FP_SOURCE`,
    // and proactively restore B's FP if hot to avoid lazy-FP traps in glibc).
    switch_fp(b_ctx_ptr);
    // Publish Thread B's TID via the O(1) direct-mapped id_cache.
    let id_cache = unsafe { &mut *dctx.id_cache };
    let id_slot = &mut id_cache[a_proc_idx & 127];
    let base_identity = match *id_slot {
        Some((gen, p, id)) if gen == family.identity_gen && p == pid.get() => id,
        _ => {
            let id = *family
                .table
                .lookup(pid)
                .expect("reserved futex switched identity");
            *id_slot = Some((family.identity_gen, pid.get(), id));
            id
        }
    };
    gensokyo::task::current::publish(base_identity.with_tid(b_tid));

    // Same process: ASID, hardware roots, `files`, `space`, `signals`, user-page
    // caches, and `sig_cache` stay 100% live and warm — update only per-thread fields.
    unsafe {
        crate::user::set_active_context_dst(b_ctx_ptr);
        ctx.thread_signals = b_thread_signals_ptr;
        ctx.thread_state = b_thread_state_ptr;
        ctx.signal_frames = b_signal_frames_ptr;
        ctx.current_tid = b_tid.get();
        ctx.current_thread_idx = b_idx as u16;
        ctx.altstack_flags = b_altstack_flags;
        ctx.futex_waiter_bloom = family.futex_waiter_bloom;
        asm.thread_sig_pending_ptr = (*b_thread_signals_ptr).pending_ptr();
        asm.thread_sig_mask_ptr = (*b_thread_signals_ptr).mask_ptr();
        asm.cached_tid = b_tid.get();
        asm.futex_waiter_bloom = family.futex_waiter_bloom;
        asm.budget = dctx.quantum_limit;
    }
    family.resumptions = family.resumptions.saturating_add(1);
    if dctx.last_futex_woke == Some(a_idx) {
        dctx.last_futex_woke = None;
    }
    dctx.current_idx = b_idx;
    dctx.cursor = b_idx + 1;
    dctx.futex_handoffs += 1;
    dctx.ready_delta -= 1;
    true
}

/// Attempt an in-trap `clone(220)` thread creation (`CLONE_THREAD`) without
/// unwinding to `run_family`, keeping `FastFileGuard`, ASID, hardware roots,
/// and user-page caches live across `pthread_create` (`libcbench`
/// `b_pthread_create*` / `b_pthread_createjoin*`).
///
/// # Safety
/// Sole hart with interrupts disabled inside a user trap while `DirectSwitchGuard`
/// is armed; `save_fp` flushes the running parent's dirty hardware FP registers
/// into its `UserContext` while preserving parent hardware FP liveness.
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
/// Attempt an in-trap `clone3(435)` `CLONE_THREAD` spawn (used by `glibc 2.38`
/// `pthread_create`) without unwinding to `run_family`. Validates the exact
/// same `clone_args` subset as `syscall::clone3_request`; any unusual flags,
/// extensions (`size > 88`), or faults fall back cleanly to `run_family`.
///
/// # Safety
/// Sole hart with interrupts disabled inside a user trap while `DirectSwitchGuard`
/// is armed.
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub unsafe fn try_in_trap_clone3_thread(
    frame_regs: &mut [usize; 32],
    frame_pc: &mut usize,
    args: [usize; 6],
    save_fp: impl FnOnce(),
    set_fp_source: impl FnOnce(*const UserContext),
) -> bool {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let state_ptr = unsafe { *DIRECT_SWITCH_CTX.0.get() };
    if state_ptr.is_null() {
        return false;
    }
    let dctx = unsafe { &mut *state_ptr };
    if !dctx.allow_thread_ops || dctx.futex_handoffs >= dctx.futex_handoff_limit {
        return false;
    }
    if let Some(dl) = dctx.min_timer_deadline {
        if crate::arch::time::ticks() >= dl {
            return false;
        }
    }
    let addr = args[0];
    let size = args[1];
    if !(64..=88).contains(&size) || (addr & (PAGE - 1)) + size > PAGE {
        return false;
    }
    let ctx = unsafe { &mut *FAST_FILE_CTX.0.get() };
    let asm = unsafe { &mut *crate::user::EXPRESS_ASM_CTX.0.get() };
    if ctx.space.is_null() || asm.budget == 0 {
        return false;
    }
    let space = unsafe { &*ctx.space };
    let Some(p) = (match lookup_cached_read_page(ctx, asm, addr) {
        Some(p) => Some(p),
        None => unsafe { resolve_express_read_slow(ctx, asm, space, addr, size) },
    }) else {
        return false;
    };
    let mut bytes = [0u8; 88];
    // SAFETY: `p` is validated readable user RAM of length `size <= 88` inside one page.
    unsafe { core::ptr::copy_nonoverlapping(p, bytes.as_mut_ptr(), size) };
    let field = |index: usize| {
        u64::from_le_bytes(bytes[index * 8..(index + 1) * 8].try_into().unwrap()) as usize
    };
    let flags = field(0);
    let child_tid = field(2);
    let parent_tid = field(3);
    let exit_signal = field(4);
    let stack = field(5);
    let stack_size = field(6);
    let tls = field(7);
    let set_tid = field(8);
    let set_tid_count = field(9);
    if (flags & crate::syscall::REQUIRED_THREAD_FLAGS) != crate::syscall::REQUIRED_THREAD_FLAGS
        || (flags
            & !(crate::syscall::REQUIRED_THREAD_FLAGS | crate::syscall::OPTIONAL_THREAD_FLAGS))
            != 0
        || exit_signal != 0
        || stack == 0
        || stack_size == 0
        || set_tid != 0
        || set_tid_count != 0
    {
        return false;
    }
    let Some(stack_top) = stack.checked_add(stack_size) else {
        return false;
    };
    unsafe {
        in_trap_spawn_thread_commit(
            dctx,
            ctx,
            asm,
            frame_regs,
            frame_pc,
            flags,
            stack_top,
            parent_tid,
            child_tid,
            tls,
            true,
            save_fp,
            set_fp_source,
        )
    }
}

#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub unsafe fn try_in_trap_clone_thread(
    frame_regs: &mut [usize; 32],
    frame_pc: &mut usize,
    args: [usize; 6],
    save_fp: impl FnOnce(),
    set_fp_source: impl FnOnce(*const UserContext),
) -> bool {
    let state_ptr = unsafe { *DIRECT_SWITCH_CTX.0.get() };
    if state_ptr.is_null() {
        return false;
    }
    let dctx = unsafe { &mut *state_ptr };
    if !dctx.allow_thread_ops || dctx.futex_handoffs >= dctx.futex_handoff_limit {
        return false;
    }
    if let Some(dl) = dctx.min_timer_deadline {
        if crate::arch::time::ticks() >= dl {
            return false;
        }
    }
    let flags = args[0];
    let stack = args[1];
    let parent_tid = args[2];
    #[cfg(target_arch = "loongarch64")]
    let (child_tid, tls) = (args[3], args[4]);
    #[cfg(not(target_arch = "loongarch64"))]
    let (tls, child_tid) = (args[3], args[4]);
    if (flags & crate::syscall::REQUIRED_THREAD_FLAGS) != crate::syscall::REQUIRED_THREAD_FLAGS
        || (flags
            & !(crate::syscall::REQUIRED_THREAD_FLAGS
                | crate::syscall::OPTIONAL_THREAD_FLAGS
                | crate::syscall::CLONE_DETACHED))
            != 0
        || stack == 0
    {
        return false;
    }
    let ctx = unsafe { &mut *FAST_FILE_CTX.0.get() };
    let asm = unsafe { &mut *crate::user::EXPRESS_ASM_CTX.0.get() };
    if ctx.space.is_null() || asm.budget == 0 {
        return false;
    }
    // Run the child first for non-CLONE_DETACHED `clone(220)` (`glibc-rv`
    // `pthread_create`), matching `clone3(435)` (`glibc-la`) so `pthread_join`
    // avoids `futex` wait/wake and detached loops reuse one warm stack. Keep
    // parent-first when `CLONE_DETACHED` is set (musl holds `__tl_lock` across
    // `clone`).
    let child_first = (flags & crate::syscall::CLONE_DETACHED) == 0;
    unsafe {
        in_trap_spawn_thread_commit(
            dctx,
            ctx,
            asm,
            frame_regs,
            frame_pc,
            flags,
            stack,
            parent_tid,
            child_tid,
            tls,
            child_first,
            save_fp,
            set_fp_source,
        )
    }
}

#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
#[allow(clippy::too_many_arguments)]
unsafe fn in_trap_spawn_thread_commit(
    dctx: &mut DirectSwitchState,
    ctx: &mut FastFileCtx,
    asm: &mut crate::user::ExpressAsmCtx,
    frame_regs: &mut [usize; 32],
    frame_pc: &mut usize,
    flags: usize,
    stack: usize,
    parent_tid: usize,
    child_tid: usize,
    tls: usize,
    child_first: bool,
    save_fp: impl FnOnce(),
    set_fp_source: impl FnOnce(*const UserContext),
) -> bool {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    #[cfg(target_arch = "riscv64")]
    const ARG0_REG: usize = 10;
    #[cfg(target_arch = "riscv64")]
    const SP_REG: usize = 2;
    #[cfg(target_arch = "riscv64")]
    const TP_REG: usize = 4;
    #[cfg(target_arch = "loongarch64")]
    const ARG0_REG: usize = 4;
    #[cfg(target_arch = "loongarch64")]
    const SP_REG: usize = 3;
    #[cfg(target_arch = "loongarch64")]
    const TP_REG: usize = 2;

    #[cfg(feature = "disk-suite")]
    if (dctx.futex_handoffs & 31) == 31 {
        if crate::arch::watchdog::expired().is_some() {
            return false;
        }
        if let Some(dl) = dctx.slice_deadline {
            if crate::arch::time::ticks() >= dl {
                return false;
            }
        }
    }
    let family = unsafe { &mut *dctx.family };
    let a_idx = dctx.current_idx;
    let (a_proc_idx, caller_mask, caller_sched) = {
        let Some(at) = family.threads[a_idx].as_ref() else {
            return false;
        };
        if at.context.is_none() || at.signals.pending_mask() != 0 {
            return false;
        }
        (
            at.proc_idx,
            at.signals.mask(),
            (at.sched_policy, at.sched_priority),
        )
    };
    let Some(thread_slot) = family.threads.iter().position(Option::is_none) else {
        return false;
    };
    let tgid = {
        let Some(proc) = family.processes[a_proc_idx].as_ref() else {
            return false;
        };
        if proc.stopped_signal.is_some() || proc.signals.pending_mask() != 0 || proc.cred_dirty {
            return false;
        }
        proc.tgid
    };

    // Pre-resolve optional `parent_tid` / `child_tid` write addresses before
    // allocating a TID so faults fall back cleanly to canonical `spawn_thread`.
    let space = unsafe { &mut *ctx.space };
    let tag_before = space.tlb_tag();
    let want_ptid = (flags & crate::syscall::CLONE_PARENT_SETTID) != 0;
    let want_ctid = (flags & crate::syscall::CLONE_CHILD_SETTID) != 0;
    let ptid_dst = if want_ptid {
        if (parent_tid & (PAGE - 1)) + 4 > PAGE {
            return false;
        }
        let Some(p) = (match lookup_cached_write_page(ctx, asm, parent_tid) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_write_slow(ctx, asm, space, parent_tid, 4) },
        }) else {
            if space.tlb_tag() != tag_before || space.needs_tlb_flush() {
                unsafe { invalidate_express_user_pages(ctx, asm) };
                flush_pending_tlb(space);
            }
            return false;
        };
        p
    } else {
        core::ptr::null_mut()
    };
    let ctid_dst = if want_ctid {
        if (child_tid & (PAGE - 1)) + 4 > PAGE {
            if space.tlb_tag() != tag_before || space.needs_tlb_flush() {
                unsafe { invalidate_express_user_pages(ctx, asm) };
                flush_pending_tlb(space);
            }
            return false;
        }
        let Some(p) = (match lookup_cached_write_page(ctx, asm, child_tid) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_write_slow(ctx, asm, space, child_tid, 4) },
        }) else {
            if space.tlb_tag() != tag_before || space.needs_tlb_flush() {
                unsafe { invalidate_express_user_pages(ctx, asm) };
                flush_pending_tlb(space);
            }
            return false;
        };
        p
    } else {
        core::ptr::null_mut()
    };
    if space.tlb_tag() != tag_before || space.needs_tlb_flush() {
        if space.tlb_tag() != tag_before {
            unsafe { invalidate_express_user_pages(ctx, asm) };
        }
        flush_pending_tlb(space);
    }

    let Ok(tid) = family.table.spawn_thread(tgid) else {
        return false;
    };
    // Commit point: write TIDs, snapshot parent FP, and publish child thread.
    let tid_u32 = tid.get();
    if !ctid_dst.is_null() {
        // SAFETY: `ctid_dst` validated private-writable user RAM of length 4.
        unsafe { core::ptr::write_unaligned(ctid_dst as *mut u32, tid_u32) };
    }
    if !ptid_dst.is_null() {
        // SAFETY: `ptid_dst` validated private-writable user RAM of length 4.
        unsafe { core::ptr::write_unaligned(ptid_dst as *mut u32, tid_u32) };
    }
    save_fp();
    let resume_pc = frame_pc.wrapping_add(4);
    let mut child_ctx = UserContext::ZERO;
    if child_first {
        // Park parent into `a_ctx` (returning `tid`) and run the newly spawned
        // child immediately in `frame_regs` so `glibc` `pthread_create` +
        // `pthread_join` / detached loops avoid `futex` wait/wake and recycle
        // one warm thread stack without filling `family.threads`.
        let a_ctx = family.threads[a_idx]
            .as_mut()
            .expect("clone parent")
            .context
            .as_mut()
            .expect("clone parent ctx");
        // SAFETY: aligned non-overlapping 32-word register arrays.
        unsafe {
            gensokyo::mm::phys::copy_regs_256(frame_regs.as_ptr(), a_ctx.registers.as_mut_ptr());
        }
        a_ctx.registers[ARG0_REG] = tid_u32 as usize;
        a_ctx.pc = resume_pc;
        child_ctx.fcsr = a_ctx.fcsr;
        #[cfg(target_arch = "loongarch64")]
        {
            child_ctx.fcc = a_ctx.fcc;
        }
        child_ctx.fp_enabled = a_ctx.fp_enabled;
        if a_ctx.fp_enabled != 0 {
            // SAFETY: aligned non-overlapping 32-word FP register arrays.
            unsafe {
                gensokyo::mm::phys::copy_regs_256(
                    a_ctx.fregisters.as_ptr().cast(),
                    child_ctx.fregisters.as_mut_ptr().cast(),
                );
            }
            #[cfg(target_arch = "riscv64")]
            {
                child_ctx.fp_enabled = 3;
            }
        }
    } else {
        // SAFETY: aligned non-overlapping 32-word register arrays.
        unsafe {
            gensokyo::mm::phys::copy_regs_256(
                frame_regs.as_ptr(),
                child_ctx.registers.as_mut_ptr(),
            );
        }
        child_ctx.pc = resume_pc;
        {
            let a_ctx = family.threads[a_idx]
                .as_ref()
                .expect("clone parent")
                .context
                .as_ref()
                .expect("clone parent ctx");
            child_ctx.fcsr = a_ctx.fcsr;
            #[cfg(target_arch = "loongarch64")]
            {
                child_ctx.fcc = a_ctx.fcc;
            }
            child_ctx.fp_enabled = a_ctx.fp_enabled;
            if a_ctx.fp_enabled != 0 {
                // SAFETY: aligned non-overlapping 32-word FP register arrays.
                unsafe {
                    gensokyo::mm::phys::copy_regs_256(
                        a_ctx.fregisters.as_ptr().cast(),
                        child_ctx.fregisters.as_mut_ptr().cast(),
                    );
                }
                #[cfg(target_arch = "riscv64")]
                {
                    child_ctx.fp_enabled = 3;
                }
            }
        }
        child_ctx.set_return(0);
        child_ctx.set_stack_pointer(stack);
        if (flags & crate::syscall::CLONE_SETTLS) != 0 {
            child_ctx.set_tls(tls);
        }
    }
    let mut thread_state = gensokyo::task::thread::ThreadState::new();
    if (flags & crate::syscall::CLONE_CHILD_CLEARTID) != 0 {
        thread_state.set_tid_address(child_tid);
    }
    family.threads[thread_slot] = Some(Thread {
        tid,
        proc_idx: a_proc_idx,
        context: Some(child_ctx),
        started: true,
        state: State::Ready,
        thread: thread_state,
        signals: gensokyo::task::signal::ThreadSignals::forked(caller_mask),
        signal_frames: [0; 4],
        own_cpu: Default::default(),
        sched_policy: caller_sched.0,
        sched_priority: caller_sched.1,
        altstack_sp: 0,
        altstack_flags: 2,
        altstack_size: 0,
    });
    family.thread_high = family.thread_high.max(thread_slot + 1);
    let proc = family.processes[a_proc_idx]
        .as_mut()
        .expect("live clone proc");
    proc.live_threads += 1;
    *frame_pc = resume_pc;
    ctx.single_threaded = false;
    asm.sig_actions_ptr = core::ptr::null_mut();
    dctx.allow_futex_switch = true;
    dctx.ready_delta += 1;
    dctx.futex_handoffs += 1;
    if child_first {
        frame_regs[ARG0_REG] = 0;
        frame_regs[SP_REG] = stack;
        if (flags & crate::syscall::CLONE_SETTLS) != 0 {
            frame_regs[TP_REG] = tls;
        }
        let (b_ctx_ptr, b_thread_signals_ptr, b_thread_state_ptr, b_signal_frames_ptr) = {
            let bt = family.threads[thread_slot].as_mut().expect("spawned child");
            let b_ctx = bt.context.as_mut().expect("spawned child ctx");
            (
                b_ctx as *mut UserContext,
                &mut bt.signals as *mut gensokyo::task::signal::ThreadSignals,
                &mut bt.thread as *mut gensokyo::task::thread::ThreadState,
                &mut bt.signal_frames as *mut [usize; 4],
            )
        };
        set_fp_source(b_ctx_ptr);
        let id_cache = unsafe { &mut *dctx.id_cache };
        let id_slot = &mut id_cache[a_proc_idx & 127];
        let base_identity = match *id_slot {
            Some((gen, p, id)) if gen == family.identity_gen && p == tgid.get() => id,
            _ => {
                let id = *family
                    .table
                    .lookup(tgid)
                    .expect("reserved clone switched identity");
                *id_slot = Some((family.identity_gen, tgid.get(), id));
                id
            }
        };
        gensokyo::task::current::publish(base_identity.with_tid(tid));
        unsafe {
            crate::user::set_active_context_dst(b_ctx_ptr);
            ctx.thread_signals = b_thread_signals_ptr;
            ctx.thread_state = b_thread_state_ptr;
            ctx.signal_frames = b_signal_frames_ptr;
            ctx.current_tid = tid_u32;
            ctx.current_thread_idx = thread_slot as u16;
            ctx.altstack_flags = 2;
            asm.thread_sig_pending_ptr = (*b_thread_signals_ptr).pending_ptr();
            asm.thread_sig_mask_ptr = (*b_thread_signals_ptr).mask_ptr();
            asm.cached_tid = tid_u32;
            asm.budget = dctx.quantum_limit;
        }
        family.resumptions = family.resumptions.saturating_add(1);
        dctx.current_idx = thread_slot;
        dctx.cursor = a_idx;
    } else {
        frame_regs[ARG0_REG] = tid_u32 as usize;
        asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
    }
    #[cfg(feature = "disk-suite")]
    if dctx.slice_deadline.is_none() {
        if let Some(q) = dctx.slice_quantum {
            let dl = Some(crate::arch::time::ticks().saturating_add(q));
            dctx.slice_deadline = dl;
            crate::arch::watchdog::publish_alarm(dl, None);
        }
    }
    true
}

/// Attempt an in-trap secondary-thread `exit(93)` teardown and direct same-process
/// handoff to a woken joiner or ready sibling thread (`libcbench`
/// `b_pthread_create*` / `b_pthread_createjoin*`).
///
/// Never runs for the last thread in a process (`live_threads == 1`) or when a
/// non-empty robust list requires full walk, falling back cleanly to `run_family`.
///
/// # Safety
/// Sole hart with interrupts disabled inside a user trap while `DirectSwitchGuard`
/// is armed; `discard_fp` MUST NOT dereference the old `USER_FP_SOURCE` (the
/// exiting thread's `UserContext` has just been dropped) and instead installs
/// `next` as the new FP owner.
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub unsafe fn try_in_trap_exit_thread(
    frame_regs: &mut [usize; 32],
    frame_pc: &mut usize,
    discard_fp: impl FnOnce(*const UserContext),
) -> bool {
    const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
    let state_ptr = unsafe { *DIRECT_SWITCH_CTX.0.get() };
    if state_ptr.is_null() {
        return false;
    }
    let dctx = unsafe { &mut *state_ptr };
    if !dctx.allow_thread_ops || dctx.futex_handoffs >= dctx.futex_handoff_limit {
        return false;
    }
    if let Some(dl) = dctx.min_timer_deadline {
        if crate::arch::time::ticks() >= dl {
            return false;
        }
    }
    #[cfg(feature = "disk-suite")]
    if (dctx.futex_handoffs & 31) == 31 {
        if crate::arch::watchdog::expired().is_some() {
            return false;
        }
        if let Some(dl) = dctx.slice_deadline {
            if crate::arch::time::ticks() >= dl {
                return false;
            }
        }
    }
    let ctx = unsafe { &mut *FAST_FILE_CTX.0.get() };
    let asm = unsafe { &mut *crate::user::EXPRESS_ASM_CTX.0.get() };
    if ctx.space.is_null() || asm.budget == 0 {
        return false;
    }
    let family = unsafe { &mut *dctx.family };
    let a_idx = dctx.current_idx;
    let (a_proc_idx, robust_head, clear_tid) = {
        let Some(at) = family.threads[a_idx].as_ref() else {
            return false;
        };
        (at.proc_idx, at.thread.robust_head(), at.thread.clear_tid())
    };
    let (pid, incarnation, image) = {
        let Some(proc) = family.processes[a_proc_idx].as_ref() else {
            return false;
        };
        if proc.live_threads <= 1
            || proc.stopped_signal.is_some()
            || proc.signals.pending_mask() != 0
            || proc.cred_dirty
        {
            return false;
        }
        (proc.tgid, proc.incarnation, proc.futex_image)
    };
    let space = unsafe { &mut *ctx.space };
    let tag_before = space.tlb_tag();
    if robust_head != 0 {
        if (robust_head & (PAGE - 1)) + 24 > PAGE {
            return false;
        }
        let Some(p) = (match lookup_cached_read_page(ctx, asm, robust_head) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_read_slow(ctx, asm, space, robust_head, 24) },
        }) else {
            return false;
        };
        // SAFETY: `p` is validated readable user RAM of length 24.
        let next = unsafe { core::ptr::read_unaligned(p as *const u64) } as usize;
        let pending = unsafe { core::ptr::read_unaligned(p.add(16) as *const u64) };
        if next != robust_head || pending != 0 {
            return false;
        }
    }
    let clear_dst = if clear_tid != 0 {
        if (clear_tid & 3) != 0 || (clear_tid & (PAGE - 1)) + 4 > PAGE {
            return false;
        }
        let Some(p) = (match lookup_cached_write_page(ctx, asm, clear_tid) {
            Some(p) => Some(p),
            None => unsafe { resolve_express_write_slow(ctx, asm, space, clear_tid, 4) },
        }) else {
            if space.tlb_tag() != tag_before || space.needs_tlb_flush() {
                unsafe { invalidate_express_user_pages(ctx, asm) };
                flush_pending_tlb(space);
            }
            return false;
        };
        p
    } else {
        core::ptr::null_mut()
    };
    if space.tlb_tag() != tag_before || space.needs_tlb_flush() {
        if space.tlb_tag() != tag_before {
            unsafe { invalidate_express_user_pages(ctx, asm) };
        }
        flush_pending_tlb(space);
    }

    // Verify BEFORE mutating that a same-process sibling will be runnable
    // (either a joiner waiting on `clear_tid`, or an already-`Ready` sibling).
    let bound = family.thread_high;
    let predicted_woken = if clear_tid != 0 {
        let k_true = FutexKey::Private {
            pid,
            incarnation,
            image,
            address: clear_tid,
            private_flag: true,
        };
        let k_false = FutexKey::Private {
            pid,
            incarnation,
            image,
            address: clear_tid,
            private_flag: false,
        };
        family
            .first_futex_waiter(k_true, Some(k_false), u32::MAX)
            .filter(|&w| {
                w != a_idx
                    && family.threads[w].as_ref().is_some_and(|t| {
                        t.proc_idx == a_proc_idx
                            && t.context.is_some()
                            && t.signals.pending_mask() == 0
                    })
            })
    } else {
        None
    };
    let fallback_ready = if predicted_woken.is_some() {
        None
    } else {
        let start = if bound > 0 { dctx.cursor % bound } else { 0 };
        (0..bound).find_map(|off| {
            let cand = (start + off) % bound;
            (cand != a_idx
                && family.threads[cand].as_ref().is_some_and(|t| {
                    t.proc_idx == a_proc_idx
                        && matches!(t.state, State::Ready)
                        && t.context.is_some()
                        && t.signals.pending_mask() == 0
                }))
            .then_some(cand)
        })
    };
    if predicted_woken.is_none() && fallback_ready.is_none() {
        return false;
    }

    // Commit point: clear child_tid, wake joiner, drop exiting thread, and switch.
    let woken = if !clear_dst.is_null() {
        // SAFETY: `clear_dst` validated 4-byte-aligned private-writable user RAM.
        unsafe { core::ptr::write_unaligned(clear_dst as *mut u32, 0u32) };
        family.wake_futex_address(a_proc_idx, clear_tid)
    } else {
        None
    };
    let dead = family.threads[a_idx].take().expect("exiting thread");
    family.trim_thread_high();
    if dead.tid != pid && family.table.thread_group(dead.tid).is_some() {
        family
            .table
            .exit_thread(dead.tid)
            .expect("owned secondary thread identity");
    }
    let live_after = {
        let proc = family.processes[a_proc_idx]
            .as_mut()
            .expect("exiting thread process");
        proc.live_threads -= 1;
        proc.live_threads
    };
    let b_idx = woken
        .filter(|&w| {
            family.threads[w].as_ref().is_some_and(|t| {
                t.proc_idx == a_proc_idx
                    && matches!(t.state, State::Ready)
                    && t.context.is_some()
                    && t.signals.pending_mask() == 0
            })
        })
        .or(fallback_ready)
        .expect("verified ready sibling on exit");

    let (
        b_ctx_ptr,
        b_tid,
        b_altstack_flags,
        b_thread_signals_ptr,
        b_thread_state_ptr,
        b_signal_frames_ptr,
    ) = {
        let bt = family.threads[b_idx].as_mut().expect("b exit sibling");
        bt.started = true;
        let b_ctx = bt.context.as_mut().expect("b exit sibling ctx");
        // SAFETY: aligned non-overlapping 32-word register arrays.
        unsafe {
            gensokyo::mm::phys::copy_regs_256(b_ctx.registers.as_ptr(), frame_regs.as_mut_ptr());
        }
        *frame_pc = b_ctx.pc;
        (
            b_ctx as *mut UserContext,
            bt.tid,
            bt.altstack_flags,
            &mut bt.signals as *mut gensokyo::task::signal::ThreadSignals,
            &mut bt.thread as *mut gensokyo::task::thread::ThreadState,
            &mut bt.signal_frames as *mut [usize; 4],
        )
    };
    discard_fp(b_ctx_ptr);
    let id_cache = unsafe { &mut *dctx.id_cache };
    let id_slot = &mut id_cache[a_proc_idx & 127];
    let base_identity = match *id_slot {
        Some((gen, p, id)) if gen == family.identity_gen && p == pid.get() => id,
        _ => {
            let id = *family
                .table
                .lookup(pid)
                .expect("reserved exit switched identity");
            *id_slot = Some((family.identity_gen, pid.get(), id));
            id
        }
    };
    gensokyo::task::current::publish(base_identity.with_tid(b_tid));
    unsafe {
        crate::user::set_active_context_dst(b_ctx_ptr);
        ctx.thread_signals = b_thread_signals_ptr;
        ctx.thread_state = b_thread_state_ptr;
        ctx.signal_frames = b_signal_frames_ptr;
        ctx.current_tid = b_tid.get();
        ctx.current_thread_idx = b_idx as u16;
        ctx.altstack_flags = b_altstack_flags;
        ctx.single_threaded = live_after == 1;
        ctx.futex_waiter_bloom = family.futex_waiter_bloom;
        asm.thread_sig_pending_ptr = (*b_thread_signals_ptr).pending_ptr();
        asm.thread_sig_mask_ptr = (*b_thread_signals_ptr).mask_ptr();
        asm.cached_tid = b_tid.get();
        asm.futex_waiter_bloom = family.futex_waiter_bloom;
        asm.budget = dctx.quantum_limit;
    }
    family.resumptions = family.resumptions.saturating_add(1);
    if dctx.last_futex_woke == Some(a_idx) {
        dctx.last_futex_woke = None;
    }
    dctx.current_idx = b_idx;
    dctx.cursor = b_idx + 1;
    dctx.futex_handoffs += 1;
    dctx.allow_futex_switch = live_after > 1;
    if woken.is_none() {
        dctx.ready_delta -= 1;
    }
    true
}

/// Consume the `express_pre_wait` flag recorded by `try_express_io` on a
/// blocking pipe read/write so `handle_user_trap` can immediately emit
/// `UserEvent::File` without running `dispatch_user_syscall`.
#[inline(always)]
pub fn take_express_pre_wait() -> bool {
    // SAFETY: sole hart, SIE=0; `FAST_FILE_CTX` is live during user traps.
    unsafe {
        let ctx = &mut *FAST_FILE_CTX.0.get();
        if ctx.express_pre_wait {
            ctx.express_pre_wait = false;
            ctx.pre_wait = Some(None);
            true
        } else {
            false
        }
    }
}

/// Attempt to service a hot, non-blocking file/socket/pipe I/O syscall inline
/// inside the trap handler. Returns `Some(retval)` to resume user mode directly
/// without unwinding, or `None` to fall back to the full `UserEvent::File` path.
pub fn try_fast_file_syscall(request: crate::syscall::FileRequest) -> Option<i64> {
    // SAFETY: sole hart, SIE=0; pointers are non-null only while `FastFileGuard`
    // is live on `run_family`'s suspended stack frame, and user mode is frozen.
    unsafe {
        let ctx = &mut *FAST_FILE_CTX.0.get();
        let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
        if ctx.express_pre_wait {
            ctx.express_pre_wait = false;
            ctx.pre_wait = Some(None);
            return None;
        }
        ctx.pre_wait = None;
        if ctx.rt_deadline != 0 && crate::arch::time::ticks() >= ctx.rt_deadline {
            return None;
        }
        if ctx.files.is_null() || asm.budget == 0 {
            return None;
        }
        ctx.non_pipe_caches_dirty = true;
        asm.pipe_w_fd = crate::user::EXPRESS_INVALID_FD;
        asm.pipe_r_fd = crate::user::EXPRESS_INVALID_FD;
        let files = &mut *ctx.files;
        let pool = &*ctx.pool;
        let fs = &mut *ctx.fs;
        let space = &mut *ctx.space;
        if matches!(
            request.number,
            23 | 24 | 25 | 35 | 46 | 47 | 56 | 57 | 198 | 199
        ) {
            invalidate_express_fd(ctx, asm);
        } else if matches!(request.number, 64 | 66 | 68 | 70)
            && asm.cached_fd != crate::user::EXPRESS_INVALID_FD
        {
            // Fallback regular-file write (e.g. >8 KiB or O_APPEND) may grow
            // and reallocate `FileData::ptrs`; drop cached RAM pointers while
            // preserving `non_ram_fd_mask`.
            invalidate_express_cached_fd(ctx, asm);
        }
        if asm.dz_va_hi != 0 {
            asm.dz_va_lo = 0;
            asm.dz_va_hi = 0;
        }
        let tag_before = space.tlb_tag();
        let value = files.dispatch_fast_io(
            pool,
            fs,
            space,
            request,
            ctx.nofile,
            ctx.locks_empty,
            ctx.allow_ipc_fast,
            ctx.no_hooks,
            ctx.no_specials,
            &mut ctx.pre_wait,
            &mut ctx.cache,
        )?;
        if space.tlb_tag() != tag_before {
            invalidate_express_user_pages(ctx, asm);
            invalidate_express_cached_fd(ctx, asm);
        }
        if crate::file::take_udp_yield_hint() {
            asm.budget = 0;
        } else {
            let pipe_wake = gensokyo::pipe::peek_pipe_wake_hint().is_some();
            let cost = if ctx.single_waiter {
                if matches!(request.number, 57 | 63..=70) && pipe_wake {
                    32
                } else if matches!(request.number, 206 | 207) {
                    ctx.shared_heavy_cost
                } else if matches!(request.number, 57 | 63..=70) {
                    8
                } else {
                    ctx.shared_heavy_cost
                }
            } else {
                ctx.shared_heavy_cost
            };
            asm.budget = if ctx.single_waiter && pipe_wake {
                asm.budget.saturating_sub(cost).min(63)
            } else {
                asm.budget.saturating_sub(cost)
            };
        }
        flush_pending_tlb(space);
        Some(value)
    }
}

/// Attempt to service non-blocking `mmap(222)` / `munmap(215)` / `mprotect(226)`
/// / `madvise(233)` inline inside the trap handler when shadow tables are not
/// active. Flushes any resulting TLB invalidations before resuming user mode.
pub fn try_fast_memory_syscall(request: crate::syscall::MemoryRequest) -> Option<i64> {
    // SAFETY: sole hart, SIE=0; pointers are non-null only while `FastFileGuard`
    // is live on `run_family`'s suspended stack frame, and user mode is frozen.
    unsafe {
        let ctx = &mut *FAST_FILE_CTX.0.get();
        let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
        if ctx.rt_deadline != 0 && crate::arch::time::ticks() >= ctx.rt_deadline {
            return None;
        }
        if ctx.files.is_null() || ctx.space.is_null() || asm.budget == 0 {
            return None;
        }
        let space = &mut *ctx.space;
        if space.uses_shadow_tables() {
            return None;
        }
        let files = &mut *ctx.files;
        let fs = &mut *ctx.fs;
        let ext4_cache = if !ctx.ext4_cache.is_null() {
            Some(&mut *ctx.ext4_cache)
        } else {
            None
        };
        let tag_before = space.tlb_tag();
        let value = files.memory(fs, ext4_cache, space, request);
        if space.tlb_tag() != tag_before || space.needs_tlb_flush() {
            invalidate_express_user_pages(ctx, asm);
            flush_pending_tlb(space);
        }
        asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
        Some(value)
    }
}

/// Attempt to resolve a COW or demand-zero/lazy-fork page fault inline inside
/// the trap handler without unwinding back to `run_family`.
pub fn try_fast_page_fault(fault: crate::user::UserFault) -> bool {
    // SAFETY: sole hart, SIE=0; `ctx.space` is non-null only while `FastFileGuard`
    // is live on `run_family`'s suspended stack frame, and user mode is frozen.
    unsafe {
        let ctx = &mut *FAST_FILE_CTX.0.get();
        let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
        if ctx.rt_deadline != 0 && crate::arch::time::ticks() >= ctx.rt_deadline {
            return false;
        }
        if ctx.space.is_null() || asm.budget == 0 {
            return false;
        }
        let (read_fault, write_fault, exec_fault, try_cow) = {
            #[cfg(target_arch = "riscv64")]
            {
                (
                    fault.cause == 13,
                    fault.cause == 15,
                    fault.cause == 12,
                    fault.cause == 15,
                )
            }
            #[cfg(target_arch = "loongarch64")]
            {
                // On LoongArch64, `Ecode=2` (PIS) is a hardware `V=0` store
                // fault routed straight to `resolve_demand_fault` (which also
                // breaks COW in 1 trap for lazily-unmapped forked COW pages
                // without adding a redundant lookup on `AnonVma` faults), while
                // `Ecode=4` (PME) is the `V=1, D=0` store protection/COW fault.
                (
                    fault.cause == 1,
                    matches!(fault.cause, 2 | 4),
                    fault.cause == 3,
                    fault.cause == 4,
                )
            }
        };
        let space = &mut *ctx.space;
        let tag_before = space.tlb_tag();
        if matches!(
            space.resolve_access_fault(
                fault.fault_address,
                read_fault,
                write_fault,
                exec_fault,
                try_cow
            ),
            Ok(true)
        ) {
            // A COW break or demand-zero (`AnonVma`/`Reserved`) materialization
            // replaces the frame backing `fault_address` (or a cached
            // `DEMAND_ZERO_PAGE` entry); clear cached user-page translations so
            // express I/O never observes stale frames or stale zero pages.
            asm.dz_va_lo = 0;
            asm.dz_va_hi = 0;
            if space.tlb_tag() != tag_before {
                invalidate_express_user_pages(ctx, asm);
            }
            flush_pending_tlb(space);
            asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
            true
        } else {
            false
        }
    }
}

/// Zero-unwind in-trap `rt_sigreturn(139)` for single-threaded slices when
/// scalar FP state in `ucontext` matches `live_fp`. Restores `regs`, `pc`,
/// and signal mask directly in the trap frame when no newly unblocked pending
/// signal requires scheduler delivery.
#[inline(always)]
pub fn try_fast_sigreturn(
    regs: &mut [usize; 32],
    pc: &mut usize,
    live_fp: &crate::signal_frame::TrapFpRef,
) -> bool {
    #[cfg(target_arch = "riscv64")]
    const SP_REG: usize = 2;
    #[cfg(target_arch = "loongarch64")]
    const SP_REG: usize = 3;
    // SAFETY: sole hart, SIE=0; pointers in `FAST_FILE_CTX` are live while
    // `FastFileGuard` is armed on `run_family`'s suspended stack frame.
    unsafe {
        let ctx = &mut *FAST_FILE_CTX.0.get();
        let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
        if ctx.space.is_null()
            || ctx.signals.is_null()
            || ctx.thread_signals.is_null()
            || ctx.signal_frames.is_null()
            || !ctx.single_threaded
            || asm.budget == 0
        {
            return false;
        }
        let sig = &*ctx.signals;
        let thread_sig = &mut *ctx.thread_signals;
        // If any signal is pending, fall back to `run_family` before mutating
        // `regs` so newly unblocked signals follow canonical scheduler order.
        if (sig.pending_mask() | thread_sig.pending_mask()) != 0 {
            return false;
        }
        let frames = &mut *ctx.signal_frames;
        let sp = regs[SP_REG];
        let top_idx = if frames[1] == 0 {
            if frames[0] != sp {
                return false;
            }
            0usize
        } else {
            let Some((i, _)) = frames.iter().enumerate().rfind(|(_, &base)| base != 0) else {
                return false;
            };
            if frames[i] != sp {
                return false;
            }
            i
        };
        let space = &mut *ctx.space;
        ctx.non_pipe_caches_dirty = true;
        let Some((restored_pc, restored_mask)) =
            crate::signal_frame::restore_in_trap(space, &mut ctx.sig_cache, sp, live_fp, regs)
        else {
            return false;
        };
        frames[top_idx] = 0;
        thread_sig.restore_mask(restored_mask);
        *pc = restored_pc;
        asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
        true
    }
}

/// Zero-unwind in-trap self-`kill(129)` / `tkill(130)` / `tgkill(131)` delivery
/// for single-threaded slices with a caught handler and no other pending signals
/// (covers `glibc`/`musl` `raise()` via `tgkill` in `lmbench lat_sig catch`).
#[inline(always)]
pub fn try_fast_self_signal(
    regs: &mut [usize; 32],
    pc: &mut usize,
    nr: usize,
    a0: usize,
    a1: usize,
    a2: usize,
    fp: Option<&crate::signal_frame::TrapFpRef>,
) -> bool {
    #[cfg(target_arch = "riscv64")]
    const ARG0: usize = 10;
    #[cfg(target_arch = "loongarch64")]
    const ARG0: usize = 4;
    let sig_arg = if nr == 131 { a2 } else { a1 };
    let sig_i32 = sig_arg as u32 as i32;
    if !(0..=64).contains(&sig_i32) || sig_i32 == 9 || sig_i32 == 19 {
        return false;
    }
    // SAFETY: sole hart, SIE=0; pointers in `FAST_FILE_CTX` are live while
    // `FastFileGuard` is armed on `run_family`'s suspended stack frame.
    unsafe {
        let ctx = &mut *FAST_FILE_CTX.0.get();
        let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
        if ctx.space.is_null()
            || ctx.signals.is_null()
            || ctx.thread_signals.is_null()
            || !ctx.single_threaded
            || asm.budget == 0
        {
            return false;
        }
        let target_matches = match nr {
            129 => {
                let pid_i32 = a0 as u32 as i32;
                pid_i32 > 0 && pid_i32 as u32 == ctx.current_tgid
            }
            130 => {
                let tid_i32 = a0 as u32 as i32;
                tid_i32 > 0 && tid_i32 as u32 == ctx.current_tid
            }
            131 => {
                let tgid_i32 = a0 as u32 as i32;
                let tid_i32 = a1 as u32 as i32;
                tgid_i32 > 0
                    && tid_i32 > 0
                    && tgid_i32 as u32 == ctx.current_tgid
                    && tid_i32 as u32 == ctx.current_tid
            }
            _ => false,
        };
        if !target_matches {
            return false;
        }
        let proc_sig = &mut *ctx.signals;
        let thread_sig = &mut *ctx.thread_signals;
        if proc_sig.pending_mask() != 0 || thread_sig.pending_mask() != 0 {
            return false;
        }
        // POSIX `kill(self, 0)`: existence/permission check only, no signal sent.
        if sig_i32 == 0 {
            regs[ARG0] = 0;
            *pc = pc.wrapping_add(4);
            asm.budget = asm.budget.saturating_sub(1);
            return true;
        }
        let Some(fp) = fp else {
            return false;
        };
        let sig_num = sig_i32 as u8;
        if ctx.signal_frames.is_null()
            || (ctx.altstack_flags & 2) == 0
            || thread_sig.is_blocked(sig_num)
        {
            return false;
        }
        let action = proc_sig.action(sig_num);
        if action.handler <= 1 {
            return false;
        }
        let frames = &mut *ctx.signal_frames;
        let Some(slot) = frames.iter_mut().find(|base| **base == 0) else {
            return false;
        };
        let mut next_pc = pc.wrapping_add(4);
        let saved_mask = thread_sig.mask();
        let info = gensokyo::task::signal::SignalInfo::user_kill(sig_num, ctx.current_tgid);
        let space = &mut *ctx.space;
        ctx.non_pipe_caches_dirty = true;
        let tag_before = space.tlb_tag();
        let Some(base) = crate::signal_frame::enter_in_trap(
            space,
            &mut ctx.sig_cache,
            regs,
            &mut next_pc,
            action.handler as usize,
            &info,
            saved_mask,
            fp,
            Some(0),
        ) else {
            return false;
        };
        if space.tlb_tag() != tag_before {
            invalidate_express_user_pages(ctx, asm);
        } else if asm.dz_va_hi != 0 {
            asm.dz_va_lo = 0;
            asm.dz_va_hi = 0;
        }
        if space.needs_tlb_flush() {
            flush_pending_tlb(space);
        }
        *slot = base;
        *pc = next_pc;
        proc_sig.enter_handler_no_pending(thread_sig, sig_num, action);
        asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
        true
    }
}

/// Zero-unwind in-trap `mprotect(addr, len, prot)` for bounded page-aligned
/// ranges (`lmbench lat_sig prot`, `musl` pthread guard/stack `mprotect`).
/// Falls back to `run_family` on unaligned/huge ranges, invalid flags, errors,
/// or pending signals.
pub fn try_fast_mprotect(
    regs: &mut [usize; 32],
    pc: &mut usize,
    addr: usize,
    len: usize,
    prot: usize,
) -> bool {
    use gensokyo::mm::paging::{Permissions, PAGE_SIZE};
    #[cfg(target_arch = "riscv64")]
    const ARG0: usize = 10;
    #[cfg(target_arch = "loongarch64")]
    const ARG0: usize = 4;
    if len == 0
        || (addr & (PAGE_SIZE - 1)) != 0
        || (len & (PAGE_SIZE - 1)) != 0
        || len > 256 * 1024
        || (prot & !7) != 0
    {
        return false;
    }
    let permissions = Permissions {
        read: prot & 1 != 0 || prot & 2 != 0,
        write: prot & 2 != 0,
        execute: prot & 4 != 0,
        user: true,
        device: false,
    };
    // SAFETY: sole hart, SIE=0; pointers in `FAST_FILE_CTX` are live while
    // `FastFileGuard` is armed on `run_family`'s suspended stack frame.
    unsafe {
        let ctx = &mut *FAST_FILE_CTX.0.get();
        let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
        if ctx.space.is_null()
            || ctx.signals.is_null()
            || ctx.thread_signals.is_null()
            || asm.budget == 0
        {
            return false;
        }
        let proc_sig = &*ctx.signals;
        let thread_sig = &*ctx.thread_signals;
        if proc_sig.pending_mask() != 0 || thread_sig.pending_mask() != 0 {
            return false;
        }
        let space = &mut *ctx.space;
        let tag_before = space.tlb_tag();
        if space.protect_region(addr, len, permissions).is_err() {
            return false;
        }
        if space.tlb_tag() != tag_before || space.needs_tlb_flush() {
            invalidate_express_user_pages_range(ctx, asm, addr, addr.saturating_add(len));
            flush_pending_tlb(space);
        }
        if permissions.execute {
            crate::arch::paging::flush_instructions();
        }
        regs[ARG0] = 0;
        *pc = pc.wrapping_add(4);
        asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
        true
    }
}

/// Zero-unwind in-trap caught `SIGSEGV` delivery for single-threaded slices
/// (e.g. `lmbench lat_sig prot`). Falls back to `run_family` for stack growth,
/// `file_eof_fault` (`SIGBUS`), or unmapped restorer.
pub fn try_fast_fault_signal(
    regs: &mut [usize; 32],
    pc: &mut usize,
    fault: crate::user::UserFault,
    fp: &crate::signal_frame::TrapFpRef,
) -> bool {
    #[cfg(target_arch = "riscv64")]
    const SP_REG: usize = 2;
    #[cfg(target_arch = "loongarch64")]
    const SP_REG: usize = 3;
    let sp = regs[SP_REG];
    let stack_candidate = fault.fault_address >= gensokyo::mm::user::STACK_GROW_LOW
        && fault.fault_address < gensokyo::mm::user::USER_VA_END
        && fault.fault_address >= sp.saturating_sub(4096)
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
    if stack_candidate {
        return false;
    }
    // SAFETY: sole hart, SIE=0; pointers in `FAST_FILE_CTX` are live while
    // `FastFileGuard` is armed on `run_family`'s suspended stack frame.
    unsafe {
        let ctx = &mut *FAST_FILE_CTX.0.get();
        let asm = &mut *crate::user::EXPRESS_ASM_CTX.0.get();
        if ctx.space.is_null()
            || ctx.signals.is_null()
            || ctx.thread_signals.is_null()
            || ctx.signal_frames.is_null()
            || !ctx.single_threaded
            || (ctx.altstack_flags & 2) == 0
            || asm.budget == 0
        {
            return false;
        }
        let space = &mut *ctx.space;
        ctx.non_pipe_caches_dirty = true;
        if space.file_eof_fault(fault.fault_address) {
            return false;
        }
        let proc_sig = &mut *ctx.signals;
        let thread_sig = &mut *ctx.thread_signals;
        if proc_sig.pending_mask() != 0
            || thread_sig.pending_mask() != 0
            || thread_sig.is_blocked(SIGSEGV)
        {
            return false;
        }
        let action = proc_sig.action(SIGSEGV);
        if action.handler <= 1 {
            return false;
        }
        let frames = &mut *ctx.signal_frames;
        let Some(slot) = frames.iter_mut().find(|base| **base == 0) else {
            return false;
        };
        let mut next_pc = *pc;
        let saved_mask = thread_sig.mask();
        let info = gensokyo::task::signal::SignalInfo::fault(SIGSEGV, fault.fault_address);
        let tag_before = space.tlb_tag();
        let Some(base) = crate::signal_frame::enter_in_trap(
            space,
            &mut ctx.sig_cache,
            regs,
            &mut next_pc,
            action.handler as usize,
            &info,
            saved_mask,
            fp,
            None,
        ) else {
            return false;
        };
        if space.tlb_tag() != tag_before {
            invalidate_express_user_pages(ctx, asm);
        } else if asm.dz_va_hi != 0 {
            asm.dz_va_lo = 0;
            asm.dz_va_hi = 0;
        }
        flush_pending_tlb(space);
        *slot = base;
        *pc = next_pc;
        proc_sig.enter_handler_for(thread_sig, SIGSEGV, action);
        asm.budget = asm.budget.saturating_sub(ctx.shared_heavy_cost);
        true
    }
}

#[inline]
fn flush_pending_tlb(space: &mut UserAddressSpace<'_, '_>) {
    let asid = space.asid();
    let tlb_dirty = space.take_tlb_dirty();
    let pending_va = space.take_pending_va_flush();
    if tlb_dirty {
        crate::arch::paging::flush_asid(asid);
    } else if let Some((lo, hi)) = pending_va {
        crate::arch::paging::flush_va_range(asid, lo, hi);
    }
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
                    let lck_kib = process
                        .space
                        .as_ref()
                        .map_or(0, |s| (s.locked_pages() as u64) * 4);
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
                        lck_kib,
                        private_dirty_kib,
                        uid: [
                            process.cred.ruid,
                            process.cred.euid,
                            process.cred.suid,
                            process.cred.fsuid,
                        ],
                        gid: [
                            process.cred.rgid,
                            process.cred.egid,
                            process.cred.sgid,
                            process.cred.fsgid,
                        ],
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
        self.zombie_count = self.zombie_count.saturating_sub(1);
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
                State::SignalSuspending { .. } => "sigsuspend",
                State::FileWaiting(..) => "file",
                State::IpcWaiting(..) => "ipc",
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
        // Spawn/fork raise thread_high before publication to the scheduler.
        // Preserve slot indices and global FIFO order across processes.
        self.threads[..self.thread_high]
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

    #[inline(always)]
    fn futex_bloom_mask(key: &FutexKey) -> u64 {
        match key {
            FutexKey::Private { address, .. } => 1u64 << (((*address >> 2) ^ (*address >> 8)) & 63),
            FutexKey::Shared { .. } => u64::MAX,
        }
    }

    fn resume_futex_waiter(&mut self, index: usize) {
        let was_waiting = {
            let thread = self.threads[index].as_mut().expect("live futex waiter");
            let w = matches!(thread.state, State::FutexWaiting { .. });
            thread
                .context
                .as_mut()
                .expect("futex continuation")
                .set_return(0);
            thread.state = State::Ready;
            w
        };
        if was_waiting {
            self.futex_waiter_count = self.futex_waiter_count.saturating_sub(1);
            if self.futex_waiter_count == 0 {
                self.futex_waiter_bloom = 0;
            } else if self.thread_high <= 32 {
                let mut bloom = 0u64;
                for slot in &self.threads[..self.thread_high] {
                    if let Some(t) = slot.as_ref() {
                        if let State::FutexWaiting { key, .. } = &t.state {
                            bloom |= Self::futex_bloom_mask(key);
                        }
                    }
                }
                self.futex_waiter_bloom = bloom;
            }
        }
    }

    fn wake_futex_address(&mut self, proc_idx: usize, address: usize) -> Option<usize> {
        if !address.is_multiple_of(4) {
            return None;
        }
        let process = self.processes[proc_idx].as_ref()?;
        let private_true = FutexKey::Private {
            pid: process.tgid,
            incarnation: process.incarnation,
            image: process.futex_image,
            address,
            private_flag: true,
        };
        let private_false = FutexKey::Private {
            pid: process.tgid,
            incarnation: process.incarnation,
            image: process.futex_image,
            address,
            private_flag: false,
        };
        // Match both `FUTEX_WAIT_PRIVATE` and non-private `FUTEX_WAIT` on
        // anonymous private memory (e.g. musl/glibc `pthread_join` on `ctid`)
        // in one pass without a page-table walk.
        if let Some(index) = self.first_futex_waiter(private_true, Some(private_false), u32::MAX) {
            self.resume_futex_waiter(index);
            return Some(index);
        }
        if !self.ever_shared_futex {
            return None;
        }
        let shared = self
            .futex_target(proc_idx, address, false)
            .ok()
            .map(|target| target.key);
        if let Some(index) = self.first_futex_waiter(private_true, shared, u32::MAX) {
            self.resume_futex_waiter(index);
            return Some(index);
        }
        None
    }

    fn finish_thread_and_wake(&mut self, thread_idx: usize, shared_mm: bool) -> Option<usize> {
        let thread = self.threads[thread_idx].as_mut()?;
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
        let mut first_woken = None;
        for &addr in &wakes[..wake_count] {
            if let Some(idx) = self.wake_futex_address(proc_idx, addr) {
                if first_woken.is_none() {
                    first_woken = Some(idx);
                }
            }
        }
        first_woken
    }

    fn child_signal_interested(&self, parent_idx: usize) -> bool {
        if self.processes[parent_idx]
            .as_ref()
            .is_some_and(|p| p.signals.action(SIGCHLD).handler > 1)
        {
            return true;
        }
        let mut threads = self.threads[..self.thread_high]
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
        let Some(index) = self.processes[..self.proc_high].iter().position(|slot| {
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
        if process.signals.action(SIGCHLD).handler > 1 {
            let _ = process.signals.queue_termination(SIGCHLD, child.get());
        }
        // A child can terminate during signal delivery, after the parent's
        // slot was already scanned. Ready its waiter before another U slice.
        let now = crate::arch::time::ticks();
        for thread in self.threads[..self.thread_high].iter_mut().flatten() {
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
        process.exited_flag.set(true);
        let exiting_pid = process.tgid.get();
        if process.tgid == self.root {
            self.root_end = Some(end);
        }
        let mut status = match end {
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
        if status > 0
            && status < 128
            && gensokyo::task::signal::is_core_dump_signal(status as u8)
            && process
                .extra_limits
                .as_deref()
                .is_some_and(|limits| limits.core.soft > 0)
        {
            status |= 0x80;
        }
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
        self.zombie_count += 1;
        self.wait_event_dirty = true;
        self.locks.release_pid(exiting_pid);
        self.shm
            .detach_all(&mut shm_attaches, child.get() as i32, shm_now_secs());
        // Notification carries a value snapshot and leaves reaping to wait4.
        self.notify_child_exit(child, status, cpu);
        // Walk ancestors to find the nearest live child_subreaper, falling back to supervisor.
        let mut subreaper = None;
        let mut anc = self.table.lookup(child).and_then(|id| id.parent());
        let mut depth = 0usize;
        while let Some(pid) = anc {
            if depth >= MAX_LIVE_PROCESSES {
                break;
            }
            depth += 1;
            if let Some(p) = self.processes[..self.proc_high]
                .iter()
                .flatten()
                .find(|p| p.tgid == pid && p.zombie.is_none())
            {
                if p.child_subreaper {
                    subreaper = Some(pid);
                    break;
                }
            }
            anc = self.table.lookup(pid).and_then(|id| id.parent());
        }
        // Parent exit and PID reaping are distinct transitions.
        self.table.orphan_children_to(child, subreaper);
        self.identity_gen = self.identity_gen.wrapping_add(1);
        if let Some(reaper_pid) = subreaper {
            // Linux prctl(PR_SET_CHILD_SUBREAPER): any already-zombie child
            // reparented to a live subreaper must notify it with SIGCHLD.
            let mut reparented = [(0usize, 0i32); MAX_LIVE_PROCESSES];
            let mut count = 0usize;
            for (idx, slot) in self.processes[..self.proc_high].iter().enumerate() {
                let Some(p) = slot else { continue };
                let Some(z_status) = p.zombie else { continue };
                if self.table.lookup(p.tgid).and_then(|id| id.parent()) == Some(reaper_pid)
                    && count < reparented.len()
                {
                    reparented[count] = (idx, z_status);
                    count += 1;
                }
            }
            for &(idx, z_status) in &reparented[..count] {
                if let Some(p) = self.processes[idx].as_ref() {
                    let z_tgid = p.tgid;
                    let z_cpu = p.usage.own;
                    self.notify_child_exit(z_tgid, z_status, z_cpu);
                }
            }
        }
    }

    fn exit_thread(&mut self, thread_idx: usize, code: i32) -> Option<usize> {
        let proc_idx = self.threads[thread_idx]
            .as_ref()
            .expect("exiting thread")
            .proc_idx;
        let shared_mm = self.processes[proc_idx]
            .as_ref()
            .is_some_and(|p| p.live_threads > 1);
        let woken = self.finish_thread_and_wake(thread_idx, shared_mm);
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
            None
        } else {
            woken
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
        for slot in &mut self.threads[..self.thread_high] {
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
        self.trim_thread_high();
        self.finish_process(proc_idx, end);
    }

    fn service_file(
        &mut self,
        thread_idx: usize,
        pool: &'files gensokyo::fd::OpenFiles<crate::file::Target>,
        filesystem: &mut Option<&mut ReadOnlyProc<'_>>,
        request: crate::syscall::FileRequest,
        is_retry: bool,
    ) {
        let proc_idx = self.threads[thread_idx]
            .as_ref()
            .expect("live file caller")
            .proc_idx;
        // A blocked pipe read already owns its saved continuation. Recheck
        // the fd on each retry: another thread may have closed or reused it.
        // The shared pipe implementation copies before discard, including
        // the EFAULT path. It never needs credentials or a /proc refresh.
        if is_retry && matches!(request.number, 63 | 64) {
            let thread = self.threads[thread_idx].as_mut().expect("live waiter");
            let saved = thread.context.as_mut().expect("saved pipe context");
            let process = self.processes[proc_idx].as_mut().expect("live pipe proc");
            let space = process.space.as_mut().expect("live space");
            space.set_current_sp(saved.stack_pointer());
            if let Some(value) = process
                .files
                .as_ref()
                .expect("live files")
                .retry_pipe_io(space, request)
            {
                saved.set_return(value as usize);
                thread.state = State::Ready;
                return;
            }
        }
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
            let process = self.processes[proc_idx]
                .as_mut()
                .expect("live file process");
            let files = process.files.as_mut().expect("live file state");
            files.set_cred(
                crate::file::FsCred {
                    uid: process.cred.ruid,
                    euid: process.cred.euid,
                    fsuid: process.cred.fsuid,
                    gid: process.cred.rgid,
                    egid: process.cred.egid,
                    fsgid: process.cred.fsgid,
                    cap_sys_resource: (process.cred.cap_effective & (1u64 << 24)) != 0,
                    cap_dac_read_search: (process.cred.cap_effective & (1u64 << 2)) != 0,
                    cap_net_bind_service: (process.cred.cap_effective & (1u64 << 10)) != 0,
                },
                process
                    .extra_limits
                    .as_ref()
                    .map_or(u64::MAX, |l| l.fsize.soft),
            );
            let space = process.space.as_mut().expect("live space");
            if let Some(sp) = thread.context.as_ref().map(|c| c.stack_pointer()) {
                space.set_current_sp(sp);
            }
            if request.number == 63
                && files
                    .signalfd_info(request.args[0] as u32 as usize)
                    .is_some()
            {
                let (mask, nonblock) = files
                    .signalfd_info(request.args[0] as u32 as usize)
                    .expect("signalfd");
                let buf_ptr = request.args[1];
                let count = request.args[2];
                if count < 128 {
                    crate::file::FileOutcome::Return(-22)
                } else if space.check_writable(buf_ptr, 128).is_err() {
                    crate::file::FileOutcome::Return(-14)
                } else {
                    let mut written = 0usize;
                    let mut fault = false;
                    while written + 128 <= count {
                        let Some((sig, sender)) =
                            process.signals.take_signalfd_for(&mut thread.signals, mask)
                        else {
                            break;
                        };
                        let mut info = [0u8; 128];
                        info[0..4].copy_from_slice(&u32::from(sig).to_le_bytes()); // ssi_signo
                        info[12..16].copy_from_slice(&sender.to_le_bytes()); // ssi_pid
                        if space.copy_to_user(buf_ptr + written, &info).is_err() {
                            fault = true;
                            break;
                        }
                        written += 128;
                    }
                    if written > 0 {
                        crate::file::FileOutcome::Return(written as i64)
                    } else if fault {
                        crate::file::FileOutcome::Return(-14)
                    } else if nonblock {
                        crate::file::FileOutcome::Return(-11)
                    } else {
                        crate::file::FileOutcome::Wait(None)
                    }
                }
            } else if request.number == crate::syscall::SYS_READLINKAT {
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
            } else if request.number == 25
                && matches!(
                    request.args[1] as u32 as i32,
                    gensokyo::flock::F_GETLK
                        | gensokyo::flock::F_SETLK
                        | gensokyo::flock::F_SETLKW
                        | gensokyo::flock::F_OFD_GETLK
                        | gensokyo::flock::F_OFD_SETLK
                        | gensokyo::flock::F_OFD_SETLKW
                )
            {
                use gensokyo::flock::{
                    FlockSpec, LockKind, LockOwner, FLOCK_SIZE, F_GETLK, F_OFD_GETLK, F_OFD_SETLK,
                    F_OFD_SETLKW, F_RDLCK, F_SETLKW, F_UNLCK, F_WRLCK,
                };
                let fd = request.args[0] as u32 as i32;
                let cmd = request.args[1] as u32 as i32;
                let arg = request.args[2];
                let is_ofd = matches!(cmd, F_OFD_GETLK | F_OFD_SETLK | F_OFD_SETLKW);
                let is_get = matches!(cmd, F_GETLK | F_OFD_GETLK);
                let is_wait = matches!(cmd, F_SETLKW | F_OFD_SETLKW);
                let res: Result<crate::file::FileOutcome, i64> = (|| {
                    if fd < 0 {
                        return Err(-9);
                    }
                    let mut raw = [0u8; FLOCK_SIZE];
                    if space.check_readable(arg, FLOCK_SIZE).is_err()
                        || space.copy_from_user(arg, &mut raw).is_err()
                    {
                        return Err(-14);
                    }
                    let spec = FlockSpec::from_bytes(&raw);
                    if !matches!(spec.l_type, F_RDLCK | F_WRLCK | F_UNLCK)
                        || !(0..=2).contains(&spec.l_whence)
                        || (is_ofd && spec.l_pid != 0)
                    {
                        return Err(-22);
                    }
                    let (dev, ino, offset, size, status_flags, ofd_id) =
                        files.lock_target_info(fd as usize, &mut view)?;
                    let (start, end) = spec.resolve_range(offset, size)?;
                    let owner = if is_ofd {
                        LockOwner::Ofd(ofd_id)
                    } else {
                        LockOwner::PosixPid(process.tgid.get())
                    };
                    if is_get {
                        let kind = match spec.l_type {
                            F_RDLCK => LockKind::Read,
                            F_WRLCK => LockKind::Write,
                            _ => return Err(-22),
                        };
                        let out = match self.locks.getlk(dev, ino, owner, kind, start, end) {
                            Some(conflict) => conflict,
                            None => FlockSpec {
                                l_type: F_UNLCK,
                                ..spec
                            },
                        };
                        if space.check_writable(arg, FLOCK_SIZE).is_err()
                            || space.copy_to_user(arg, &out.to_bytes()).is_err()
                        {
                            return Err(-14);
                        }
                        Ok(crate::file::FileOutcome::Return(0))
                    } else {
                        let acc = status_flags & 3;
                        match spec.l_type {
                            F_RDLCK if acc == 1 => return Err(-9),
                            F_WRLCK if acc == 0 => return Err(-9),
                            F_RDLCK | F_WRLCK | F_UNLCK => {}
                            _ => return Err(-22),
                        }
                        match self.locks.setlk(dev, ino, owner, spec.l_type, start, end) {
                            Ok(()) => Ok(crate::file::FileOutcome::Return(0)),
                            Err(-11) if is_wait => Ok(crate::file::FileOutcome::Wait(None)),
                            Err(e) => Err(e),
                        }
                    }
                })();
                res.unwrap_or_else(crate::file::FileOutcome::Return)
            } else if request.number == crate::syscall::SYS_FLOCK {
                use gensokyo::flock::{LockOwner, F_RDLCK, F_UNLCK, F_WRLCK};
                let fd = request.args[0] as u32 as i32;
                let op = request.args[1] as u32 as i32;
                let nonblock = op & 4 != 0;
                let base = op & !4;
                let res: Result<crate::file::FileOutcome, i64> = (|| {
                    if fd < 0 {
                        return Err(-9);
                    }
                    let l_type = match base {
                        1 => F_RDLCK,
                        2 => F_WRLCK,
                        8 => F_UNLCK,
                        _ => return Err(-22),
                    };
                    let (dev, ino, _, _, _, ofd_id) =
                        files.lock_target_info(fd as usize, &mut view)?;
                    let owner = LockOwner::Ofd(ofd_id);
                    match self.locks.setlk(dev, ino, owner, l_type, 0, u64::MAX) {
                        Ok(()) => Ok(crate::file::FileOutcome::Return(0)),
                        Err(-11) if !nonblock => Ok(crate::file::FileOutcome::Wait(None)),
                        Err(e) => Err(e),
                    }
                })();
                res.unwrap_or_else(crate::file::FileOutcome::Return)
            } else {
                if request.number == 57 {
                    let fd = request.args[0] as u32 as i32;
                    if fd >= 0 {
                        if let Ok((dev, ino, ..)) = files.lock_target_info(fd as usize, &mut view) {
                            self.locks.release_pid_inode(process.tgid.get(), dev, ino);
                        }
                    }
                }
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
                    State::IpcWaiting(_, deadline) => deadline,
                    _ => {
                        self.file_blocks = self.file_blocks.saturating_add(1);
                        new_deadline
                    }
                };
                if deadline.is_some_and(|at| crate::arch::time::ticks() >= at) {
                    let timeout_err = if matches!(
                        request.number,
                        crate::syscall::SYS_MQ_TIMEDSEND | crate::syscall::SYS_MQ_TIMEDRECEIVE
                    ) {
                        -110i64
                    } else {
                        -11i64
                    };
                    thread
                        .context
                        .as_mut()
                        .expect("file wait continuation")
                        .set_return(timeout_err as usize);
                    thread.state = State::Ready;
                } else {
                    thread.state = State::FileWaiting(request, deadline);
                    if let Some(files) = self.processes[proc_idx]
                        .as_ref()
                        .and_then(|p| p.files.as_ref())
                    {
                        files.register_file_waiter(request, thread_idx as u16);
                    }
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
                } else if signal == 25 {
                    // SIGXFSZ from RLIMIT_FSIZE: terminate if default-unblocked, else return -EFBIG.
                    let fatal = {
                        let thread = self.threads[thread_idx].as_mut().unwrap();
                        let process = self.processes[proc_idx].as_mut().unwrap();
                        process
                            .signals
                            .raise_and_take_default(&mut thread.signals, 25)
                    };
                    if let Some(fatal) = fatal {
                        self.stop_process(proc_idx, Some(thread_idx), UserEnd::Signaled(fatal));
                    } else {
                        let thread = self.threads[thread_idx].as_mut().unwrap();
                        thread
                            .context
                            .as_mut()
                            .expect("saved signal continuation")
                            .set_return((-27i64) as usize);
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
        use gensokyo::task::signal::SIGKILL;
        if !(0..=64).contains(&signal) {
            return -22;
        }
        let signal = signal as u8;
        let group =
            (selector == 0).then(|| self.table.lookup(caller).expect("kill caller").group());
        let selects = |id: &gensokyo::task::ProcessIdentity| match selector {
            0 => Some(id.group()) == group,
            -1 => id.pid() != caller && Some(id.pid()) != self.table.supervisor(),
            n if n < -1 => i64::from(id.group().get()) == -i64::from(n),
            n => i64::from(id.pid().get()) == i64::from(n),
        };
        let mut targets = [false; MAX_LIVE_PROCESSES];
        // Snapshot group membership before signal delivery can reap a target.
        // A positive selector names at most one TGID, including zombies.
        let targets = &mut targets[..self.proc_high];
        if selector > 0 {
            if let Some(idx) = self.processes[..self.proc_high].iter().position(|slot| {
                slot.as_ref()
                    .is_some_and(|p| p.tgid.get() == selector as u32)
            }) {
                targets[idx] = true;
            }
        } else {
            for (selected, process) in targets.iter_mut().zip(&self.processes) {
                *selected = process
                    .as_ref()
                    .and_then(|p| self.table.lookup(p.tgid))
                    .is_some_and(selects);
            }
        }
        let user_found = targets.iter().any(|&yes| yes);
        if !user_found
            && !self
                .table
                .supervisor()
                .and_then(|p| self.table.lookup(p))
                .is_some_and(selects)
        {
            return -3;
        }
        if signal == 0 {
            return 0;
        }
        if !user_found {
            return -1;
        } // A user cannot stop the kernel supervisor.
        let mut accepted = false;
        let mut wake_waiters = false;
        for (index, &selected) in targets.iter().enumerate() {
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
            } else if signal == gensokyo::task::signal::SIGSTOP {
                let target = self.processes[index]
                    .as_mut()
                    .expect("selected user target");
                target.signals.discard_cont_signal();
                if target.stopped_signal.is_none() {
                    target.stopped_signal = Some(signal);
                    target.stop_unreported = true;
                    target.continued_unreported = false;
                    wake_waiters = true;
                }
                accepted = true;
            } else if signal == gensokyo::task::signal::SIGCONT {
                let blocked = self.threads[..self.thread_high]
                    .iter()
                    .flatten()
                    .filter(|t| t.proc_idx == index)
                    .all(|t| t.signals.is_blocked(signal));
                let target = self.processes[index]
                    .as_mut()
                    .expect("selected user target");
                target.signals.discard_stop_signals();
                if target.stopped_signal.is_some() {
                    target.stopped_signal = None;
                    target.stop_unreported = false;
                    target.continued_unreported = true;
                    wake_waiters = true;
                }
                let _ =
                    target
                        .signals
                        .queue_termination_with_blocked(signal, caller.get(), blocked);
                accepted = true;
            } else {
                let blocked = self.threads[..self.thread_high]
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
        if wake_waiters {
            self.wake_waiters();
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
        use gensokyo::task::signal::SIGKILL;
        if tid <= 0 || tgid_filter.is_some_and(|t| t <= 0) || !(0..=64).contains(&signal) {
            return -22;
        }
        let Some(target_idx) = self.threads[..self.thread_high].iter().position(|slot| {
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
        let proc_idx = self.threads[target_idx]
            .as_ref()
            .expect("tkill target")
            .proc_idx;
        if signal == SIGKILL {
            self.stop_process(proc_idx, None, UserEnd::Signaled(SIGKILL));
            return 0;
        }
        if signal == gensokyo::task::signal::SIGSTOP {
            let target = self.processes[proc_idx].as_mut().expect("tkill process");
            target.signals.discard_cont_signal();
            if target.stopped_signal.is_none() {
                target.stopped_signal = Some(signal);
                target.stop_unreported = true;
                target.continued_unreported = false;
                self.wake_waiters();
            }
            return 0;
        }
        if signal == gensokyo::task::signal::SIGCONT {
            let target = self.processes[proc_idx].as_mut().expect("tkill process");
            target.signals.discard_stop_signals();
            let was_stopped = target.stopped_signal.is_some();
            if was_stopped {
                target.stopped_signal = None;
                target.stop_unreported = false;
                target.continued_unreported = true;
            }
            let thread = self.threads[target_idx].as_mut().expect("tkill target");
            let res = target
                .signals
                .queue_thread_signal(&mut thread.signals, signal, caller_tgid.get())
                .map_or_else(|e| e, |()| 0);
            if was_stopped {
                self.wake_waiters();
            }
            return res;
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
            3 => {
                self.processes[target]
                    .as_ref()
                    .expect("rlimit target")
                    .extra_limits
                    .as_deref()
                    .copied()
                    .unwrap_or_default()
                    .stack
            }
            4 => {
                self.processes[target]
                    .as_ref()
                    .expect("rlimit target")
                    .extra_limits
                    .as_deref()
                    .copied()
                    .unwrap_or_default()
                    .core
            }
            8 => {
                self.processes[target]
                    .as_ref()
                    .expect("rlimit target")
                    .extra_limits
                    .as_deref()
                    .copied()
                    .unwrap_or_default()
                    .memlock
            }
            6 => Limit {
                soft: MAX_LIVE_PROCESSES as u64,
                hard: MAX_LIVE_PROCESSES as u64,
            },
            9 => {
                let n =
                    (gensokyo::mm::user::USER_VA_END - gensokyo::mm::user::USER_VA_START) as u64;
                Limit { soft: n, hard: n }
            }
            1 => {
                self.processes[target]
                    .as_ref()
                    .expect("rlimit target")
                    .extra_limits
                    .as_deref()
                    .copied()
                    .unwrap_or_default()
                    .fsize
            }
            0 | 5 | 10..=15 => Limit {
                soft: u64::MAX,
                hard: u64::MAX,
            },
            _ => return Err(-22),
        };
        if let Some(next) = next {
            next.validate()?;
            let caller_root = self.processes[caller_proc_idx]
                .as_ref()
                .expect("rlimit caller")
                .cred
                .is_root();
            if resource == 7 {
                self.processes[target]
                    .as_mut()
                    .expect("rlimit target")
                    .nofile
                    .set(next)?;
            } else if matches!(resource, 1 | 3 | 4 | 8) {
                if !caller_root && next.hard > old.hard {
                    return Err(-1);
                }
                let target_proc = self.processes[target].as_mut().expect("rlimit target");
                let limits = target_proc
                    .extra_limits
                    .get_or_insert_with(|| alloc::boxed::Box::new(ExtraLimits::default()));
                match resource {
                    1 => {
                        limits.fsize = next;
                        target_proc.cred_dirty = true;
                    }
                    3 => limits.stack = next,
                    4 => limits.core = next,
                    8 => limits.memlock = next,
                    _ => unreachable!(),
                }
            } else if next != old {
                return Err(-1);
            }
        }
        if write_old {
            let space = self.processes[caller_proc_idx]
                .as_mut()
                .expect("rlimit caller")
                .space
                .as_mut()
                .expect("live caller");
            space
                .copy_to_user(old_ptr, &old.bytes())
                .map_err(|_| -14i64)?;
        }
        Ok(())
    }

    fn cap_validate_header(
        &mut self,
        caller_proc_idx: usize,
        hdr_ptr: usize,
    ) -> Result<(usize, i32), i64> {
        const CAP_V1: u32 = 0x1998_0330;
        const CAP_V2: u32 = 0x2007_1026;
        const CAP_V3: u32 = 0x2008_0522;
        if hdr_ptr == 0 {
            return Err(-14);
        }
        let mut raw = [0u8; 8];
        {
            let space = self.processes[caller_proc_idx]
                .as_ref()
                .expect("cap caller")
                .space
                .as_ref()
                .expect("live caller");
            space
                .copy_from_user(hdr_ptr, &mut raw)
                .map_err(|_| -14i64)?;
        }
        let version = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        let pid = i32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
        let tocopy = match version {
            CAP_V1 => 1usize,
            CAP_V2 | CAP_V3 => 2usize,
            _ => {
                // Linux writes _LINUX_CAPABILITY_VERSION_3 back on unknown version.
                let space = self.processes[caller_proc_idx]
                    .as_mut()
                    .expect("cap caller")
                    .space
                    .as_mut()
                    .expect("live caller");
                let _ = space.copy_to_user(hdr_ptr, &CAP_V3.to_le_bytes());
                return Err(-22);
            }
        };
        Ok((tocopy, pid))
    }

    fn capget(&mut self, caller_proc_idx: usize, hdr_ptr: usize, data_ptr: usize) -> i64 {
        let (tocopy, pid) = match self.cap_validate_header(caller_proc_idx, hdr_ptr) {
            Ok(v) => v,
            Err(e) => return e,
        };
        if pid < 0 {
            return -22;
        }
        if data_ptr == 0 {
            // Linux capget(hdr, NULL) probes the supported version and succeeds.
            return 0;
        }
        let target_idx = if pid == 0 {
            caller_proc_idx
        } else {
            let Some(idx) = self.processes.iter().position(|p| {
                p.as_ref().is_some_and(|p| {
                    p.zombie.is_none() && i64::from(p.tgid.get()) == i64::from(pid)
                })
            }) else {
                return -3;
            };
            idx
        };
        let (eff, perm, inh) = {
            let cred = &self.processes[target_idx]
                .as_ref()
                .expect("cap target")
                .cred;
            (cred.cap_effective, cred.cap_permitted, cred.cap_inheritable)
        };
        let mut out = [0u8; 24];
        out[0..4].copy_from_slice(&(eff as u32).to_le_bytes());
        out[4..8].copy_from_slice(&(perm as u32).to_le_bytes());
        out[8..12].copy_from_slice(&(inh as u32).to_le_bytes());
        out[12..16].copy_from_slice(&((eff >> 32) as u32).to_le_bytes());
        out[16..20].copy_from_slice(&((perm >> 32) as u32).to_le_bytes());
        out[20..24].copy_from_slice(&((inh >> 32) as u32).to_le_bytes());
        let space = self.processes[caller_proc_idx]
            .as_mut()
            .expect("cap caller")
            .space
            .as_mut()
            .expect("live caller");
        if space.copy_to_user(data_ptr, &out[..tocopy * 12]).is_err() {
            return -14;
        }
        0
    }

    fn capset(&mut self, caller_proc_idx: usize, hdr_ptr: usize, data_ptr: usize) -> i64 {
        let (tocopy, pid) = match self.cap_validate_header(caller_proc_idx, hdr_ptr) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let caller_pid = self.processes[caller_proc_idx]
            .as_ref()
            .expect("cap caller")
            .tgid
            .get();
        if pid != 0 && i64::from(pid) != i64::from(caller_pid) {
            return -1;
        }
        if data_ptr == 0 {
            return -14;
        }
        let mut raw = [0u8; 24];
        {
            let space = self.processes[caller_proc_idx]
                .as_ref()
                .expect("cap caller")
                .space
                .as_ref()
                .expect("live caller");
            if space
                .copy_from_user(data_ptr, &mut raw[..tocopy * 12])
                .is_err()
            {
                return -14;
            }
        }
        let eff_lo = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        let perm_lo = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
        let inh_lo = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
        let (eff_hi, perm_hi, inh_hi) = if tocopy == 2 {
            (
                u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]),
                u32::from_le_bytes([raw[16], raw[17], raw[18], raw[19]]),
                u32::from_le_bytes([raw[20], raw[21], raw[22], raw[23]]),
            )
        } else {
            (0, 0, 0)
        };
        let eff = u64::from(eff_lo) | (u64::from(eff_hi) << 32);
        let perm = u64::from(perm_lo) | (u64::from(perm_hi) << 32);
        let inh = u64::from(inh_lo) | (u64::from(inh_hi) << 32);
        let proc = self.processes[caller_proc_idx]
            .as_mut()
            .expect("cap caller");
        match proc.cred.cap_set(eff, perm, inh) {
            Ok(()) => 0,
            Err(e) => e,
        }
    }

    fn service_random(&mut self, thread_idx: usize, request: crate::syscall::ThreadRequest) {
        let proc_idx = self.threads[thread_idx]
            .as_ref()
            .expect("random caller")
            .proc_idx;
        let thread = self.threads[thread_idx].as_mut().expect("random thread");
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
        let lease = if private {
            None
        } else {
            space.shared_futex_page(uaddr)
        };
        let key = if lease.is_some() {
            let mapping = space.logical_mapping_at(uaddr).ok_or(-14)?;
            if !mapping.permissions.user || mapping.permissions.device || !mapping.permissions.read
            {
                return Err(-14);
            }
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

    fn wake_futex(&mut self, key: FutexKey, count: usize, mask: u32) -> (usize, Option<usize>) {
        if count == 0 {
            return (0, None);
        }
        // Broadcast fast path (`count >= thread_high`, e.g. `INT_MAX`): wake all
        // matching waiters in a single O(N) pass while still recording the lowest-
        // sequence waiter as `first_woken`.
        if count >= self.thread_high {
            let mut woken = 0usize;
            let mut first: Option<(u64, usize)> = None;
            for index in 0..self.thread_high {
                let matched = self.threads[index]
                    .as_ref()
                    .and_then(|thread| match thread.state {
                        State::FutexWaiting {
                            key: waiting,
                            bitset,
                            sequence,
                            ..
                        } if waiting == key && (bitset & mask) != 0 => Some(sequence),
                        _ => None,
                    });
                if let Some(seq) = matched {
                    if first.is_none_or(|(best, _)| seq < best) {
                        first = Some((seq, index));
                    }
                    self.resume_futex_waiter(index);
                    woken += 1;
                }
            }
            return (woken, first.map(|(_, idx)| idx));
        }
        let mut woken = 0;
        let mut first_woken = None;
        while woken < count {
            let Some(index) = self.first_futex_waiter(key, None, mask) else {
                break;
            };
            if first_woken.is_none() {
                first_woken = Some(index);
            }
            self.resume_futex_waiter(index);
            woken += 1;
        }
        (woken, first_woken)
    }

    // Both keys are resolved before entry. User mode is stopped on the only
    // hart for the whole operation, so wake and move form one queue update.
    fn requeue_futex(
        &mut self,
        source: FutexKey,
        target: &FutexTarget<'pool, 'storage>,
        wake_count: usize,
        move_count: usize,
    ) -> (usize, usize, Option<usize>) {
        let (woken, first_woken) = self.wake_futex(source, wake_count, u32::MAX);
        if source == target.key {
            // A same-key transfer counts the remaining matches once without
            // changing their position.
            let moved = self.threads[..self.thread_high].iter().flatten().filter(|thread| {
                matches!(thread.state, State::FutexWaiting { key, .. } if key == source)
            }).take(move_count).count();
            return (woken + moved, woken, first_woken);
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
            self.futex_waiter_bloom |= Self::futex_bloom_mask(&target.key);
            moved += 1;
        }
        (woken + moved, woken, first_woken)
    }

    fn service_futex(
        &mut self,
        thread_idx: usize,
        request: crate::syscall::ThreadRequest,
    ) -> (Option<usize>, usize) {
        use gensokyo::futex::Command;
        let proc_idx = self.threads[thread_idx]
            .as_ref()
            .expect("futex caller")
            .proc_idx;
        let a = request.args;
        let mut first_woken = None;
        let mut woken_count = 0usize;
        let result = (|| -> Result<Option<i64>, i64> {
            let command =
                gensokyo::futex::decode(a[1] as i32, a[2] as i32, a[3] as i32, a[5] as u32)?;
            match command {
                Command::Wait {
                    private,
                    bitset,
                    timeout,
                } => {
                    let deadline = if a[3] == 0 {
                        None
                    } else {
                        let space = self.processes[proc_idx]
                            .as_ref()
                            .expect("futex wait caller")
                            .space
                            .as_ref()
                            .expect("live futex wait space");
                        crate::syscall::futex_deadline(a[3], timeout, space)?
                    };
                    let (target, cur_word) = if private && a[0].is_multiple_of(4) {
                        let process = self.processes[proc_idx].as_ref().expect("futex caller");
                        let space = process.space.as_ref().expect("live futex space");
                        let fast = space
                            .try_with_private_read_slice(a[0], 4, |s| {
                                u32::from_le_bytes([s[0], s[1], s[2], s[3]])
                            })
                            .map_err(|_| -14i64)?
                            .map(|w| {
                                (
                                    FutexTarget {
                                        key: FutexKey::Private {
                                            pid: process.tgid,
                                            incarnation: process.incarnation,
                                            image: process.futex_image,
                                            address: a[0],
                                            private_flag: true,
                                        },
                                        lease: None,
                                    },
                                    w,
                                )
                            });
                        if let Some(pair) = fast {
                            pair
                        } else {
                            let t = self.futex_target(proc_idx, a[0], true)?;
                            let mut raw = [0u8; 4];
                            self.processes[proc_idx]
                                .as_ref()
                                .expect("futex read caller")
                                .space
                                .as_ref()
                                .expect("live futex read space")
                                .copy_from_user(a[0], &mut raw)
                                .map_err(|_| -14)?;
                            (t, u32::from_le_bytes(raw))
                        }
                    } else {
                        let t = self.futex_target(proc_idx, a[0], private)?;
                        let mut raw = [0u8; 4];
                        self.processes[proc_idx]
                            .as_ref()
                            .expect("futex read caller")
                            .space
                            .as_ref()
                            .expect("live futex read space")
                            .copy_from_user(a[0], &mut raw)
                            .map_err(|_| -14)?;
                        (t, u32::from_le_bytes(raw))
                    };
                    if cur_word != a[2] as u32 {
                        return Ok(Some(-11));
                    }
                    if deadline.is_some_and(|d| crate::arch::time::ticks() >= d) {
                        return Ok(Some(-110));
                    }
                    if matches!(target.key, FutexKey::Shared { .. }) {
                        self.ever_shared_futex = true;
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
                    self.futex_waiter_count += 1;
                    self.futex_waiter_bloom |= Self::futex_bloom_mask(&target.key);
                    Ok(None)
                }
                Command::Wake {
                    private,
                    count,
                    bitset,
                } => {
                    let target = self.futex_target(proc_idx, a[0], private)?;
                    let (woken, first) = self.wake_futex(target.key, count, bitset);
                    first_woken = first;
                    woken_count = woken;
                    Ok(Some(woken as i64))
                }
                Command::Requeue {
                    private,
                    wake_count,
                    move_count,
                } => {
                    let source = self.futex_target(proc_idx, a[0], private)?;
                    let target = self.futex_target(proc_idx, a[4], private)?;
                    let (n, woken, first) =
                        self.requeue_futex(source.key, &target, wake_count, move_count);
                    if matches!(target.key, FutexKey::Shared { .. }) && n > woken {
                        self.ever_shared_futex = true;
                    }
                    first_woken = first;
                    woken_count = woken;
                    Ok(Some(n as i64))
                }
            }
        })();
        let ctx = self.threads[thread_idx]
            .as_mut()
            .expect("futex thread")
            .context
            .as_mut()
            .expect("futex context");
        match result {
            Ok(Some(value)) => ctx.set_return(value as usize),
            Ok(None) => {}
            Err(error) => ctx.set_return(error as usize),
        }
        (first_woken, woken_count)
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
        enum WaitEvent {
            Exited(usize, ProcessId, i32, u32),
            Stopped(usize, ProcessId, u8, u32),
            Continued(usize, ProcessId, u32),
        }
        let mut matched_event = None;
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
            if request.want_exited {
                if let Some(status) = process.zombie {
                    matched_event = Some(WaitEvent::Exited(
                        proc_idx,
                        process.tgid,
                        status,
                        process.cred.ruid,
                    ));
                    break;
                }
            }
            if request.want_stopped && process.stop_unreported {
                if let Some(sig) = process.stopped_signal {
                    matched_event = Some(WaitEvent::Stopped(
                        proc_idx,
                        process.tgid,
                        sig,
                        process.cred.ruid,
                    ));
                    break;
                }
            }
            if request.want_continued && process.continued_unreported {
                matched_event = Some(WaitEvent::Continued(
                    proc_idx,
                    process.tgid,
                    process.cred.ruid,
                ));
                break;
            }
        }
        let result = if let Some(event) = matched_event {
            match event {
                WaitEvent::Exited(child_proc_idx, pid, status, child_uid) => {
                    let child_usage = self.processes[child_proc_idx]
                        .as_ref()
                        .expect("waited zombie")
                        .usage;
                    if !request.nowait {
                        // Linux wait4/waitid consumes the zombie before put_user can
                        // fail. An EFAULT on status/siginfo does not restore the zombie.
                        self.reap(child_proc_idx);
                        self.processes[waiter_proc_idx]
                            .as_mut()
                            .expect("waiting parent")
                            .usage
                            .waited(child_usage);
                    }
                    let parent = self.processes[waiter_proc_idx]
                        .as_mut()
                        .expect("waiting parent");
                    let space = parent.space.as_mut().expect("live parent space");
                    let result = (|| {
                        if request.is_waitid {
                            if request.siginfo != 0 {
                                let mut info = [0u8; 128];
                                // siginfo_t: si_signo(0)=SIGCHLD(17), si_errno(4)=0,
                                // si_code(8)=CLD_EXITED(1)|CLD_KILLED(2),
                                // si_pid(16), si_uid(20), si_status(24).
                                let (si_code, si_status) = if (status & 0x7f) == 0 {
                                    (1i32, (status >> 8) & 0xff)
                                } else {
                                    (2i32, status & 0x7f)
                                };
                                info[0..4].copy_from_slice(&17i32.to_le_bytes());
                                info[8..12].copy_from_slice(&si_code.to_le_bytes());
                                info[16..20].copy_from_slice(&(pid.get() as i32).to_le_bytes());
                                info[20..24].copy_from_slice(&child_uid.to_le_bytes());
                                info[24..28].copy_from_slice(&si_status.to_le_bytes());
                                space
                                    .copy_to_user(request.siginfo, &info)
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
                            Ok(0i64)
                        } else {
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
                        }
                    })();
                    Some(result.unwrap_or_else(|error| error))
                }
                WaitEvent::Stopped(child_proc_idx, pid, sig, child_uid) => {
                    if !request.nowait {
                        if let Some(child) = self.processes[child_proc_idx].as_mut() {
                            child.stop_unreported = false;
                        }
                    }
                    let parent = self.processes[waiter_proc_idx]
                        .as_mut()
                        .expect("waiting parent");
                    let space = parent.space.as_mut().expect("live parent space");
                    let result = (|| {
                        if request.is_waitid {
                            if request.siginfo != 0 {
                                let mut info = [0u8; 128];
                                // CLD_STOPPED = 5
                                info[0..4].copy_from_slice(&17i32.to_le_bytes());
                                info[8..12].copy_from_slice(&5i32.to_le_bytes());
                                info[16..20].copy_from_slice(&(pid.get() as i32).to_le_bytes());
                                info[20..24].copy_from_slice(&child_uid.to_le_bytes());
                                info[24..28].copy_from_slice(&i32::from(sig).to_le_bytes());
                                space
                                    .copy_to_user(request.siginfo, &info)
                                    .map_err(|_| crate::syscall::ERRNO_EFAULT)?;
                            }
                            Ok(0i64)
                        } else {
                            let wstatus = (i32::from(sig) << 8) | 0x7f;
                            if request.status != 0 {
                                space
                                    .copy_to_user(request.status, &wstatus.to_le_bytes())
                                    .map_err(|_| crate::syscall::ERRNO_EFAULT)?;
                            }
                            Ok(pid.get() as i64)
                        }
                    })();
                    Some(result.unwrap_or_else(|error| error))
                }
                WaitEvent::Continued(child_proc_idx, pid, child_uid) => {
                    if !request.nowait {
                        if let Some(child) = self.processes[child_proc_idx].as_mut() {
                            child.continued_unreported = false;
                        }
                    }
                    let parent = self.processes[waiter_proc_idx]
                        .as_mut()
                        .expect("waiting parent");
                    let space = parent.space.as_mut().expect("live parent space");
                    let result = (|| {
                        if request.is_waitid {
                            if request.siginfo != 0 {
                                let mut info = [0u8; 128];
                                // CLD_CONTINUED = 6
                                info[0..4].copy_from_slice(&17i32.to_le_bytes());
                                info[8..12].copy_from_slice(&6i32.to_le_bytes());
                                info[16..20].copy_from_slice(&(pid.get() as i32).to_le_bytes());
                                info[20..24].copy_from_slice(&child_uid.to_le_bytes());
                                info[24..28].copy_from_slice(
                                    &i32::from(gensokyo::task::signal::SIGCONT).to_le_bytes(),
                                );
                                space
                                    .copy_to_user(request.siginfo, &info)
                                    .map_err(|_| crate::syscall::ERRNO_EFAULT)?;
                            }
                            Ok(0i64)
                        } else {
                            let wstatus = 0xffffi32;
                            if request.status != 0 {
                                space
                                    .copy_to_user(request.status, &wstatus.to_le_bytes())
                                    .map_err(|_| crate::syscall::ERRNO_EFAULT)?;
                            }
                            Ok(pid.get() as i64)
                        }
                    })();
                    Some(result.unwrap_or_else(|error| error))
                }
            }
        } else if !has_child {
            Some(-10) // Linux ECHILD; never block without an eligible child.
        } else if request.nohang {
            if request.is_waitid && request.siginfo != 0 {
                let space = self.processes[waiter_proc_idx]
                    .as_mut()
                    .expect("waiting parent")
                    .space
                    .as_mut()
                    .expect("live parent space");
                let zero = [0u8; 128];
                if space.copy_to_user(request.siginfo, &zero).is_err() {
                    Some(crate::syscall::ERRNO_EFAULT)
                } else {
                    Some(0)
                }
            } else {
                Some(0)
            }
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
    ) -> Option<usize> {
        let caller = self.threads[caller_thread_idx]
            .as_ref()
            .expect("cloning caller thread");
        let proc_idx = caller.proc_idx;
        let caller_ctx = caller.context.expect("saved clone continuation");
        let caller_mask = caller.signals.mask();
        let caller_sched = (caller.sched_policy, caller.sched_priority);
        let free_thread = self.threads.iter().position(Option::is_none);
        let mut spawned_slot = None;
        let result = if let Some(thread_slot) = free_thread {
            let process = self.processes[proc_idx]
                .as_mut()
                .expect("cloning caller process");
            let space = process.space.as_mut().expect("live caller space");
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
                            #[cfg(target_arch = "riscv64")]
                            if context.fp_enabled >= 1 {
                                // Start newly spawned RV64 threads hot with 2-slice
                                // hysteresis (`3 -> 2 -> 1`) when the process already
                                // uses FP so glibc `set_robust_list` + `_setjmp` runs
                                // with zero `code == 2` traps.
                                context.fp_enabled = 3;
                            }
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
                                // Under heavy contention (e.g. cyclictest STRESS_P8
                                // alongside hundreds of hackbench tasks), give newly
                                // spawned threads one prompt startup turn below RT
                                // priorities so they can promote without starving.
                                // On lightly loaded workloads (e.g. libcbench
                                // pthread_create/join), keep `started: true` so the
                                // creator completes post-clone setup without extra
                                // preemption round-trips.
                                started: self.thread_high <= 32,
                                state: State::Ready,
                                thread,
                                signals: gensokyo::task::signal::ThreadSignals::forked(caller_mask),
                                signal_frames: [0; 4],
                                own_cpu: Default::default(),
                                sched_policy: caller_sched.0,
                                sched_priority: caller_sched.1,
                                altstack_sp: 0,
                                altstack_flags: 2,
                                altstack_size: 0,
                            });
                            self.thread_high = self.thread_high.max(thread_slot + 1);
                            self.processes[proc_idx]
                                .as_mut()
                                .expect("live process")
                                .live_threads += 1;
                            spawned_slot = Some(thread_slot);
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
        spawned_slot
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
                    .as_mut()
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
                            Ok(files) => {
                                // SAFETY: restore kernel roots only if shadow-table mode
                                // replaces the live root table; in-place COW downgrades
                                // mark `tlb_dirty` and flush the parent ASID before reentry.
                                if parent
                                    .space
                                    .as_ref()
                                    .is_some_and(UserAddressSpace::uses_shadow_tables)
                                {
                                    unsafe { self.active_roots.restore_kernel() };
                                }
                                let share_plan = kernel.share_plan();
                                let forked = parent
                                    .space
                                    .as_mut()
                                    .expect("live parent space")
                                    .fork_cow_with_plan(share_plan.as_ref(), tables, store);
                                match forked {
                                    Ok(mut space) => match self.table.spawn(Some(parent.tgid)) {
                                        Ok(identity) => {
                                            let pid_bytes = identity.pid().get().to_le_bytes();
                                            let child_tid_ok =
                                                flags & crate::syscall::CLONE_CHILD_SETTID == 0
                                                    || (space.check_writable(child_tid, 4).is_ok()
                                                        && space
                                                            .copy_to_user(child_tid, &pid_bytes)
                                                            .is_ok());
                                            let parent_tid_ok = child_tid_ok
                                                && (flags & crate::syscall::CLONE_PARENT_SETTID
                                                    == 0
                                                    || parent
                                                        .space
                                                        .as_mut()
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
                                                // Pre-map the immediate child working set around
                                                // PC, SP, and TLS so glibc/musl children avoid
                                                // immediate post-fork demand faults.
                                                space.premap_lazy_window(context.pc, 4, 12);
                                                space.premap_lazy_window(
                                                    context.stack_pointer(),
                                                    4,
                                                    4,
                                                );
                                                let child_tls = context.tls();
                                                if child_tls != 0 {
                                                    space.premap_lazy_window(child_tls, 2, 2);
                                                }
                                                let mut thread =
                                                    gensokyo::task::thread::ThreadState::new();
                                                if flags & crate::syscall::CLONE_CHILD_CLEARTID != 0
                                                {
                                                    thread.set_tid_address(child_tid);
                                                }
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
                                                let child_cred = parent
                                                    .cred
                                                    .clone_fallible()
                                                    .unwrap_or_default();
                                                let child_nice = parent.nice;
                                                let child_dumpable = parent.dumpable;
                                                let child_nnp = parent.no_new_privs;
                                                let child_extra_limits = parent
                                                    .extra_limits
                                                    .as_deref()
                                                    .copied()
                                                    .map(alloc::boxed::Box::new);
                                                let child_personality = parent.personality;
                                                let child_timerslack = parent.timerslack_ns;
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
                                                    #[cfg(feature = "disk-suite")]
                                                    posix_timers: Default::default(),
                                                    nofile: parent_nofile,
                                                    extra_limits: child_extra_limits,
                                                    personality: child_personality,
                                                    usage: Default::default(),
                                                    cred: child_cred,
                                                    cred_dirty: true,
                                                    nice: child_nice,
                                                    ioprio: parent.ioprio,
                                                    pdeathsig: 0,
                                                    dumpable: child_dumpable,
                                                    no_new_privs: child_nnp,
                                                    child_subreaper: false,
                                                    timerslack_ns: child_timerslack,
                                                    default_timerslack_ns: child_timerslack,
                                                    live_threads: 1,
                                                    zombie: None,
                                                    stopped_signal: None,
                                                    stop_unreported: false,
                                                    continued_unreported: false,
                                                    exited_flag: alloc::rc::Rc::new(
                                                        core::cell::Cell::new(false),
                                                    ),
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
                                                altstack_sp: 0,
                                                altstack_flags: 2,
                                                altstack_size: 0,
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
                                        Err(error) => {
                                            panic!("fork lost its live parent: {:?}", error)
                                        }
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
                                }
                            }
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
        let (euid, egid) = (process.cred.euid, process.cred.egid);
        let space = process.space.as_mut().expect("live shm space");
        match request.number {
            crate::syscall::SYS_SHMGET => self
                .shm
                .shmget_with_cred(
                    self.pool,
                    *self.ram,
                    a[0] as u32 as i32,
                    a[1],
                    a[2] as u32 as i32,
                    pid,
                    now,
                    euid,
                    egid,
                )
                .map_or_else(|e| e, i64::from),
            crate::syscall::SYS_SHMAT => {
                // SAFETY: called on the sole hart with SIE=0, kernel root active,
                // and `space` inactive after trap exit.
                let result = unsafe {
                    self.shm.shmat_with_cred(
                        space,
                        &mut process.shm_attaches,
                        a[0] as u32 as i32,
                        a[1],
                        a[2] as u32 as i32,
                        pid,
                        now,
                        euid,
                        egid,
                    )
                };
                match result {
                    Ok(addr) => {
                        // Only synchronize I-cache when SHM_EXEC (0o100000) is requested.
                        if (a[2] & 0o100000) != 0 {
                            crate::arch::paging::flush_instructions();
                        }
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
                    Ok(()) => 0,
                    Err(e) => e,
                }
            }
            crate::syscall::SYS_SHMCTL => self
                .shm
                .shmctl_with_cred(
                    space,
                    a[0] as u32 as i32,
                    a[1] as u32 as i32,
                    a[2],
                    now,
                    euid,
                    egid,
                )
                .unwrap_or_else(|e| e),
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
    // Family-scoped read-only ext4 page cache declared *before* `family` so
    // Rust drops `family` first (restoring kernel roots and dropping every
    // process address space) and then releases all cached `Rc<OwnedFrames>`
    // back to `pool` before `process::run` returns to the frame-balance audit.
    let mut ext4_cache: Option<
        alloc::boxed::Box<gensokyo::mm::ext4_cache::Ext4PageCache<'pool, 'storage>>,
    > = None;
    let mut family = Family {
        active_roots: user::ActiveRoots::new(kernel.kernel_half().0.roots()),
        table,
        pool,
        ram,
        shm: gensokyo::shm::ShmTable::new(),
        msg: gensokyo::sysv_ipc::MsgTable::new(),
        sem: gensokyo::sysv_ipc::SemTable::new(),
        locks: gensokyo::flock::LockTable::new(),
        processes: Vec::new(),
        threads: Vec::new(),
        proc_high: 0,
        thread_high: 0,
        root,
        identity_gen: 0,
        root_end: None,
        resumptions: 0,
        refused_breaks: 0,
        children: 0,
        reaped: 0,
        zombie_count: 0,
        wait_event_dirty: false,
        file_blocks: 0,
        futex_seq: 0,
        futex_waiter_count: 0,
        futex_waiter_bloom: 0,
        ever_shared_futex: false,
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
        #[cfg(feature = "disk-suite")]
        posix_timers: Default::default(),
        nofile: Default::default(),
        extra_limits: None,
        personality: 0,
        usage: Default::default(),
        cred: gensokyo::task::cred::Credentials::root(),
        cred_dirty: true,
        nice: 0,
        ioprio: 0,
        pdeathsig: 0,
        dumpable: 1,
        no_new_privs: false,
        child_subreaper: false,
        timerslack_ns: 50_000,
        default_timerslack_ns: 50_000,
        live_threads: 1,
        zombie: None,
        stopped_signal: None,
        stop_unreported: false,
        continued_unreported: false,
        exited_flag: alloc::rc::Rc::new(core::cell::Cell::new(false)),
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
        altstack_sp: 0,
        altstack_flags: 2,
        altstack_size: 0,
    });
    family.proc_high = 1;
    family.thread_high = 1;
    let mut cursor = 0usize;
    // A syscall event is an ownership boundary, not necessarily a voluntary
    // scheduling point. Bound consecutive completed calls to avoid both
    // excessive interleaving/context switches and syscall-loop starvation.
    const CALL_QUANTUM_SOLO: usize = 4096;
    const CALL_QUANTUM_SINGLE: usize = 2048;
    const CALL_QUANTUM_PAIR: usize = 896;
    // Align multi-process pure-asm RAM-file bursts (`iozone -t 4` 1024-2048
    // sequential/random/stride calls + setup, ~2.4 ms < Linux CFS 4 ms min
    // granularity) while keeping heavy/socket/pipe/memory fairness at 64 calls (3072 / 48).
    const CALL_QUANTUM_SHARED: usize = 3072;
    const CALL_QUANTUM_CONTENDED: usize = 16;
    let mut completed_calls = 0usize;
    // Bound chains of fresh threads so recursive clone cannot indefinitely
    // displace ordinary runnable peers at the round-robin cursor.
    let mut startup_turns = 0usize;
    let mut fast_resume: Option<usize> = None;
    let mut last_futex_woke: Option<usize> = None;
    let mut handoff_stamp: Option<u64> = None;
    let mut direct_io_handoffs: usize = 0;
    // Stack-resident direct-mapped caches for O(1) identity lookup and
    // zero-walk `fast_pipe_handoff_read` without enlarging heap `Process`/`Thread`.
    let mut id_cache: [Option<(u32, u32, gensokyo::task::ProcessIdentity)>; 128] = [None; 128];
    let mut pipe_read_cache: [(u16, u64, usize, usize); 128] =
        [(u16::MAX, u64::MAX, usize::MAX, 0); 128];
    let mut bulk_pipe_cache = BulkPipeCache::new();
    let family_gen = FAMILY_RUN_GEN.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    let mut cpu_active = false;
    let mut ready_snapshot = 1usize;
    #[cfg(feature = "disk-suite")]
    let mut active_slice_deadline: Option<u64> = None;
    #[cfg(feature = "disk-suite")]
    let mut last_slice_thread: Option<usize> = None;
    #[cfg(feature = "disk-suite")]
    let slice_quantum = crate::arch::time::CLOCK
        .accounting_time()
        .ok()
        .map(|(freq, _)| (freq / 100).max(1));
    #[allow(unused_mut)]
    let mut any_timers = false;
    #[allow(unused_mut)]
    let mut min_timer_deadline: Option<u64> = None;
    let mut any_waiters = false;
    let mut any_rt_waiters = false;
    let mut any_child_wait = false;
    let mut rt_slots = [0u16; 64];
    let mut rt_len = 0usize;
    let mut rt_overflow = false;
    let mut rt_sibling_slots = [0u16; 32];
    let mut rt_sibling_len = 0usize;
    let mut rt_proc_ready = false;
    let mut rt_dl_saved: Option<u64> = None;
    let mut other_fast_turns: u8 = 0;
    // Non-preemptible kernel-window reservation before an active
    // SCHED_FIFO/SCHED_RR wakeup so SCHED_OTHER background load (e.g. hackbench
    // glibc fork/exit ~313 us on RV64) cannot start an unpreemptible scan/syscall
    // across an imminent RT deadline.
    #[cfg(target_arch = "riscv64")]
    const RT_GUARD_TICKS: u64 = 3_500;
    #[cfg(target_arch = "loongarch64")]
    const RT_GUARD_TICKS: u64 = 15_000;
    #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
    const RT_GUARD_TICKS: u64 = 0;
    loop {
        let sched_t0 = crate::perf_prof::now();
        let mut index = if let Some(fast_idx) = fast_resume.take() {
            fast_idx
        } else {
            #[cfg(feature = "disk-suite")]
            if let Some(end) = crate::arch::watchdog::expired() {
                #[cfg(feature = "syscall-audit-detail")]
                family.report_timeout_threads();
                // The external case budget bounds the whole family, including
                // orphan work. Drop all owned spaces/IDs only on the kernel root.
                return Ok(family.result(end));
            }
            let now = crate::arch::time::ticks();
            // O(RT) fast-dispatch: when live RT threads (e.g. cyclictest P:99)
            // exist alongside hundreds of SCHED_OTHER background tasks (e.g.
            // hackbench), check only the RT list first so an RT wakeup skips
            // scanning 400+ non-RT threads/processes.
            let mut fast_rt_selected: Option<usize> = None;
            let mut rt_dl_min: Option<u64> = None;
            let timers_clear_now = !any_timers || min_timer_deadline.is_some_and(|dl| now < dl);
            if rt_len > 0 && !rt_overflow && timers_clear_now {
                let mut best_rt_prio = 0i32;
                let mut has_rt_sleep = false;
                for &slot in &rt_slots[..rt_len] {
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
                            rt_dl_min =
                                Some(rt_dl_min.map_or(sleep.deadline, |d| d.min(sleep.deadline)));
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
                if let Some(ridx) = fast_rt_selected {
                    any_rt_waiters = has_rt_sleep;
                    let wake_dl = [rt_dl_min, min_timer_deadline].into_iter().flatten().min();
                    rt_dl_saved = rt_dl_min;
                    #[cfg(feature = "disk-suite")]
                    crate::arch::watchdog::publish_alarm(wake_dl, None);
                    // Selected directly in O(rt_len).
                    let _ = ridx;
                } else if has_rt_sleep
                    && rt_dl_min.is_some_and(|dl| dl > now && dl - now <= RT_GUARD_TICKS)
                {
                    // Within the final RT guard window before an imminent
                    // SCHED_FIFO/SCHED_RR wakeup: wait cleanly until the exact
                    // deadline rather than entering an unpreemptible SCHED_OTHER
                    // scan or syscall.
                    let dl = [rt_dl_min, min_timer_deadline]
                        .into_iter()
                        .flatten()
                        .min()
                        .expect("checked Some");
                    let mut spin = 0u32;
                    while crate::arch::time::ticks() < dl {
                        core::hint::spin_loop();
                        spin = spin.wrapping_add(1);
                        #[cfg(feature = "disk-suite")]
                        if (spin & 255) == 0 && crate::arch::watchdog::expired().is_some() {
                            break;
                        }
                    }
                    continue;
                } else if has_rt_sleep
                    && rt_dl_min.is_some_and(|dl| now.saturating_add(RT_GUARD_TICKS) < dl)
                {
                    let preempt_dl = [
                        rt_dl_min.map(|dl| dl.saturating_sub(RT_GUARD_TICKS)),
                        min_timer_deadline,
                    ]
                    .into_iter()
                    .flatten()
                    .min();
                    // O(rt_sibling_len) priority dispatch for co-process helpers of an
                    // active RT process (e.g. cyclictest main thread & newly spawned
                    // T:1..7 before they call sched_setscheduler): avoids O(400) scans
                    // that would trip RT_GUARD_TICKS under -icount and livelock T:1..7.
                    if rt_sibling_len > 0 {
                        for &slot in &rt_sibling_slots[..rt_sibling_len] {
                            let sidx = slot as usize;
                            let Some(t) = family.threads[sidx].as_ref() else {
                                continue;
                            };
                            if t.sched_priority == 0
                                && matches!(t.state, State::Ready)
                                && t.signals.pending_mask() == 0
                                && family.processes[t.proc_idx].as_ref().is_some_and(|p| {
                                    p.stopped_signal.is_none() && p.signals.pending_mask() == 0
                                })
                            {
                                fast_rt_selected = Some(sidx);
                                any_rt_waiters = true;
                                rt_dl_saved = preempt_dl;
                                #[cfg(feature = "disk-suite")]
                                crate::arch::watchdog::publish_alarm(preempt_dl, None);
                                break;
                            }
                        }
                    }
                    if fast_rt_selected.is_none()
                        && !rt_proc_ready
                        && !family.wait_event_dirty
                        && family.zombie_count == 0
                        && other_fast_turns < 8
                    {
                        // O(1) background SCHED_OTHER dispatch while RT threads sleep
                        // (e.g. hackbench 400 threads alongside cyclictest P:99): avoids
                        // 3x O(400) scans (~60 us) between RT wakeups and preempts
                        // `RT_GUARD_TICKS` before `rt_dl_min` so RT wakes on time.
                        let bound = family.thread_high;
                        if bound > 0 {
                            let start = cursor % bound;
                            for off in 0..bound {
                                let idx = (start + off) % bound;
                                let Some(t) = family.threads[idx].as_ref() else {
                                    continue;
                                };
                                if t.sched_priority == 0
                                    && matches!(t.state, State::Ready)
                                    && t.signals.pending_mask() == 0
                                    && family.processes[t.proc_idx].as_ref().is_some_and(|p| {
                                        p.stopped_signal.is_none() && p.signals.pending_mask() == 0
                                    })
                                {
                                    fast_rt_selected = Some(idx);
                                    cursor = idx + 1;
                                    other_fast_turns += 1;
                                    any_rt_waiters = true;
                                    rt_dl_saved = preempt_dl;
                                    #[cfg(feature = "disk-suite")]
                                    crate::arch::watchdog::publish_alarm(preempt_dl, None);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            if let Some(ridx) = fast_rt_selected {
                ridx
            } else {
                other_fast_turns = 0;
                direct_io_handoffs = 0;
                last_futex_woke = None;
                gensokyo::pipe::clear_io_wake_hint();
                if let Some(dl) = rt_dl_min {
                    rt_dl_saved = Some(dl.saturating_sub(RT_GUARD_TICKS));
                }
                if any_child_wait && family.wait_event_dirty {
                    family.wait_event_dirty = false;
                    family.wake_waiters();
                }
                if family.zombie_count > 0 {
                    family.reap_orphans();
                }
                // Complete timed sleeps and deliver default signals before the next
                // U entry. A fatal signal wins over reentry even when a sleep is due.
                #[cfg(feature = "disk-suite")]
                if any_timers {
                    any_timers = false;
                    min_timer_deadline = None;
                    for proc_i in 0..family.proc_high {
                        let mut due_sigs = [(0u8, 0i32); 8];
                        let mut due_len = 0usize;
                        if let Some(process) = family.processes[proc_i].as_mut() {
                            if process.zombie.is_none() {
                                if process.real_timer.take_due(now) {
                                    process.signals.raise_alarm();
                                }
                                while due_len < due_sigs.len() {
                                    if let Some(item) = process.posix_timers.take_due(now) {
                                        due_sigs[due_len] = item;
                                        due_len += 1;
                                    } else {
                                        break;
                                    }
                                }
                                if let Some(dl) = process.real_timer.deadline() {
                                    any_timers = true;
                                    min_timer_deadline =
                                        Some(min_timer_deadline.map_or(dl, |cur| cur.min(dl)));
                                }
                                if let Some(dl) = process.posix_timers.next_deadline() {
                                    any_timers = true;
                                    min_timer_deadline =
                                        Some(min_timer_deadline.map_or(dl, |cur| cur.min(dl)));
                                }
                            }
                        }
                        for &(sig, target_tid) in &due_sigs[..due_len] {
                            if target_tid > 0 {
                                if let Some(t) = family.threads.iter_mut().flatten().find(|t| {
                                    t.proc_idx == proc_i
                                        && i64::from(t.tid.get()) == i64::from(target_tid)
                                }) {
                                    let proc =
                                        family.processes[proc_i].as_ref().expect("timer proc");
                                    let _ =
                                        proc.signals.queue_thread_signal(&mut t.signals, sig, 0);
                                }
                            } else {
                                let blocked = family
                                    .threads
                                    .iter()
                                    .flatten()
                                    .filter(|t| t.proc_idx == proc_i)
                                    .all(|t| t.signals.is_blocked(sig));
                                if let Some(proc) = family.processes[proc_i].as_mut() {
                                    let _ = proc
                                        .signals
                                        .queue_termination_with_blocked(sig, 0, blocked);
                                }
                            }
                        }
                    }
                }
                let mut has_ipc_wait = false;
                let mut has_file_wait = false;
                let mut has_file_deadlines = false;
                let mut has_timed_waiters = false;
                let mut has_random_wait = false;
                let mut any_ready_in_scan = false;
                let mut any_rt_ready = false;
                let mut rt_earliest_deadline: Option<u64> = None;
                let mut rt_procs = [0u16; 8];
                let mut rt_procs_len = 0usize;
                any_waiters = false;
                let mut futex_waiters_scan = 0usize;
                let mut futex_bloom_scan = 0u64;
                any_child_wait = false;
                let mut rt_expired_mid_scan = false;
                for index in 0..family.thread_high {
                    if (index & 7) == 7
                        && !any_rt_ready
                        && rt_dl_saved.is_some_and(|dl| crate::arch::time::ticks() >= dl)
                    {
                        rt_expired_mid_scan = true;
                        break;
                    }
                    let signal = {
                        let Some(thread) = family.threads[index].as_mut() else {
                            continue;
                        };
                        if thread.sched_priority > 0 && rt_procs_len < rt_procs.len() {
                            let pidx = thread.proc_idx as u16;
                            if !rt_procs[..rt_procs_len].contains(&pidx) {
                                rt_procs[rt_procs_len] = pidx;
                                rt_procs_len += 1;
                            }
                        }
                        let process = family.processes[thread.proc_idx]
                            .as_mut()
                            .expect("live thread process");
                        match thread.state {
                            State::Ready => {}
                            State::ClockSleeping(sleep) => {
                                if now >= sleep.deadline {
                                    thread.state = State::Ready;
                                } else {
                                    any_waiters = true;
                                    has_timed_waiters = true;
                                    if thread.sched_priority > 0 {
                                        rt_earliest_deadline = Some(
                                            rt_earliest_deadline
                                                .map_or(sleep.deadline, |d| d.min(sleep.deadline)),
                                        );
                                    }
                                }
                            }
                            State::FutexWaiting { deadline, .. } => {
                                if deadline.is_some_and(|d| now >= d) {
                                    thread
                                        .context
                                        .as_mut()
                                        .expect("futex timeout continuation")
                                        .set_return((-110i64) as usize);
                                    thread.state = State::Ready;
                                } else if deadline.is_some() {
                                    any_waiters = true;
                                    has_timed_waiters = true;
                                }
                            }
                            State::IpcWaiting(..) => {
                                has_ipc_wait = true;
                                any_waiters = true;
                            }
                            State::FileWaiting(_, deadline) => {
                                has_file_wait = true;
                                if deadline.is_some() {
                                    has_file_deadlines = true;
                                }
                                any_waiters = true;
                            }
                            State::RandomWaiting(_) => {
                                has_random_wait = true;
                                any_waiters = true;
                            }
                            State::Polling { .. }
                            | State::SignalWaiting(_)
                            | State::SignalSuspending { .. } => {
                                any_waiters = true;
                                has_timed_waiters = true;
                            }
                            State::Waiting(_) => {
                                any_child_wait = true;
                            }
                        }
                        if matches!(thread.state, State::SignalWaiting(_)) {
                            thread.complete_signal_wait(process, now);
                        }
                        let is_polling = matches!(thread.state, State::Polling { .. });
                        let has_sig = process.signals.pending_mask() != 0
                            || thread.signals.pending_mask() != 0;
                        if is_polling || has_sig {
                            // Guard expensive `check_poll_ready` (up to 20 fds +
                            // user copies per `hackbench` worker) against crossing
                            // an imminent RT wakeup deadline.
                            if is_polling
                                && !any_rt_ready
                                && rt_dl_saved.is_some_and(|dl| crate::arch::time::ticks() >= dl)
                            {
                                rt_expired_mid_scan = true;
                                None
                            } else {
                                // Linux poll gives a ready descriptor priority over an
                                // interrupted result. A signal still runs before U entry.
                                let space = process.space.as_mut().expect("live poll/signal space");
                                if is_polling {
                                    let files = process.files.as_ref().expect("polling files");
                                    thread.check_poll_ready(files, space, now);
                                }
                                let sig = if has_sig {
                                    thread.deliver_pending(&mut process.signals, space, now)
                                } else {
                                    None
                                };
                                if has_sig
                                    && sig.is_none()
                                    && process.stopped_signal.is_none()
                                    && process
                                        .signals
                                        .take_default_stop_for(&mut thread.signals)
                                        .is_some_and(|stop_sig| {
                                            process.stopped_signal = Some(stop_sig);
                                            process.stop_unreported = true;
                                            process.continued_unreported = false;
                                            true
                                        })
                                {
                                    Some(0u8)
                                } else if sig.is_none()
                                    && matches!(thread.state, State::Polling { timeout: Some(t), .. } if now >= t.deadline)
                                {
                                    thread.finish_poll(space, Ok(0), now);
                                    // Restoring the old mask can make an earlier signal
                                    // deliverable. Its handler must see the timeout's 0.
                                    thread.deliver_pending(&mut process.signals, space, now)
                                } else {
                                    sig
                                }
                            }
                        } else {
                            None
                        }
                    };
                    if rt_expired_mid_scan {
                        break;
                    }
                    if signal.is_none() {
                        if let Some(t) = family.threads[index].as_ref() {
                            if let State::FutexWaiting { key, .. } = &t.state {
                                futex_waiters_scan += 1;
                                futex_bloom_scan |= Family::futex_bloom_mask(key);
                            } else if matches!(t.state, State::Ready) {
                                any_ready_in_scan = true;
                                if t.sched_priority > 0
                                    && family.processes[t.proc_idx]
                                        .as_ref()
                                        .is_some_and(|p| p.stopped_signal.is_none())
                                {
                                    any_rt_ready = true;
                                }
                            }
                        }
                    }
                    if let Some(0) = signal {
                        family.wake_waiters();
                    } else if let Some(signal) = signal {
                        let proc_idx = family.threads[index]
                            .as_ref()
                            .expect("signaled thread")
                            .proc_idx;
                        family.stop_process(proc_idx, Some(index), UserEnd::Signaled(signal));
                    }
                }
                if rt_expired_mid_scan {
                    continue;
                }
                family.futex_waiter_count = futex_waiters_scan;
                family.futex_waiter_bloom = futex_bloom_scan;
                // Retry owned blocking SysV IPC requests on the kernel root.
                if has_ipc_wait && !any_rt_ready {
                    for index in 0..family.thread_high {
                        let pending =
                            family.threads[index]
                                .as_ref()
                                .and_then(|thread| match thread.state {
                                    State::IpcWaiting(request, deadline) => {
                                        Some((thread.proc_idx, request, deadline))
                                    }
                                    _ => None,
                                });
                        if let Some((proc_idx, request, deadline)) = pending {
                            let timed_out = deadline.is_some_and(|dl| now >= dl);
                            let result = if timed_out {
                                Some(-11i64) // EAGAIN on semtimedop timeout
                            } else {
                                let a = request.args;
                                let proc = family.processes[proc_idx].as_mut().unwrap();
                                let pid = proc.tgid.get() as i32;
                                let uid = proc.cred.euid;
                                let gid = proc.cred.egid;
                                let now_sec = crate::wall_clock::now().map_or(0, |(s, _)| s);
                                let space = proc.space.as_mut().expect("live space");
                                match request.number {
                                    crate::syscall::SYS_MSGSND => {
                                        if !family.msg.has_id(a[0] as u32 as i32) {
                                            Some(gensokyo::sysv_ipc::removed_errno())
                                        } else {
                                            match family.msg.msgsnd(
                                                a[0] as u32 as i32,
                                                a[1],
                                                a[2],
                                                a[3] as u32 as i32,
                                                pid,
                                                uid,
                                                gid,
                                                now_sec,
                                                space,
                                            ) {
                                                gensokyo::sysv_ipc::IpcOutcome::Done(v) => Some(v),
                                                gensokyo::sysv_ipc::IpcOutcome::Block => None,
                                            }
                                        }
                                    }
                                    crate::syscall::SYS_MSGRCV => {
                                        if !family.msg.has_id(a[0] as u32 as i32) {
                                            Some(gensokyo::sysv_ipc::removed_errno())
                                        } else {
                                            match family.msg.msgrcv(
                                                a[0] as u32 as i32,
                                                a[1],
                                                a[2],
                                                a[3] as i64,
                                                a[4] as u32 as i32,
                                                pid,
                                                uid,
                                                gid,
                                                now_sec,
                                                space,
                                            ) {
                                                gensokyo::sysv_ipc::IpcOutcome::Done(v) => Some(v),
                                                gensokyo::sysv_ipc::IpcOutcome::Block => None,
                                            }
                                        }
                                    }
                                    crate::syscall::SYS_SEMOP | crate::syscall::SYS_SEMTIMEDOP => {
                                        if !family.sem.has_id(a[0] as u32 as i32) {
                                            Some(gensokyo::sysv_ipc::removed_errno())
                                        } else {
                                            match family.sem.semop(
                                                a[0] as u32 as i32,
                                                a[1],
                                                a[2],
                                                pid,
                                                uid,
                                                gid,
                                                now_sec,
                                                space,
                                            ) {
                                                gensokyo::sysv_ipc::IpcOutcome::Done(v) => Some(v),
                                                gensokyo::sysv_ipc::IpcOutcome::Block => None,
                                            }
                                        }
                                    }
                                    _ => Some(-38),
                                }
                            };
                            if let Some(value) = result {
                                let thread =
                                    family.threads[index].as_mut().expect("ipc retry thread");
                                thread
                                    .context
                                    .as_mut()
                                    .expect("saved ipc context")
                                    .set_return(value as usize);
                                thread.state = State::Ready;
                            }
                        }
                    }
                }
                // Retry owned blocking file requests on the kernel root.
                // Skip completely if an RT thread is already runnable, and bound
                // retries while an RT thread is sleeping so non-preemptible S-mode
                // work cannot delay an impending RT wakeup.
                let mut file_woke: Option<usize> = None;
                if has_file_wait && !any_rt_ready {
                    let mut serviced_under_rt = 0usize;
                    let bound = family.thread_high;
                    let start = if bound > 0 { cursor % bound } else { 0 };
                    for offset in 0..bound {
                        let index = (start + offset) % bound;
                        // Check periodically even through empty slots, and again
                        // before servicing any ready request. Avoid an emulated
                        // clock read per blocked descriptor on large run queues.
                        if rt_earliest_deadline.is_some_and(|dl| {
                            if offset & 7 == 0
                                && crate::arch::time::ticks().saturating_add(RT_GUARD_TICKS) >= dl
                            {
                                rt_expired_mid_scan = true;
                                return true;
                            }
                            serviced_under_rt >= 2
                        }) {
                            break;
                        }
                        let request =
                            family.threads[index]
                                .as_ref()
                                .and_then(|thread| match thread.state {
                                    State::FileWaiting(request, deadline) => {
                                        Some((thread.proc_idx, request, deadline))
                                    }
                                    _ => None,
                                });
                        if let Some((proc_idx, request, deadline)) = request {
                            let ready = deadline.is_some_and(|d| now >= d)
                                || family.processes[proc_idx]
                                    .as_ref()
                                    .and_then(|p| p.files.as_ref())
                                    .is_none_or(|f| f.is_file_wait_ready(request));
                            if !ready {
                                continue;
                            }
                            let started = crate::arch::time::ticks();
                            if rt_earliest_deadline
                                .is_some_and(|dl| started.saturating_add(RT_GUARD_TICKS) >= dl)
                            {
                                rt_expired_mid_scan = true;
                                break;
                            }
                            serviced_under_rt += 1;
                            family.service_file(index, &open_files, &mut filesystem, request, true);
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
                                if file_woke.is_none()
                                    && family.threads[index]
                                        .as_ref()
                                        .is_some_and(|t| matches!(t.state, State::Ready))
                                    && family.processes[proc_idx]
                                        .as_ref()
                                        .is_some_and(|p| p.stopped_signal.is_none())
                                {
                                    file_woke = Some(index);
                                    // Direct pipe/socket ring handoff: when no other
                                    // thread is runnable and no timed file waits exist,
                                    // stop scanning immediately and dispatch `index`.
                                    if !any_ready_in_scan
                                        && !has_file_deadlines
                                        && !has_ipc_wait
                                        && !has_random_wait
                                        && rt_earliest_deadline.is_none()
                                        && rt_len == 0
                                        && !any_timers
                                    {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                if rt_expired_mid_scan {
                    continue;
                }
                family.futex_waiter_count = futex_waiters_scan;
                family.futex_waiter_bloom = futex_bloom_scan;
                if has_random_wait && !any_rt_ready {
                    for index in 0..family.thread_high {
                        let request =
                            family.threads[index]
                                .as_ref()
                                .and_then(|thread| match thread.state {
                                    State::RandomWaiting(r) => Some((thread.proc_idx, r)),
                                    _ => None,
                                });
                        if let Some((proc_idx, request)) = request {
                            let started = crate::arch::time::ticks();
                            family.service_random(index, request);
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
                }
                if family.proc_high == 0 {
                    break;
                }
                // Single fused pass over active threads for priority selection,
                // runnable count, RT waiter detection, and earliest wake deadline.
                let bound = family.thread_high;
                // A fatal signal delivered after reap_orphans can retire the
                // last thread while its zombie still holds a process slot.
                // Re-enter the reap pass before computing a circular index.
                if bound == 0 {
                    continue;
                }
                let start = cursor % bound;
                let mut best_prio = i32::MIN;
                let mut selected: Option<usize> = None;
                let mut ready_count = 0usize;
                let mut rt_waiter = false;
                #[cfg(feature = "disk-suite")]
                let mut waiter_earliest: Option<u64> = None;
                let direct_handoff = file_woke.filter(|_| {
                    !any_ready_in_scan
                        && !has_file_deadlines
                        && !has_timed_waiters
                        && !has_ipc_wait
                        && !has_random_wait
                        && rt_earliest_deadline.is_none()
                        && rt_len == 0
                        && !any_timers
                });
                if let Some(woke) = direct_handoff {
                    selected = Some(woke);
                    ready_count = 1;
                    rt_sibling_len = 0;
                    rt_proc_ready = false;
                } else {
                    rt_len = 0;
                    rt_overflow = false;
                    rt_sibling_len = 0;
                    rt_proc_ready = false;
                    for offset in 0..bound {
                        let idx = (start + offset) % bound;
                        let Some(thread) = family.threads[idx].as_ref() else {
                            continue;
                        };
                        let in_rt_proc = rt_procs_len > 0
                            && rt_procs[..rt_procs_len].contains(&(thread.proc_idx as u16));
                        if thread.sched_priority > 0 {
                            if rt_len < rt_slots.len() {
                                rt_slots[rt_len] = idx as u16;
                                rt_len += 1;
                            } else {
                                rt_overflow = true;
                            }
                        } else if in_rt_proc && rt_sibling_len < rt_sibling_slots.len() {
                            rt_sibling_slots[rt_sibling_len] = idx as u16;
                            rt_sibling_len += 1;
                        }
                        if matches!(thread.state, State::Ready) {
                            ready_count += 1;
                            if in_rt_proc && thread.sched_priority == 0 {
                                rt_proc_ready = true;
                            }
                            let eff_prio = if thread.sched_priority > 0 {
                                thread.sched_priority + 1
                            } else if in_rt_proc || (!thread.started && startup_turns < 4) {
                                // Co-process threads of an active RT process (e.g.
                                // cyclictest spawning/joining sibling RT workers) and
                                // newly spawned contended threads run ahead of
                                // SCHED_OTHER background stress while staying strictly
                                // below all RT priorities.
                                1
                            } else {
                                0
                            };
                            if family.processes[thread.proc_idx]
                                .as_ref()
                                .is_some_and(|p| p.stopped_signal.is_none())
                                && eff_prio > best_prio
                            {
                                best_prio = eff_prio;
                                selected = Some(idx);
                            }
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
                                    waiter_earliest =
                                        Some(waiter_earliest.map_or(d, |cur| cur.min(d)));
                                }
                            }
                        }
                    }
                }
                let Some(index) = selected else {
                    // Every thread can be blocked. Kernel IRQs stay disabled, so poll
                    // wait conditions, sleep deadlines and the budget at the loop head.
                    core::hint::spin_loop();
                    continue;
                };
                // A long waiter scan may cross an RT deadline or enter its guard
                // window. Re-enter selection before restoring a background context
                // (`best_prio == 1` RT co-process helpers only yield if already due).
                if best_prio <= 1
                    && rt_earliest_deadline.is_some_and(|dl| {
                        let guard = if best_prio == 0 { RT_GUARD_TICKS } else { 0 };
                        crate::arch::time::ticks().saturating_add(guard) >= dl
                    })
                {
                    continue;
                }
                ready_snapshot = ready_count;
                any_rt_waiters = any_waiters && rt_waiter;
                let rt_preempt_dl = if best_prio <= 1 {
                    rt_earliest_deadline.map(|dl| dl.saturating_sub(RT_GUARD_TICKS))
                } else {
                    rt_earliest_deadline
                };
                rt_dl_saved = rt_preempt_dl;
                #[cfg(feature = "disk-suite")]
                {
                    // The due-timer pass above already folded both timer classes
                    // over all live processes. No user call can rearm one between
                    // that pass and dispatch. An intervening exit can only cause
                    // a harmless early wakeup.
                    let timer_earliest = min_timer_deadline;
                    // Cache the global preemption slice deadline so rapid thread
                    // handoffs do not reprogram the hardware timer (SBI ecall on
                    // RV64 / CSR_TCFG on LA64) on every switch, while ensuring a
                    // newly scheduled worker always has at least half a quantum left.
                    let slice_deadline = if ready_count > 1 {
                        let half_quantum = slice_quantum.map_or(0, |q| q / 2);
                        let need_new = active_slice_deadline.is_none_or(|d| {
                            now >= d
                                || (last_slice_thread != Some(index)
                                    && d.saturating_sub(now) < half_quantum)
                        });
                        if need_new {
                            active_slice_deadline = slice_quantum.map(|q| now.saturating_add(q));
                            last_slice_thread = Some(index);
                        }
                        active_slice_deadline
                    } else {
                        active_slice_deadline = None;
                        last_slice_thread = None;
                        None
                    };
                    let earliest = [
                        timer_earliest,
                        waiter_earliest,
                        slice_deadline,
                        rt_preempt_dl,
                    ]
                    .into_iter()
                    .flatten()
                    .min();
                    let current_thread = family.threads[index].as_ref().expect("ready thread");
                    let current_proc = family.processes[current_thread.proc_idx]
                        .as_ref()
                        .expect("ready thread process");
                    let current_fatal = if any_timers {
                        current_proc.real_timer.deadline().filter(|_| {
                            current_proc
                                .signals
                                .alarm_terminates_for(&current_thread.signals)
                        })
                    } else {
                        None
                    };
                    crate::arch::watchdog::publish_alarm(earliest, current_fatal);
                }
                index
            }
        };
        let (
            space_pointer,
            files_pointer,
            signals_pointer,
            thread_signals_pointer,
            thread_state_pointer,
            signal_frames_pointer,
            altstack_flags,
            single_threaded,
            context_ptr,
            is_fresh_entry,
            mut proc_idx,
            mut tgid,
            mut tid,
            mut current_prio,
            mut was_started,
            current_nofile,
        ) = {
            let thread = family.threads[index].as_mut().expect("ready thread");
            let is_fresh_entry = thread.context.is_none();
            let context_ptr = thread.context.get_or_insert(UserContext::ZERO) as *mut UserContext;
            let was_started = thread.started;
            let process = family.processes[thread.proc_idx]
                .as_mut()
                .expect("ready process");
            assert!(!is_fresh_entry || (!thread.started && process.tgid == root));
            if thread.sched_priority == 0 {
                startup_turns = if was_started {
                    0
                } else {
                    (startup_turns + 1).min(4)
                };
            }
            thread.started = true;
            let nofile = process.nofile.soft();
            let single_threaded = process.live_threads == 1;
            let altstack_flags = thread.altstack_flags;
            let files = process.files.as_mut().expect("ready files");
            if process.cred_dirty {
                let fsize_limit = process
                    .extra_limits
                    .as_ref()
                    .map_or(u64::MAX, |l| l.fsize.soft);
                let fs_cred = crate::file::FsCred {
                    uid: process.cred.ruid,
                    euid: process.cred.euid,
                    fsuid: process.cred.fsuid,
                    gid: process.cred.rgid,
                    egid: process.cred.egid,
                    fsgid: process.cred.fsgid,
                    cap_sys_resource: (process.cred.cap_effective & (1u64 << 24)) != 0,
                    cap_dac_read_search: (process.cred.cap_effective & (1u64 << 2)) != 0,
                    cap_net_bind_service: (process.cred.cap_effective & (1u64 << 10)) != 0,
                };
                files.set_cred(fs_cred, fsize_limit);
                process.cred_dirty = false;
            }
            (
                process.space.as_mut().expect("ready space") as *mut UserAddressSpace<'_, '_>,
                files as *mut crate::file::Files<'_>,
                &mut process.signals as *mut gensokyo::task::signal::SignalState,
                &mut thread.signals as *mut gensokyo::task::signal::ThreadSignals,
                &mut thread.thread as *mut gensokyo::task::thread::ThreadState,
                &mut thread.signal_frames as *mut [usize; 4],
                altstack_flags,
                single_threaded,
                context_ptr,
                is_fresh_entry,
                thread.proc_idx,
                process.tgid,
                thread.tid,
                thread.sched_priority,
                was_started,
                nofile,
            )
        };
        let current_ppid = if !cpu_active {
            let id_slot = &mut id_cache[proc_idx & 127];
            let base_identity = match *id_slot {
                Some((gen, pid, id)) if gen == family.identity_gen && pid == tgid.get() => id,
                _ => {
                    let id = *family
                        .table
                        .lookup(tgid)
                        .expect("reserved running identity");
                    *id_slot = Some((family.identity_gen, tgid.get(), id));
                    id
                }
            };
            let identity = base_identity.with_tid(tid);
            let ppid = identity.parent().map_or(0, ProcessId::get);
            gensokyo::task::current::publish(identity);
            if let Some(stamp) = handoff_stamp.take() {
                crate::cpu::begin_user_at(stamp);
            } else {
                crate::cpu::begin();
            }
            cpu_active = true;
            ppid
        } else {
            handoff_stamp = None;
            gensokyo::task::current::identity()
                .and_then(|id| id.parent())
                .map_or(0, ProcessId::get)
        };
        // SAFETY: slots do not mutate while U runs, space/files/fs/context stay
        // live, the single hart is in non-interruptible S mode, and both
        // `FastFileGuard` and `ActiveRoots` clear all active borrows before
        // `run_family` resumes touching `family` or `filesystem`.
        const CALL_QUANTUM_SHARED_RT: usize = 896;
        let has_rt = rt_len > 0 || any_rt_waiters;
        let quantum_limit = if ready_snapshot > 8 {
            CALL_QUANTUM_CONTENDED
        } else if ready_snapshot > 2 {
            if has_rt {
                CALL_QUANTUM_SHARED_RT
            } else {
                CALL_QUANTUM_SHARED
            }
        } else if ready_snapshot == 2 {
            CALL_QUANTUM_PAIR
        } else if any_waiters {
            CALL_QUANTUM_SINGLE
        } else {
            CALL_QUANTUM_SOLO
        };
        let remaining = quantum_limit.saturating_sub(completed_calls);
        // When RT threads are sleeping, bound SCHED_OTHER fast batching with an
        // explicit `rt_deadline` check on every fast/express syscall so background
        // stress neither thrashes the O(N) scheduler every call nor overruns an RT wakeup.
        let (fast_budget, slice_rt_deadline) = if any_rt_waiters && current_prio == 0 {
            if let Some(dl) = rt_dl_saved {
                if crate::arch::time::ticks() >= dl {
                    continue;
                }
                (remaining.min(4), dl)
            } else {
                (0, 0)
            }
        } else {
            (remaining, 0)
        };
        let locks_empty = family.locks.is_empty();
        // SAFETY: `files_pointer` points to the active process's `Files` while
        // `run_family` has exclusive access before entering user mode.
        let (no_hooks, no_specials) = unsafe {
            (
                !(*files_pointer).has_fast_io_hooks(),
                !(*files_pointer).has_fast_specials(),
            )
        };
        // Regular RAM-file express I/O (~0.8 us/call) charges 1 unit under
        // `CALL_QUANTUM_SHARED` (3072 when no RT tasks exist; 896 when RT tasks
        // exist to keep `cyclictest` preemption tight), while heavier syscalls
        // charge 48 (or 14 under RT) so both preserve exact 64-call fairness.
        let shared_heavy_cost = if ready_snapshot > 2 && ready_snapshot <= 8 {
            if has_rt {
                14
            } else {
                48
            }
        } else {
            1
        };
        let mut fast_fs_view = filesystem_view(&mut filesystem);
        let can_direct_switch = rt_len == 0
            && !any_rt_waiters
            && !family.wait_event_dirty
            && ready_snapshot <= 1
            && !is_fresh_entry
            && fast_budget > 0;
        let can_thread_ops = rt_len == 0
            && !any_rt_waiters
            && !any_waiters
            && !any_timers
            && !family.wait_event_dirty
            && family.zombie_count == 0
            && !is_fresh_entry
            && fast_budget > 0;
        let can_futex_switch = can_thread_ops && !single_threaded;
        let mut switch_state = DirectSwitchState {
            family: (&mut family as *mut Family<'_, '_, '_, '_>).cast(),
            family_gen,
            id_cache: &mut id_cache as *mut _,
            pipe_read_cache: &mut pipe_read_cache as *mut _,
            bulk_pipe_cache: &mut bulk_pipe_cache as *mut _,
            bulk_ready_peer: None,
            current_idx: index,
            cursor,
            direct_io_handoffs,
            handoff_limit: 1024,
            futex_handoffs: 0,
            futex_handoff_limit: 1024,
            quantum_limit,
            min_timer_deadline: if any_timers { min_timer_deadline } else { None },
            #[cfg(feature = "disk-suite")]
            slice_deadline: active_slice_deadline,
            #[cfg(feature = "disk-suite")]
            slice_quantum,
            last_futex_woke,
            ready_delta: 0,
            allow_pipe_switch: can_direct_switch,
            allow_futex_switch: can_futex_switch,
            allow_thread_ops: can_thread_ops,
        };
        let sp_hint = if !is_fresh_entry {
            // SAFETY: `context_ptr` points to the live running thread's `UserContext`.
            unsafe { (*context_ptr).stack_pointer() }
        } else {
            entry.stack
        };
        let (event, fast_consumed, fast_pre_wait) = {
            let fast_guard = unsafe {
                FastFileGuard::arm(
                    files_pointer,
                    &open_files,
                    &mut fast_fs_view as *mut _,
                    &mut ext4_cache as *mut _,
                    space_pointer,
                    signals_pointer,
                    thread_signals_pointer,
                    thread_state_pointer,
                    signal_frames_pointer,
                    tgid.get(),
                    current_ppid,
                    tid.get(),
                    index as u16,
                    altstack_flags,
                    single_threaded,
                    current_nofile,
                    locks_empty,
                    fast_budget,
                    !any_waiters,
                    ready_snapshot <= 1 && any_waiters,
                    no_hooks,
                    no_specials,
                    shared_heavy_cost,
                    slice_rt_deadline,
                    family.futex_waiter_bloom,
                    sp_hint,
                )
            };
            let _switch_guard = if can_direct_switch || can_thread_ops {
                Some(unsafe { DirectSwitchGuard::arm(&mut switch_state as *mut _) })
            } else {
                None
            };
            let slice_t0 = crate::perf_prof::now();
            crate::perf_prof::record_sched(slice_t0.wrapping_sub(sched_t0));
            let ev = if !is_fresh_entry {
                unsafe {
                    let fam = &mut *switch_state.family;
                    fam.resumptions = fam.resumptions.saturating_add(1);
                    fam.active_roots.resume_user(space_pointer, context_ptr)
                }
            } else {
                unsafe {
                    let fam = &*switch_state.family;
                    fam.active_roots.enter_user_slice(
                        space_pointer,
                        context_ptr,
                        entry.pc,
                        entry.stack,
                        0,
                    )
                }
            };
            crate::perf_prof::record_slice(crate::perf_prof::now().wrapping_sub(slice_t0));
            let consumed = fast_budget.saturating_sub(fast_guard.remaining_budget());
            let pre_wait = fast_guard.take_pre_wait();
            (ev, consumed, pre_wait)
        };
        direct_io_handoffs = switch_state.direct_io_handoffs;
        if switch_state.ready_delta != 0 {
            ready_snapshot = ready_snapshot.saturating_add_signed(switch_state.ready_delta);
        }
        if can_thread_ops {
            last_futex_woke = switch_state.last_futex_woke;
            #[cfg(feature = "disk-suite")]
            {
                active_slice_deadline = switch_state.slice_deadline;
            }
        }
        if switch_state.current_idx != index {
            index = switch_state.current_idx;
            let switched = family.threads[index].as_ref().expect("switched thread");
            let switched_proc = family.processes[switched.proc_idx]
                .as_ref()
                .expect("switched process");
            proc_idx = switched.proc_idx;
            tgid = switched_proc.tgid;
            tid = switched.tid;
            current_prio = switched.sched_priority;
            was_started = switched.started;
            cursor = switch_state.cursor;
        }
        let (prof_evt_kind, prof_slow_nr) = match &event {
            UserEvent::File { request, .. } => (
                Some(crate::perf_prof::EventKind::File),
                Some(request.number),
            ),
            UserEvent::Memory { request, .. } => (
                Some(crate::perf_prof::EventKind::Memory),
                Some(request.number),
            ),
            UserEvent::PageFault { .. } => {
                (Some(crate::perf_prof::EventKind::PageFaultOther), None)
            }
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
        };
        let event_t0 = crate::perf_prof::now();
        let fast_continue_event = matches!(
            event,
            UserEvent::File { .. } | UserEvent::Memory { .. } | UserEvent::PageFault { .. }
        );
        let keep_identity_on_self_resume = fast_continue_event
            || matches!(
                &event,
                UserEvent::Thread { request } if request.number == crate::syscall::SYS_FUTEX
            )
            || matches!(
                &event,
                UserEvent::Fork { flags, .. } if flags & crate::syscall::CLONE_THREAD != 0
            );
        if !keep_identity_on_self_resume {
            user_identity_clear();
        }
        // `nanosleep`/`clock_nanosleep` only parks the caller and never alters
        // `rt_slots`, zombies, or pipe/socket waiters; keep `other_fast_turns`
        // so RT wakeups do not force a ~150 us O(N) full scan every cycle.
        if !fast_continue_event
            && !matches!(event, UserEvent::Yielded)
            && !matches!(
                &event,
                UserEvent::Thread { request }
                    if matches!(
                        request.number,
                        crate::syscall::SYS_NANOSLEEP | crate::syscall::SYS_CLOCK_NANOSLEEP
                    )
            )
        {
            other_fast_turns = 16;
        }
        // Under heavy contention a thread creator keeps only the remainder of
        // its existing quantum so spawned RT setup threads and RT wakeups run
        // promptly; on lightly loaded workloads keep normal clone scheduling.
        let keep_slice_cursor = matches!(&event, UserEvent::Fork { flags, .. }
            if flags & crate::syscall::CLONE_THREAD != 0 && family.thread_high > 32)
            || fast_continue_event
            || matches!(
                event,
                UserEvent::Process { .. } | UserEvent::Thread { .. } | UserEvent::Signal { .. }
            );
        match event {
            UserEvent::Process { request } => {
                let [a0, a1, a2] = request.args;
                let value = match request.number {
                    129 => family.kill(tgid, a0, a1),
                    crate::syscall::SYS_TKILL => family.tkill(tgid, None, a0, a1),
                    crate::syscall::SYS_TGKILL => family.tkill(tgid, Some(a0), a1, a2),
                    154 => {
                        let rc = family.table.setpgid(tgid, a0, a1).map_or_else(|e| e, |_| 0);
                        if rc == 0 {
                            family.identity_gen = family.identity_gen.wrapping_add(1);
                        }
                        rc
                    }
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
                    157 => {
                        let rc = family
                            .table
                            .setsid(tgid)
                            .map_or_else(|e| e, |p| i64::from(p.get()));
                        if rc > 0 {
                            family.identity_gen = family.identity_gen.wrapping_add(1);
                        }
                        rc
                    }
                    _ => unreachable!("decoded process request"),
                };
                if let Some(caller) = family.threads[index].as_mut() {
                    caller
                        .context
                        .as_mut()
                        .expect("process continuation")
                        .set_return(value as usize);
                }
            }
            UserEvent::Thread { request }
                if matches!(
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
                family.threads[index]
                    .as_mut()
                    .expect("sleep caller")
                    .context
                    .as_mut()
                    .expect("sleep context")
                    .set_return(value as usize);
            }
            UserEvent::Thread { request }
                if matches!(request.number, 221 | crate::syscall::SYS_EXECVEAT) =>
            {
                const AT_SYMLINK_NOFOLLOW: u32 = 0x100;
                const AT_EMPTY_PATH: u32 = 0x1000;
                let (dirfd, path_ptr, argv_ptr, envp_ptr, flags) =
                    if request.number == crate::syscall::SYS_EXECVEAT {
                        (
                            request.args[0] as u32 as i32,
                            request.args[1],
                            request.args[2],
                            request.args[3],
                            request.args[4] as u32,
                        )
                    } else {
                        (
                            -100i32,
                            request.args[0],
                            request.args[1],
                            request.args[2],
                            0u32,
                        )
                    };
                let pre_input = if flags & !(AT_SYMLINK_NOFOLLOW | AT_EMPTY_PATH) != 0 {
                    Err(-22)
                } else {
                    let process = family.processes[proc_idx].as_ref().expect("exec process");
                    gensokyo::exec::Input::capture_at(
                        process.space.as_ref().expect("old mm"),
                        path_ptr,
                        argv_ptr,
                        envp_ptr,
                        flags & AT_EMPTY_PATH != 0,
                    )
                };
                let needs_proc = pre_input.as_ref().is_ok_and(|inp| {
                    inp.path.starts_with(b"/proc")
                        || (inp.path.is_empty() && flags & AT_EMPTY_PATH != 0)
                        || dirfd != -100
                        || (!inp.path.starts_with(b"/")
                            && family.processes[proc_idx]
                                .as_ref()
                                .and_then(|p| p.files.as_ref())
                                .is_some_and(|f| f.cwd_is_proc()))
                });
                if needs_proc {
                    family.refresh_proc(&mut filesystem, Some(tgid.get()));
                }
                let mut view = filesystem_view(&mut filesystem);
                let replacement = {
                    let process = family.processes[proc_idx].as_ref().expect("exec process");
                    let caller_euid = process.cred.euid;
                    let caller_egid = process.cred.egid;
                    (|| {
                        let mut input = pre_input?;
                        let files = process.files.as_ref().expect("exec files");
                        let path = if input.path.is_empty() && flags & AT_EMPTY_PATH != 0 {
                            let (fd_path, is_symlink) = files.fd_exec_path(dirfd)?;
                            if is_symlink && flags & AT_SYMLINK_NOFOLLOW != 0 {
                                return Err(-40);
                            }
                            fd_path
                        } else {
                            let resolved = files.resolve_path(
                                &mut view,
                                gensokyo::exec::copy_bytes(&input.path)?,
                                dirfd,
                            )?;
                            if flags & AT_SYMLINK_NOFOLLOW != 0 {
                                if let Some(fs) = view.as_deref_mut() {
                                    let target = fs
                                        .lookup_nofollow(&resolved)
                                        .map_err(crate::file::fs_error)?;
                                    if target.is_symlink() {
                                        return Err(-40);
                                    }
                                }
                            }
                            resolved
                        };
                        let (node, file_len, exec_path) = resolve_exec_image(
                            &mut view,
                            files,
                            &path,
                            tgid.get(),
                            &process.exec_path,
                            &mut input,
                            (caller_euid, caller_egid),
                        )?;
                        if let Some(fs) = view.as_deref_mut() {
                            if let Ok((dev, meta)) = fs.metadata(&node) {
                                let busy = family.processes[..family.proc_high]
                                    .iter()
                                    .flatten()
                                    .any(|p| {
                                        p.zombie.is_none()
                                            && p.files.as_ref().is_some_and(|f| {
                                                f.has_open_writer(fs, dev, meta.inode)
                                            })
                                    });
                                if busy {
                                    return Err(-26); // ETXTBSY
                                }
                            }
                        }
                        let exec_name = if input.path.is_empty() {
                            exec_path.as_slice()
                        } else {
                            input.path.as_slice()
                        };
                        let options = crate::user_elf::RunOptions::named(exec_name);
                        let exec_cache = if matches!(node, crate::file::Node::Disk(_)) {
                            ensure_ext4_cache(&mut ext4_cache)
                        } else {
                            None
                        };
                        crate::user_elf::prepare_image(
                            pool,
                            ram,
                            kernel,
                            crate::user_elf::ImageSource::File { node, file_len },
                            &options,
                            &mut view,
                            exec_cache,
                            Some(&input),
                        )
                        .map_err(exec_load_error)
                        .map(|image| (image, ProcComm::from_path(&exec_path), exec_path))
                    })()
                };
                match replacement {
                    Err(error) => {
                        family.threads[index]
                            .as_mut()
                            .expect("exec thread")
                            .context
                            .as_mut()
                            .expect("exec context")
                            .set_return(error as usize);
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
                        #[cfg(feature = "disk-suite")]
                        process.posix_timers.clear();
                        let mut old_shm = core::mem::take(&mut process.shm_attaches);
                        family
                            .shm
                            .detach_all(&mut old_shm, tgid.get() as i32, shm_now_secs());
                        family.table.mark_exec(tgid);
                    }
                }
            }
            UserEvent::Thread { request } if request.number == crate::syscall::SYS_FUTEX => {
                let (woke, woke_count) = family.service_futex(index, request);
                if woke_count > 0 {
                    ready_snapshot = ready_snapshot.saturating_add(woke_count);
                    last_futex_woke = if woke_count == 1 { woke } else { None };
                }
                let blocked_untimed = family.threads[index]
                    .as_ref()
                    .is_some_and(|t| matches!(t.state, State::FutexWaiting { deadline: None, .. }));
                let blocked_any = blocked_untimed
                    || family.threads[index]
                        .as_ref()
                        .is_some_and(|t| matches!(t.state, State::FutexWaiting { .. }));
                if blocked_any {
                    ready_snapshot = ready_snapshot.saturating_sub(1);
                    if !blocked_untimed {
                        any_waiters = true;
                    }
                }
                if blocked_untimed
                    && rt_len == 0
                    && !any_waiters
                    && !any_timers
                    && (1..=32).contains(&ready_snapshot)
                    && !family.wait_event_dirty
                    && family.zombie_count == 0
                    && family.thread_high > 0
                {
                    let handoff = last_futex_woke
                        .take()
                        .filter(|&target_idx| {
                            target_idx != index
                                && target_idx < family.thread_high
                                && family.threads[target_idx].as_ref().is_some_and(|t| {
                                    matches!(t.state, State::Ready)
                                        && t.signals.pending_mask() == 0
                                        && family.processes[t.proc_idx].as_ref().is_some_and(|p| {
                                            p.stopped_signal.is_none()
                                                && p.signals.pending_mask() == 0
                                        })
                                })
                        })
                        .or_else(|| {
                            let bound = family.thread_high;
                            let start = cursor % bound;
                            (0..bound).find_map(|off| {
                                let cand = (start + off) % bound;
                                (cand != index
                                    && family.threads[cand].as_ref().is_some_and(|t| {
                                        matches!(t.state, State::Ready)
                                            && t.signals.pending_mask() == 0
                                            && family.processes[t.proc_idx].as_ref().is_some_and(
                                                |p| {
                                                    p.stopped_signal.is_none()
                                                        && p.signals.pending_mask() == 0
                                                },
                                            )
                                    }))
                                .then_some(cand)
                            })
                        });
                    if let Some(target_idx) = handoff {
                        #[cfg(feature = "disk-suite")]
                        if ready_snapshot > 1 && active_slice_deadline.is_none() {
                            let now = crate::arch::time::ticks();
                            active_slice_deadline = slice_quantum.map(|q| now.saturating_add(q));
                            last_slice_thread = Some(target_idx);
                            crate::arch::watchdog::publish_alarm(active_slice_deadline, None);
                        }
                        fast_resume = Some(target_idx);
                        cursor = target_idx + 1;
                    }
                } else if !blocked_any
                    && woke_count == 0
                    && rt_len == 0
                    && !any_waiters
                    && !any_timers
                    && !family.wait_event_dirty
                    && family.zombie_count == 0
                    && completed_calls + shared_heavy_cost + fast_consumed < quantum_limit
                    && family.threads[index].as_ref().is_some_and(|t| {
                        matches!(t.state, State::Ready)
                            && t.signals.pending_mask() == 0
                            && family.processes[t.proc_idx].as_ref().is_some_and(|p| {
                                p.stopped_signal.is_none() && p.signals.pending_mask() == 0
                            })
                    })
                {
                    fast_resume = Some(index);
                }
            }
            UserEvent::Thread { request } if request.number == 278 => {
                family.service_random(index, request);
            }
            UserEvent::Thread { request } => {
                let a = request.args;
                let value = match request.number {
                    153 => {
                        let process = family.processes[proc_idx].as_mut().expect("times caller");
                        let result = (|| {
                            let (frequency, elapsed) = crate::arch::time::CLOCK
                                .accounting_time()
                                .map_err(|_| -5i64)?;
                            let value = gensokyo::task::accounting::abi_ticks(elapsed, frequency)?;
                            if a[0] != 0 {
                                let raw = process.usage.tms(crate::cpu::snapshot(), frequency)?;
                                let space = process.space.as_mut().expect("times space");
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
                                .as_mut()
                                .expect("sysinfo process")
                                .space
                                .as_mut()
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
                            .as_mut()
                            .expect("getrusage process");
                        let peak_pages = process
                            .space
                            .as_ref()
                            .expect("getrusage space")
                            .peak_resident_pages();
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
                                    peak_pages,
                                    frequency,
                                )?
                            } else {
                                process.usage.getrusage(
                                    who,
                                    crate::cpu::snapshot(),
                                    peak_pages,
                                    frequency,
                                )?
                            };
                            process
                                .space
                                .as_mut()
                                .expect("getrusage space")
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
                                    .as_mut()
                                    .expect("thread process")
                                    .space
                                    .as_mut()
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
                        let caller_root =
                            family.processes[proc_idx].as_ref().unwrap().cred.is_root();
                        let caller_euid = family.processes[proc_idx].as_ref().unwrap().cred.euid;
                        // Linux validates policy/param/address before PID lookup for setscheduler.
                        let pre_sched = if request.number == crate::syscall::SYS_SCHED_SETSCHEDULER
                        {
                            let policy = a[1] as u32 as i32;
                            let reset = policy & 0x4000_0000;
                            let base = policy & !0x4000_0000;
                            if a[2] == 0 {
                                Err(-22i64)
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
                                    Err(-14i64)
                                } else {
                                    let prio = i32::from_le_bytes(raw);
                                    let valid = match base {
                                        1 | 2 => (1..=99).contains(&prio),
                                        0 | 3 | 5 => prio == 0,
                                        _ => false,
                                    };
                                    if valid {
                                        Ok(Some((base, reset, prio)))
                                    } else {
                                        Err(-22i64)
                                    }
                                }
                            }
                        } else {
                            Ok(None)
                        };
                        match pre_sched {
                            Err(e) => e,
                            Ok(sched_parsed) => {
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
                                        i64::from(
                                            family.threads[tidx].as_ref().unwrap().sched_policy,
                                        )
                                    }
                                    (crate::syscall::SYS_SCHED_GETPARAM, Some(tidx)) => {
                                        if a[1] == 0 {
                                            -22
                                        } else {
                                            let prio = family.threads[tidx]
                                                .as_ref()
                                                .unwrap()
                                                .sched_priority;
                                            let space = family.processes[proc_idx]
                                                .as_mut()
                                                .expect("sched caller")
                                                .space
                                                .as_mut()
                                                .expect("live space");
                                            if space.check_writable(a[1], 4).is_err()
                                                || space
                                                    .copy_to_user(a[1], &prio.to_le_bytes())
                                                    .is_err()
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
                                                .as_mut()
                                                .expect("sched caller")
                                                .space
                                                .as_mut()
                                                .expect("live space");
                                            let mut raw = [0u8; 4];
                                            if space.check_readable(a[1], 4).is_err()
                                                || space.copy_from_user(a[1], &mut raw).is_err()
                                            {
                                                -14
                                            } else {
                                                let prio = i32::from_le_bytes(raw);
                                                let tproc =
                                                    family.threads[tidx].as_ref().unwrap().proc_idx;
                                                let teuid = family.processes[tproc]
                                                    .as_ref()
                                                    .unwrap()
                                                    .cred
                                                    .euid;
                                                let t = family.threads[tidx].as_mut().unwrap();
                                                let base = t.sched_policy & !0x4000_0000;
                                                let valid = match base {
                                                    1 | 2 => (1..=99).contains(&prio),
                                                    0 | 3 | 5 => prio == 0,
                                                    _ => false,
                                                };
                                                if !valid {
                                                    -22
                                                } else if !caller_root && caller_euid != teuid {
                                                    -1
                                                } else {
                                                    t.sched_priority = prio;
                                                    if prio > 0 {
                                                        let slot = tidx as u16;
                                                        if !rt_slots[..rt_len].contains(&slot) {
                                                            if rt_len < rt_slots.len() {
                                                                rt_slots[rt_len] = slot;
                                                                rt_len += 1;
                                                            } else {
                                                                rt_overflow = true;
                                                            }
                                                        }
                                                    }
                                                    0
                                                }
                                            }
                                        }
                                    }
                                    (crate::syscall::SYS_SCHED_SETSCHEDULER, Some(tidx)) => {
                                        let (base, reset, prio) = sched_parsed.unwrap();
                                        let tproc = family.threads[tidx].as_ref().unwrap().proc_idx;
                                        let teuid =
                                            family.processes[tproc].as_ref().unwrap().cred.euid;
                                        if !caller_root
                                            && (matches!(base, 1 | 2) || caller_euid != teuid)
                                        {
                                            -1
                                        } else {
                                            let t = family.threads[tidx].as_mut().unwrap();
                                            t.sched_policy = base | reset;
                                            t.sched_priority = prio;
                                            if prio > 0 {
                                                let slot = tidx as u16;
                                                if !rt_slots[..rt_len].contains(&slot) {
                                                    if rt_len < rt_slots.len() {
                                                        rt_slots[rt_len] = slot;
                                                        rt_len += 1;
                                                    } else {
                                                        rt_overflow = true;
                                                    }
                                                }
                                                for (sidx, st) in family.threads
                                                    [..family.thread_high]
                                                    .iter()
                                                    .enumerate()
                                                {
                                                    if let Some(st) = st {
                                                        if st.proc_idx == tproc
                                                            && st.sched_priority == 0
                                                            && rt_sibling_len
                                                                < rt_sibling_slots.len()
                                                            && !rt_sibling_slots[..rt_sibling_len]
                                                                .contains(&(sidx as u16))
                                                        {
                                                            rt_sibling_slots[rt_sibling_len] =
                                                                sidx as u16;
                                                            rt_sibling_len += 1;
                                                        }
                                                    }
                                                }
                                            }
                                            0
                                        }
                                    }
                                    (crate::syscall::SYS_SCHED_SETAFFINITY, Some(tidx)) => {
                                        if a[1] == 0 {
                                            -22
                                        } else {
                                            let tproc =
                                                family.threads[tidx].as_ref().unwrap().proc_idx;
                                            let teuid =
                                                family.processes[tproc].as_ref().unwrap().cred.euid;
                                            let space = family.processes[proc_idx]
                                                .as_ref()
                                                .expect("affinity caller")
                                                .space
                                                .as_ref()
                                                .expect("live space");
                                            let len = a[1].min(8);
                                            let mut raw = [0u8; 8];
                                            if space.check_readable(a[2], a[1]).is_err()
                                                || space
                                                    .copy_from_user(a[2], &mut raw[..len])
                                                    .is_err()
                                            {
                                                -14
                                            } else if !caller_root && caller_euid != teuid {
                                                -1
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
                        }
                    }
                    crate::syscall::SYS_WAITID => {
                        let which = a[0] as u32 as i32;
                        let upid = a[1] as u32 as i32;
                        let siginfo = a[2];
                        let options = a[3] as u32 as i32;
                        let rusage = a[4];
                        // Linux waitid requires at least one of WEXITED(4)|WSTOPPED(2)|WCONTINUED(8)
                        // and rejects unknown option bits outside WNOHANG(1)|WSTOPPED(2)|WEXITED(4)|WCONTINUED(8)|WNOWAIT(0x0100_0000).
                        let valid_mask = 1 | 2 | 4 | 8 | 0x0100_0000;
                        let wait_events = 2 | 4 | 8;
                        let mut pidfd_nonblock = false;
                        let target_res: Result<WaitTarget, i64> = match which {
                            0 => Ok(WaitTarget::Any),                            // P_ALL
                            1 if upid > 0 => Ok(WaitTarget::Pid(upid as u32)),   // P_PID
                            2 if upid > 0 => Ok(WaitTarget::Group(upid as u32)), // P_PGID
                            2 if upid == 0 => Ok(WaitTarget::Group(
                                family
                                    .table
                                    .lookup(tgid)
                                    .expect("waitid identity")
                                    .group()
                                    .get(),
                            )),
                            3 if upid >= 0 => {
                                // P_PIDFD
                                match family.processes[proc_idx]
                                    .as_ref()
                                    .expect("waitid caller")
                                    .files
                                    .as_ref()
                                    .expect("live files")
                                    .pidfd_info(upid as usize)
                                {
                                    Ok((pid, nb)) => {
                                        pidfd_nonblock = nb;
                                        Ok(WaitTarget::Pid(pid))
                                    }
                                    Err(e) => Err(e),
                                }
                            }
                            3 => Err(-9),
                            _ => Err(-22),
                        };
                        let wait_target = match target_res {
                            Ok(t) => t,
                            Err(err) => {
                                let thread = family.threads[index].as_mut().expect("waitid thread");
                                thread
                                    .context
                                    .as_mut()
                                    .expect("waitid context")
                                    .set_return(err as usize);
                                thread.state = State::Ready;
                                let delta = crate::cpu::finish();
                                cpu_active = false;
                                completed_calls = 0;
                                cursor = index + 1;
                                thread.own_cpu.add(delta);
                                if let Some(process) = family.processes[proc_idx].as_mut() {
                                    process.usage.own.add(delta);
                                }
                                continue;
                            }
                        };
                        if (options & !valid_mask) != 0 || (options & wait_events) == 0 {
                            -22
                        } else {
                            let space = family.processes[proc_idx]
                                .as_ref()
                                .expect("waitid caller")
                                .space
                                .as_ref()
                                .expect("live space");
                            if (siginfo != 0 && space.check_writable(siginfo, 128).is_err())
                                || (rusage != 0 && space.check_writable(rusage, 144).is_err())
                            {
                                -14
                            } else {
                                let wait_req = Wait {
                                    target: wait_target,
                                    status: 0,
                                    rusage,
                                    nohang: options & 1 != 0,
                                    siginfo,
                                    nowait: options & 0x0100_0000 != 0,
                                    is_waitid: true,
                                    want_exited: options & 4 != 0,
                                    want_stopped: options & 2 != 0,
                                    want_continued: options & 8 != 0,
                                };
                                let thread = family.threads[index].as_mut().expect("waitid thread");
                                thread.state = State::Waiting(wait_req);
                                any_child_wait = true;
                                family.complete_wait(index, wait_req);
                                if pidfd_nonblock && (options & 1 == 0) {
                                    if let Some(t) = family.threads[index].as_mut() {
                                        if matches!(t.state, State::Waiting(_)) {
                                            if let Some(ctx) = t.context.as_mut() {
                                                ctx.set_return((-11i64) as usize);
                                            }
                                            t.state = State::Ready;
                                        }
                                    }
                                }
                                let delta = crate::cpu::finish();
                                cpu_active = false;
                                completed_calls = 0;
                                cursor = index + 1;
                                if let Some(thread) = family.threads[index].as_mut() {
                                    thread.own_cpu.add(delta);
                                }
                                if let Some(process) = family.processes[proc_idx].as_mut() {
                                    process.usage.own.add(delta);
                                }
                                continue;
                            }
                        }
                    }
                    crate::syscall::SYS_SIGALTSTACK => {
                        // stack_t on LP64: { void *ss_sp (0..8), int ss_flags (8..12), pad (12..16), size_t ss_size (16..24) } = 24 bytes.
                        let ss_ptr = a[0];
                        let old_ptr = a[1];
                        let space = family.processes[proc_idx]
                            .as_mut()
                            .expect("sigaltstack caller")
                            .space
                            .as_mut()
                            .expect("live space");
                        let thread = family.threads[index].as_mut().expect("sigaltstack thread");
                        if old_ptr != 0 {
                            let mut old = [0u8; 24];
                            old[0..8].copy_from_slice(&thread.altstack_sp.to_le_bytes());
                            old[8..12].copy_from_slice(&thread.altstack_flags.to_le_bytes());
                            old[16..24].copy_from_slice(&thread.altstack_size.to_le_bytes());
                            if space.check_writable(old_ptr, 24).is_err()
                                || space.copy_to_user(old_ptr, &old).is_err()
                            {
                                -14
                            } else if ss_ptr == 0 {
                                0
                            } else {
                                let mut raw = [0u8; 24];
                                if space.check_readable(ss_ptr, 24).is_err()
                                    || space.copy_from_user(ss_ptr, &mut raw).is_err()
                                {
                                    -14
                                } else {
                                    let sp = usize::from_le_bytes(raw[0..8].try_into().unwrap());
                                    let flags = i32::from_le_bytes(raw[8..12].try_into().unwrap());
                                    let size =
                                        usize::from_le_bytes(raw[16..24].try_into().unwrap());
                                    // Strip SS_AUTODISARM (0x8000_0000); allow SS_DISABLE (2) or 0.
                                    let base_flags = flags & !i32::MIN;
                                    if base_flags == 2 {
                                        thread.altstack_sp = 0;
                                        thread.altstack_flags = 2;
                                        thread.altstack_size = 0;
                                        0
                                    } else if base_flags != 0 {
                                        -22
                                    } else if size < 2048 {
                                        -12 // ENOMEM (MINSIGSTKSZ)
                                    } else {
                                        thread.altstack_sp = sp;
                                        thread.altstack_flags = flags;
                                        thread.altstack_size = size;
                                        0
                                    }
                                }
                            }
                        } else if ss_ptr != 0 {
                            let mut raw = [0u8; 24];
                            if space.check_readable(ss_ptr, 24).is_err()
                                || space.copy_from_user(ss_ptr, &mut raw).is_err()
                            {
                                -14
                            } else {
                                let sp = usize::from_le_bytes(raw[0..8].try_into().unwrap());
                                let flags = i32::from_le_bytes(raw[8..12].try_into().unwrap());
                                let size = usize::from_le_bytes(raw[16..24].try_into().unwrap());
                                let base_flags = flags & !i32::MIN;
                                if base_flags == 2 {
                                    thread.altstack_sp = 0;
                                    thread.altstack_flags = 2;
                                    thread.altstack_size = 0;
                                    0
                                } else if base_flags != 0 {
                                    -22
                                } else if size < 2048 {
                                    -12
                                } else {
                                    thread.altstack_sp = sp;
                                    thread.altstack_flags = flags;
                                    thread.altstack_size = size;
                                    0
                                }
                            }
                        } else {
                            0
                        }
                    }
                    crate::syscall::SYS_SCHED_RR_GET_INTERVAL => {
                        let req_id = a[0] as u32 as i32;
                        let tp = a[1];
                        let target_policy = if req_id == 0 {
                            family.threads[index].as_ref().map(|t| t.sched_policy)
                        } else if req_id > 0 {
                            family
                                .threads
                                .iter()
                                .flatten()
                                .find(|t| t.tid.get() == req_id as u32)
                                .map(|t| t.sched_policy)
                        } else {
                            None
                        };
                        if req_id < 0 {
                            -22
                        } else if let Some(policy) = target_policy {
                            if tp == 0 {
                                -14
                            } else {
                                let space = family.processes[proc_idx]
                                    .as_mut()
                                    .expect("rr caller")
                                    .space
                                    .as_mut()
                                    .expect("live space");
                                let mut raw = [0u8; 16];
                                // Linux returns {0, 0} for SCHED_FIFO (1), and
                                // DEF_TIMESLICE (100 ms) for SCHED_RR / SCHED_OTHER.
                                let nsec: i64 = if (policy & !0x4000_0000) == 1 {
                                    0
                                } else {
                                    100_000_000
                                };
                                raw[8..16].copy_from_slice(&nsec.to_le_bytes());
                                if space.check_writable(tp, 16).is_err()
                                    || space.copy_to_user(tp, &raw).is_err()
                                {
                                    -14
                                } else {
                                    0
                                }
                            }
                        } else {
                            -3
                        }
                    }
                    crate::syscall::SYS_GETUID => {
                        i64::from(family.processes[proc_idx].as_ref().unwrap().cred.ruid)
                    }
                    crate::syscall::SYS_GETEUID => {
                        i64::from(family.processes[proc_idx].as_ref().unwrap().cred.euid)
                    }
                    crate::syscall::SYS_GETGID => {
                        i64::from(family.processes[proc_idx].as_ref().unwrap().cred.rgid)
                    }
                    crate::syscall::SYS_GETEGID => {
                        i64::from(family.processes[proc_idx].as_ref().unwrap().cred.egid)
                    }
                    crate::syscall::SYS_SETUID => {
                        match family.processes[proc_idx]
                            .as_mut()
                            .unwrap()
                            .cred
                            .setuid(a[0] as u32)
                        {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    }
                    crate::syscall::SYS_SETGID => {
                        match family.processes[proc_idx]
                            .as_mut()
                            .unwrap()
                            .cred
                            .setgid(a[0] as u32)
                        {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    }
                    crate::syscall::SYS_SETREUID => {
                        match family.processes[proc_idx]
                            .as_mut()
                            .unwrap()
                            .cred
                            .setreuid(a[0] as u32, a[1] as u32)
                        {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    }
                    crate::syscall::SYS_SETREGID => {
                        match family.processes[proc_idx]
                            .as_mut()
                            .unwrap()
                            .cred
                            .setregid(a[0] as u32, a[1] as u32)
                        {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    }
                    crate::syscall::SYS_SETRESUID => {
                        match family.processes[proc_idx].as_mut().unwrap().cred.setresuid(
                            a[0] as u32,
                            a[1] as u32,
                            a[2] as u32,
                        ) {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    }
                    crate::syscall::SYS_SETRESGID => {
                        match family.processes[proc_idx].as_mut().unwrap().cred.setresgid(
                            a[0] as u32,
                            a[1] as u32,
                            a[2] as u32,
                        ) {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    }
                    crate::syscall::SYS_GETRESUID | crate::syscall::SYS_GETRESGID => {
                        let proc = family.processes[proc_idx].as_mut().unwrap();
                        let (r, e, s) = if request.number == crate::syscall::SYS_GETRESUID {
                            (proc.cred.ruid, proc.cred.euid, proc.cred.suid)
                        } else {
                            (proc.cred.rgid, proc.cred.egid, proc.cred.sgid)
                        };
                        let space = proc.space.as_mut().expect("live space");
                        let ok = space.check_writable(a[0], 4).is_ok()
                            && space.check_writable(a[1], 4).is_ok()
                            && space.check_writable(a[2], 4).is_ok()
                            && space.copy_to_user(a[0], &r.to_le_bytes()).is_ok()
                            && space.copy_to_user(a[1], &e.to_le_bytes()).is_ok()
                            && space.copy_to_user(a[2], &s.to_le_bytes()).is_ok();
                        if ok {
                            0
                        } else {
                            -14
                        }
                    }
                    crate::syscall::SYS_SETFSUID => i64::from(
                        family.processes[proc_idx]
                            .as_mut()
                            .unwrap()
                            .cred
                            .setfsuid(a[0] as u32),
                    ),
                    crate::syscall::SYS_SETFSGID => i64::from(
                        family.processes[proc_idx]
                            .as_mut()
                            .unwrap()
                            .cred
                            .setfsgid(a[0] as u32),
                    ),
                    crate::syscall::SYS_GETGROUPS => {
                        let size = a[0] as u32 as i32;
                        let proc = family.processes[proc_idx].as_mut().unwrap();
                        let groups = proc.cred.groups();
                        if size < 0 {
                            -22
                        } else if size == 0 {
                            groups.len() as i64
                        } else if (size as usize) < groups.len() {
                            -22
                        } else if groups.is_empty() {
                            0
                        } else {
                            let bytes_len = groups.len() * 4;
                            let space = proc.space.as_mut().expect("live space");
                            if space.check_writable(a[1], bytes_len).is_err() {
                                -14
                            } else {
                                let mut err = false;
                                for (i, gid) in groups.iter().enumerate() {
                                    if space
                                        .copy_to_user(a[1] + i * 4, &gid.to_le_bytes())
                                        .is_err()
                                    {
                                        err = true;
                                        break;
                                    }
                                }
                                if err {
                                    -14
                                } else {
                                    groups.len() as i64
                                }
                            }
                        }
                    }
                    crate::syscall::SYS_SETGROUPS => {
                        let size = a[0];
                        let proc = family.processes[proc_idx].as_mut().unwrap();
                        if !proc.cred.is_root() {
                            -1
                        } else if size > gensokyo::task::cred::MAX_SETGROUPS_ARG {
                            -22
                        } else if size == 0 {
                            match proc.cred.setgroups(&[]) {
                                Ok(()) => 0,
                                Err(e) => e,
                            }
                        } else {
                            let space = proc.space.as_ref().expect("live space");
                            let bytes_len = size * 4;
                            if space.check_readable(a[1], bytes_len).is_err() {
                                -14
                            } else if size > gensokyo::task::cred::NGROUPS_MAX {
                                -22
                            } else {
                                let mut list = [0u32; gensokyo::task::cred::NGROUPS_MAX];
                                let mut fault = false;
                                for (i, slot) in list.iter_mut().take(size).enumerate() {
                                    let mut raw = [0u8; 4];
                                    if space.copy_from_user(a[1] + i * 4, &mut raw).is_err() {
                                        fault = true;
                                        break;
                                    }
                                    *slot = u32::from_le_bytes(raw);
                                }
                                if fault {
                                    -14
                                } else {
                                    match proc.cred.setgroups(&list[..size]) {
                                        Ok(()) => 0,
                                        Err(e) => e,
                                    }
                                }
                            }
                        }
                    }
                    crate::syscall::SYS_SETHOSTNAME | crate::syscall::SYS_SETDOMAINNAME => {
                        let proc = family.processes[proc_idx].as_ref().unwrap();
                        let len = a[1] as isize;
                        if !proc.cred.is_root() {
                            -1
                        } else if !(0..=64).contains(&len) {
                            -22
                        } else {
                            let len = len as usize;
                            let mut buf = [0u8; 64];
                            let space = proc.space.as_ref().expect("live space");
                            if len > 0
                                && (space.check_readable(a[0], len).is_err()
                                    || space.copy_from_user(a[0], &mut buf[..len]).is_err())
                            {
                                -14
                            } else if request.number == crate::syscall::SYS_SETHOSTNAME {
                                crate::syscall::set_nodename(&buf[..len]).map_or_else(|e| e, |()| 0)
                            } else {
                                crate::syscall::set_domainname(&buf[..len])
                                    .map_or_else(|e| e, |()| 0)
                            }
                        }
                    }
                    crate::syscall::SYS_GETPRIORITY => {
                        let which = a[0] as u32 as i32;
                        let who = a[1] as u32 as i32;
                        if who < 0 {
                            -3
                        } else {
                            match which {
                                0 => {
                                    // PRIO_PROCESS
                                    let target = if who == 0 {
                                        Some(proc_idx)
                                    } else {
                                        family.processes[..family.proc_high].iter().position(|p| {
                                            p.as_ref().is_some_and(|p| p.tgid.get() == who as u32)
                                        })
                                    };
                                    match target {
                                        Some(idx) => {
                                            20 - i64::from(
                                                family.processes[idx].as_ref().unwrap().nice,
                                            )
                                        }
                                        None => -3,
                                    }
                                }
                                1 => {
                                    // PRIO_PGRP
                                    let pgid = if who == 0 {
                                        family.table.lookup(tgid).unwrap().group().get()
                                    } else {
                                        who as u32
                                    };
                                    let mut best: Option<i8> = None;
                                    for p in family.processes[..family.proc_high].iter().flatten() {
                                        if p.zombie.is_none()
                                            && family
                                                .table
                                                .lookup(p.tgid)
                                                .is_some_and(|id| id.group().get() == pgid)
                                        {
                                            best = Some(best.map_or(p.nice, |b| b.min(p.nice)));
                                        }
                                    }
                                    best.map_or(-3, |n| 20 - i64::from(n))
                                }
                                2 => {
                                    // PRIO_USER
                                    let uid = if who == 0 {
                                        family.processes[proc_idx].as_ref().unwrap().cred.euid
                                    } else {
                                        who as u32
                                    };
                                    let mut best: Option<i8> = None;
                                    for p in family.processes[..family.proc_high].iter().flatten() {
                                        if p.zombie.is_none() && p.cred.ruid == uid {
                                            best = Some(best.map_or(p.nice, |b| b.min(p.nice)));
                                        }
                                    }
                                    best.map_or(-3, |n| 20 - i64::from(n))
                                }
                                _ => -22,
                            }
                        }
                    }
                    crate::syscall::SYS_SETPRIORITY => {
                        let which = a[0] as u32 as i32;
                        let who = a[1] as u32 as i32;
                        let prio = (a[2] as u32 as i32).clamp(-20, 19) as i8;
                        let caller_root =
                            family.processes[proc_idx].as_ref().unwrap().cred.is_root();
                        let caller_euid = family.processes[proc_idx].as_ref().unwrap().cred.euid;
                        let caller_pgid = family.table.lookup(tgid).unwrap().group().get();
                        if who < 0 {
                            -3
                        } else if !matches!(which, 0..=2) {
                            -22
                        } else {
                            let mut found = false;
                            let mut err = 0i64;
                            for idx in 0..family.proc_high {
                                let matches_target = match &family.processes[idx] {
                                    Some(p) if p.zombie.is_none() => match which {
                                        0 => {
                                            (who == 0 && idx == proc_idx)
                                                || p.tgid.get() == who as u32
                                        }
                                        1 => {
                                            let pgid =
                                                if who == 0 { caller_pgid } else { who as u32 };
                                            family
                                                .table
                                                .lookup(p.tgid)
                                                .is_some_and(|id| id.group().get() == pgid)
                                        }
                                        2 => {
                                            let uid =
                                                if who == 0 { caller_euid } else { who as u32 };
                                            p.cred.ruid == uid
                                        }
                                        _ => false,
                                    },
                                    _ => false,
                                };
                                if !matches_target {
                                    continue;
                                }
                                found = true;
                                let p = family.processes[idx].as_mut().unwrap();
                                if !caller_root
                                    && p.cred.euid != caller_euid
                                    && p.cred.ruid != caller_euid
                                {
                                    err = -1; // EPERM
                                } else if !caller_root && prio < p.nice {
                                    err = -13; // EACCES
                                } else {
                                    p.nice = prio;
                                }
                            }
                            if !found && which == 0 && who == 1 {
                                if !caller_root {
                                    -1
                                } else {
                                    0
                                }
                            } else if !found {
                                -3
                            } else {
                                err
                            }
                        }
                    }
                    crate::syscall::SYS_PERSONALITY => {
                        let persona = a[0] as u32;
                        let proc = family.processes[proc_idx]
                            .as_mut()
                            .expect("personality process");
                        let old = proc.personality;
                        if persona != 0xffff_ffff {
                            proc.personality = persona;
                        }
                        i64::from(old)
                    }
                    crate::syscall::SYS_PRCTL => {
                        let option = a[0] as u32 as i32;
                        let proc = family.processes[proc_idx].as_mut().unwrap();
                        match option {
                            1 => {
                                // PR_SET_PDEATHSIG
                                let sig = a[1] as i32;
                                if !(0..=64).contains(&sig) {
                                    -22
                                } else {
                                    proc.pdeathsig = sig;
                                    0
                                }
                            }
                            2 => {
                                // PR_GET_PDEATHSIG
                                let pdeathsig = proc.pdeathsig;
                                let space = proc.space.as_mut().expect("live space");
                                if space.check_writable(a[1], 4).is_err()
                                    || space.copy_to_user(a[1], &pdeathsig.to_le_bytes()).is_err()
                                {
                                    -14
                                } else {
                                    0
                                }
                            }
                            3 => i64::from(proc.dumpable), // PR_GET_DUMPABLE
                            4 => {
                                // PR_SET_DUMPABLE
                                match a[1] {
                                    0 | 1 => {
                                        proc.dumpable = a[1] as u8;
                                        0
                                    }
                                    _ => -22,
                                }
                            }
                            7 => i64::from(proc.cred.keepcaps), // PR_GET_KEEPCAPS
                            8 => match a[1] {
                                // PR_SET_KEEPCAPS
                                0 | 1 => {
                                    proc.cred.keepcaps = a[1] != 0;
                                    0
                                }
                                _ => -22,
                            },
                            15 => {
                                // PR_SET_NAME
                                let space = proc.space.as_ref().expect("live space");
                                let mut buf = [0u8; 16];
                                let mut len = 0usize;
                                let mut fault = false;
                                while len < 16 {
                                    let mut b = [0u8; 1];
                                    if space.copy_from_user(a[1] + len, &mut b).is_err() {
                                        fault = true;
                                        break;
                                    }
                                    if b[0] == 0 {
                                        break;
                                    }
                                    buf[len] = b[0];
                                    len += 1;
                                }
                                if fault {
                                    -14
                                } else {
                                    proc.comm = ProcComm::from_name(&buf[..len.min(15)]);
                                    0
                                }
                            }
                            16 => {
                                // PR_GET_NAME
                                let mut buf = [0u8; 16];
                                let name = proc.comm.as_bytes();
                                buf[..name.len()].copy_from_slice(name);
                                let space = proc.space.as_mut().expect("live space");
                                if space.check_writable(a[1], 16).is_err()
                                    || space.copy_to_user(a[1], &buf).is_err()
                                {
                                    -14
                                } else {
                                    0
                                }
                            }
                            24 => {
                                // PR_CAPBSET_DROP requires CAP_SETPCAP (bit 8).
                                if a[1] > 40 {
                                    -22
                                } else if (proc.cred.cap_effective & (1u64 << 8)) == 0 {
                                    -1
                                } else {
                                    0
                                }
                            }
                            28 => {
                                // PR_SET_SECUREBITS requires CAP_SETPCAP (bit 8).
                                if (proc.cred.cap_effective & (1u64 << 8)) == 0 || a[1] & !0x3f != 0
                                {
                                    -1
                                } else {
                                    0
                                }
                            }
                            29 => {
                                // PR_SET_TIMERSLACK
                                proc.timerslack_ns = if a[1] == 0 {
                                    proc.default_timerslack_ns
                                } else {
                                    a[1] as u64
                                };
                                0
                            }
                            30 => proc.timerslack_ns as i64, // PR_GET_TIMERSLACK
                            36 => {
                                // PR_SET_CHILD_SUBREAPER
                                proc.child_subreaper = a[1] != 0;
                                0
                            }
                            37 => {
                                // PR_GET_CHILD_SUBREAPER
                                let val: i32 = i32::from(proc.child_subreaper);
                                let space = proc.space.as_mut().expect("live space");
                                if space.check_writable(a[1], 4).is_err()
                                    || space.copy_to_user(a[1], &val.to_le_bytes()).is_err()
                                {
                                    -14
                                } else {
                                    0
                                }
                            }
                            38 => {
                                // PR_SET_NO_NEW_PRIVS
                                if a[1] != 1 || a[2] != 0 || a[3] != 0 || a[4] != 0 {
                                    -22
                                } else {
                                    proc.no_new_privs = true;
                                    0
                                }
                            }
                            39 => {
                                // PR_GET_NO_NEW_PRIVS
                                if a[1] != 0 || a[2] != 0 || a[3] != 0 || a[4] != 0 {
                                    -22
                                } else {
                                    i64::from(proc.no_new_privs)
                                }
                            }
                            _ => -22,
                        }
                    }
                    crate::syscall::SYS_MSGGET
                    | crate::syscall::SYS_MSGCTL
                    | crate::syscall::SYS_MSGRCV
                    | crate::syscall::SYS_MSGSND
                    | crate::syscall::SYS_SEMGET
                    | crate::syscall::SYS_SEMCTL
                    | crate::syscall::SYS_SEMTIMEDOP
                    | crate::syscall::SYS_SEMOP => {
                        let proc = family.processes[proc_idx].as_mut().unwrap();
                        let pid = proc.tgid.get() as i32;
                        let uid = proc.cred.euid;
                        let gid = proc.cred.egid;
                        let is_root = proc.cred.is_root();
                        let now_sec = crate::wall_clock::now().map_or(0, |(s, _)| s);
                        let space = proc.space.as_mut().expect("live space");
                        match request.number {
                            crate::syscall::SYS_MSGGET => family.msg.msgget(
                                a[0] as u32 as i32,
                                a[1] as u32 as i32,
                                uid,
                                gid,
                                now_sec,
                            ),
                            crate::syscall::SYS_MSGCTL => family.msg.msgctl(
                                a[0] as u32 as i32,
                                a[1] as u32 as i32,
                                a[2],
                                is_root,
                                uid,
                                now_sec,
                                space,
                            ),
                            crate::syscall::SYS_MSGSND => {
                                match family.msg.msgsnd(
                                    a[0] as u32 as i32,
                                    a[1],
                                    a[2],
                                    a[3] as u32 as i32,
                                    pid,
                                    uid,
                                    gid,
                                    now_sec,
                                    space,
                                ) {
                                    gensokyo::sysv_ipc::IpcOutcome::Done(v) => v,
                                    gensokyo::sysv_ipc::IpcOutcome::Block => {
                                        let thread =
                                            family.threads[index].as_mut().expect("ipc thread");
                                        thread.state = State::IpcWaiting(request, None);
                                        let delta = crate::cpu::finish();
                                        cpu_active = false;
                                        completed_calls = 0;
                                        cursor = index + 1;
                                        thread.own_cpu.add(delta);
                                        if let Some(p) = family.processes[proc_idx].as_mut() {
                                            p.usage.own.add(delta);
                                        }
                                        continue;
                                    }
                                }
                            }
                            crate::syscall::SYS_MSGRCV => {
                                match family.msg.msgrcv(
                                    a[0] as u32 as i32,
                                    a[1],
                                    a[2],
                                    a[3] as i64,
                                    a[4] as u32 as i32,
                                    pid,
                                    uid,
                                    gid,
                                    now_sec,
                                    space,
                                ) {
                                    gensokyo::sysv_ipc::IpcOutcome::Done(v) => v,
                                    gensokyo::sysv_ipc::IpcOutcome::Block => {
                                        let thread =
                                            family.threads[index].as_mut().expect("ipc thread");
                                        thread.state = State::IpcWaiting(request, None);
                                        let delta = crate::cpu::finish();
                                        cpu_active = false;
                                        completed_calls = 0;
                                        cursor = index + 1;
                                        thread.own_cpu.add(delta);
                                        if let Some(p) = family.processes[proc_idx].as_mut() {
                                            p.usage.own.add(delta);
                                        }
                                        continue;
                                    }
                                }
                            }
                            crate::syscall::SYS_SEMGET => family.sem.semget(
                                a[0] as u32 as i32,
                                a[1] as u32 as i32,
                                a[2] as u32 as i32,
                                uid,
                                gid,
                                now_sec,
                            ),
                            crate::syscall::SYS_SEMCTL => {
                                let semid = a[0] as u32 as i32;
                                let semnum = a[1] as u32 as i32;
                                let cmd = a[2] as u32 as i32;
                                let base_cmd = cmd & !0x100;
                                let res = family.sem.semctl(
                                    semid, semnum, cmd, a[3], is_root, uid, pid, now_sec, space,
                                );
                                if res >= 0 && matches!(base_cmd, 14 | 15) {
                                    // GETNCNT (14): waiters with sem_op < 0; GETZCNT (15): sem_op == 0.
                                    let want_zero = base_cmd == 15;
                                    let mut waiters = 0i64;
                                    for t in family.threads[..family.thread_high].iter().flatten() {
                                        let State::IpcWaiting(wreq, _) = t.state else {
                                            continue;
                                        };
                                        if !matches!(
                                            wreq.number,
                                            crate::syscall::SYS_SEMOP
                                                | crate::syscall::SYS_SEMTIMEDOP
                                        ) {
                                            continue;
                                        }
                                        if (wreq.args[0] as u32 as i32) != semid {
                                            continue;
                                        }
                                        let nsops = wreq.args[2].min(32);
                                        let Some(wproc) = family.processes[t.proc_idx].as_ref()
                                        else {
                                            continue;
                                        };
                                        let Some(wspace) = wproc.space.as_ref() else {
                                            continue;
                                        };
                                        let mut matched = false;
                                        for si in 0..nsops {
                                            let mut sb = [0u8; 6];
                                            if wspace
                                                .copy_from_user(wreq.args[1] + si * 6, &mut sb)
                                                .is_err()
                                            {
                                                break;
                                            }
                                            let snum = u16::from_le_bytes([sb[0], sb[1]]) as i32;
                                            let sop = i16::from_le_bytes([sb[2], sb[3]]);
                                            if snum == semnum
                                                && ((want_zero && sop == 0)
                                                    || (!want_zero && sop < 0))
                                            {
                                                matched = true;
                                                break;
                                            }
                                        }
                                        if matched {
                                            waiters += 1;
                                        }
                                    }
                                    waiters
                                } else {
                                    res
                                }
                            }
                            crate::syscall::SYS_SEMOP | crate::syscall::SYS_SEMTIMEDOP => {
                                let deadline = if request.number == crate::syscall::SYS_SEMTIMEDOP
                                    && a[3] != 0
                                {
                                    match crate::syscall::readiness_timeout(a[3], space) {
                                        Ok(Some(sleep)) => Some(sleep.deadline),
                                        Ok(None) => None,
                                        Err(e) => {
                                            let thread =
                                                family.threads[index].as_mut().expect("ipc thread");
                                            thread
                                                .context
                                                .as_mut()
                                                .expect("ipc context")
                                                .set_return(e as usize);
                                            thread.state = State::Ready;
                                            let delta = crate::cpu::finish();
                                            cpu_active = false;
                                            completed_calls = 0;
                                            cursor = index + 1;
                                            thread.own_cpu.add(delta);
                                            if let Some(p) = family.processes[proc_idx].as_mut() {
                                                p.usage.own.add(delta);
                                            }
                                            continue;
                                        }
                                    }
                                } else {
                                    None
                                };
                                match family.sem.semop(
                                    a[0] as u32 as i32,
                                    a[1],
                                    a[2],
                                    pid,
                                    uid,
                                    gid,
                                    now_sec,
                                    space,
                                ) {
                                    gensokyo::sysv_ipc::IpcOutcome::Done(v) => v,
                                    gensokyo::sysv_ipc::IpcOutcome::Block => {
                                        let thread =
                                            family.threads[index].as_mut().expect("ipc thread");
                                        thread.state = State::IpcWaiting(request, deadline);
                                        let delta = crate::cpu::finish();
                                        cpu_active = false;
                                        completed_calls = 0;
                                        cursor = index + 1;
                                        thread.own_cpu.add(delta);
                                        if let Some(p) = family.processes[proc_idx].as_mut() {
                                            p.usage.own.add(delta);
                                        }
                                        continue;
                                    }
                                }
                            }
                            _ => unreachable!(),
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
                                .as_mut()
                                .expect("affinity caller")
                                .space
                                .as_mut()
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
                        let space = process.space.as_mut().expect("live space");
                        let rc = process
                            .real_timer
                            .dispatch(request, space)
                            .map_or_else(|e| e, |_| 0);
                        if rc == 0 && request.number == 103 {
                            any_timers = true;
                            min_timer_deadline = Some(0);
                        }
                        rc
                    }
                    #[cfg(feature = "disk-suite")]
                    crate::syscall::SYS_TIMER_CREATE => {
                        let process = family.processes[proc_idx].as_mut().expect("timer caller");
                        let space = process.space.as_mut().expect("live space");
                        process
                            .posix_timers
                            .create(a[0] as u32 as i32, a[1], a[2], space)
                            .map_or_else(|e| e, |_| 0)
                    }
                    #[cfg(feature = "disk-suite")]
                    crate::syscall::SYS_TIMER_GETTIME => {
                        let process = family.processes[proc_idx].as_mut().expect("timer caller");
                        let space = process.space.as_mut().expect("live space");
                        process
                            .posix_timers
                            .gettime(a[0] as u32 as i32, a[1], space)
                            .map_or_else(|e| e, |_| 0)
                    }
                    #[cfg(feature = "disk-suite")]
                    crate::syscall::SYS_TIMER_GETOVERRUN => {
                        let process = family.processes[proc_idx].as_ref().expect("timer caller");
                        process
                            .posix_timers
                            .getoverrun(a[0] as u32 as i32)
                            .unwrap_or_else(|e| e)
                    }
                    #[cfg(feature = "disk-suite")]
                    crate::syscall::SYS_TIMER_SETTIME => {
                        let process = family.processes[proc_idx].as_mut().expect("timer caller");
                        let space = process.space.as_mut().expect("live space");
                        let rc = process
                            .posix_timers
                            .settime(a[0] as u32 as i32, a[1] as u32 as i32, a[2], a[3], space)
                            .map_or_else(|e| e, |_| 0);
                        if rc == 0 {
                            any_timers = true;
                            min_timer_deadline = Some(0);
                        }
                        rc
                    }
                    #[cfg(feature = "disk-suite")]
                    crate::syscall::SYS_TIMER_DELETE => {
                        let process = family.processes[proc_idx].as_mut().expect("timer caller");
                        process
                            .posix_timers
                            .delete(a[0] as u32 as i32)
                            .map_or_else(|e| e, |_| 0)
                    }
                    crate::syscall::SYS_CLOCK_SETTIME => {
                        let clock_id = a[0] as u32 as i32;
                        let ts_ptr = a[1];
                        let process = family.processes[proc_idx].as_ref().expect("clock caller");
                        if clock_id != 0 {
                            -22
                        } else if ts_ptr == 0 {
                            -14
                        } else {
                            let space = process.space.as_ref().expect("live space");
                            let mut raw = [0u8; 16];
                            if space.copy_from_user(ts_ptr, &mut raw).is_err() {
                                -14
                            } else {
                                let sec = i64::from_le_bytes(raw[0..8].try_into().unwrap());
                                let nsec = i64::from_le_bytes(raw[8..16].try_into().unwrap());
                                match gensokyo::time::Timespec::new(sec, nsec) {
                                    Ok(ts) => {
                                        if (process.cred.cap_effective & (1u64 << 25)) == 0 {
                                            -1
                                        } else {
                                            crate::wall_clock::set_realtime(ts);
                                            0
                                        }
                                    }
                                    Err(_) => -22,
                                }
                            }
                        }
                    }
                    crate::syscall::SYS_ADJTIMEX => {
                        let process = family.processes[proc_idx]
                            .as_mut()
                            .expect("adjtimex caller");
                        let has_cap = (process.cred.cap_effective & (1u64 << 25)) != 0;
                        let space = process.space.as_mut().expect("live space");
                        crate::syscall::adjtimex_call(a[0], has_cap, space)
                    }
                    crate::syscall::SYS_CLOCK_ADJTIME => {
                        let clk = a[0] as u32 as i32;
                        if !matches!(clk, 0 | 1 | 7 | 8 | 9 | 11) {
                            -22
                        } else {
                            let process =
                                family.processes[proc_idx].as_mut().expect("adjtime caller");
                            let has_cap = (process.cred.cap_effective & (1u64 << 25)) != 0;
                            let space = process.space.as_mut().expect("live space");
                            crate::syscall::adjtimex_call(a[1], has_cap, space)
                        }
                    }
                    crate::syscall::SYS_MLOCK | crate::syscall::SYS_MLOCK2 => {
                        let onfault = if request.number == crate::syscall::SYS_MLOCK2 {
                            let flags = a[2] as u32;
                            if flags & !1 != 0 {
                                Some(Err(-22i64))
                            } else {
                                Some(Ok(flags & 1 != 0))
                            }
                        } else {
                            Some(Ok(false))
                        };
                        match onfault.unwrap() {
                            Err(e) => e,
                            Ok(onfault) => {
                                let process =
                                    family.processes[proc_idx].as_mut().expect("mlock caller");
                                let is_root = (process.cred.cap_effective & (1u64 << 14)) != 0; // CAP_IPC_LOCK
                                let limit = process
                                    .extra_limits
                                    .as_ref()
                                    .map_or(8 * 1024 * 1024, |l| l.memlock.soft);
                                let space = process.space.as_mut().expect("live space");
                                match space.mlock_range(a[0], a[1], onfault, limit, is_root) {
                                    Ok(()) => 0,
                                    Err(e) => e,
                                }
                            }
                        }
                    }
                    crate::syscall::SYS_MUNLOCK => {
                        let process = family.processes[proc_idx].as_mut().expect("munlock caller");
                        let space = process.space.as_mut().expect("live space");
                        match space.munlock_range(a[0], a[1]) {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    }
                    crate::syscall::SYS_MLOCKALL => {
                        let process = family.processes[proc_idx]
                            .as_mut()
                            .expect("mlockall caller");
                        let is_root = (process.cred.cap_effective & (1u64 << 14)) != 0;
                        let limit = process
                            .extra_limits
                            .as_ref()
                            .map_or(8 * 1024 * 1024, |l| l.memlock.soft);
                        let space = process.space.as_mut().expect("live space");
                        match space.mlockall(a[0] as u32 as i32, limit, is_root) {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    }
                    crate::syscall::SYS_MUNLOCKALL => {
                        let process = family.processes[proc_idx]
                            .as_mut()
                            .expect("munlockall caller");
                        let space = process.space.as_mut().expect("live space");
                        space.munlockall();
                        0
                    }
                    crate::syscall::SYS_MEMBARRIER => family.processes[proc_idx]
                        .as_mut()
                        .expect("membarrier caller")
                        .membarrier
                        .dispatch(a[0] as i32, a[1] as u32),
                    crate::syscall::SYS_SYSLOG => {
                        let action = a[0] as u32 as i32;
                        let process = family.processes[proc_idx].as_mut().expect("syslog caller");
                        if !process.cred.is_root() && !matches!(action, 3 | 10) {
                            -1
                        } else {
                            let space = process.space.as_mut().expect("live space");
                            crate::console::syslog(action, a[1], a[2] as u32 as i32, space)
                                .map_or_else(|error| error, |count| count as i64)
                        }
                    }
                    crate::syscall::SYS_PIDFD_OPEN => {
                        let pid = a[0] as u32 as i32;
                        let flags = a[1] as u32;
                        if pid <= 0 || flags & !0x800 != 0 {
                            -22
                        } else {
                            let found = family
                                .processes
                                .iter()
                                .flatten()
                                .find(|p| i64::from(p.tgid.get()) == i64::from(pid))
                                .map(|p| (p.tgid.get(), p.exited_flag.clone()));
                            match found {
                                None => -3,
                                Some((target_pid, exited_flag)) => {
                                    let caller =
                                        family.processes[proc_idx].as_mut().expect("pidfd caller");
                                    let nofile = caller.nofile.soft();
                                    caller
                                        .files
                                        .as_mut()
                                        .expect("live files")
                                        .open_pidfd(
                                            &open_files,
                                            target_pid,
                                            exited_flag,
                                            flags & 0x800 != 0,
                                            nofile,
                                        )
                                        .unwrap_or_else(|e| e)
                                }
                            }
                        }
                    }
                    crate::syscall::SYS_PIDFD_SEND_SIGNAL => {
                        let pidfd = a[0] as u32 as i32;
                        let sig = a[1] as u32 as i32;
                        let info_ptr = a[2];
                        let flags = a[3] as u32;
                        if flags != 0 || !(0..=64).contains(&sig) {
                            -22
                        } else if pidfd < 0 {
                            -9
                        } else {
                            let info_ok = if info_ptr == 0 {
                                Ok(())
                            } else {
                                let space = family.processes[proc_idx]
                                    .as_ref()
                                    .expect("pidfd caller")
                                    .space
                                    .as_ref()
                                    .expect("live space");
                                let mut raw = [0u8; 128];
                                if space.copy_from_user(info_ptr, &mut raw).is_err() {
                                    Err(-14i64)
                                } else {
                                    let si_signo =
                                        i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                                    let si_code =
                                        i32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
                                    if si_signo != sig {
                                        Err(-22i64)
                                    } else if si_code >= 0 {
                                        Err(-1i64)
                                    } else {
                                        Ok(())
                                    }
                                }
                            };
                            match info_ok {
                                Err(e) => e,
                                Ok(()) => {
                                    let target_pid = family.processes[proc_idx]
                                        .as_ref()
                                        .expect("pidfd caller")
                                        .files
                                        .as_ref()
                                        .expect("live files")
                                        .pidfd_pid(pidfd as usize, tgid.get());
                                    match target_pid {
                                        Err(e) => e,
                                        Ok(pid) => family.kill(tgid, pid as i32, sig),
                                    }
                                }
                            }
                        }
                    }
                    crate::syscall::SYS_PIDFD_GETFD => {
                        let pidfd = a[0] as u32 as i32;
                        let targetfd = a[1] as u32 as i32;
                        let flags = a[2] as u32;
                        if flags != 0 {
                            -22
                        } else if pidfd < 0 || targetfd < 0 {
                            -9
                        } else {
                            let target_pid = family.processes[proc_idx]
                                .as_ref()
                                .expect("pidfd caller")
                                .files
                                .as_ref()
                                .expect("live files")
                                .pidfd_pid(pidfd as usize, tgid.get());
                            match target_pid {
                                Err(e) => e,
                                Ok(pid) => {
                                    let target_idx = family.processes.iter().position(|p| {
                                        p.as_ref().is_some_and(|p| {
                                            p.zombie.is_none() && p.tgid.get() == pid
                                        })
                                    });
                                    match target_idx {
                                        None => -3,
                                        Some(tidx) if tidx == proc_idx => {
                                            let caller = family.processes[proc_idx]
                                                .as_mut()
                                                .expect("pidfd caller");
                                            let nofile = caller.nofile.soft();
                                            let files = caller.files.as_mut().expect("live files");
                                            let mut req = crate::syscall::FileRequest {
                                                number: 25,
                                                args: [targetfd as usize, 1030, 0, 0, 0, 0],
                                            };
                                            let _ = &mut req;
                                            // F_DUPFD_CLOEXEC on self
                                            let space = caller.space.as_mut().expect("live space");
                                            match files.dispatch(
                                                &open_files,
                                                &mut None,
                                                space,
                                                req,
                                                nofile,
                                            ) {
                                                crate::file::FileOutcome::Return(v) => v,
                                                _ => -22,
                                            }
                                        }
                                        Some(tidx) => {
                                            let (caller_slot, target_slot) = if proc_idx < tidx {
                                                let (left, right) =
                                                    family.processes.split_at_mut(tidx);
                                                (&mut left[proc_idx], &right[0])
                                            } else {
                                                let (left, right) =
                                                    family.processes.split_at_mut(proc_idx);
                                                (&mut right[0], &left[tidx])
                                            };
                                            let caller = caller_slot.as_mut().expect("caller");
                                            let target = target_slot.as_ref().expect("target");
                                            let allowed = caller.cred.euid == 0
                                                || (caller.cred.euid == target.cred.ruid
                                                    && caller.cred.euid == target.cred.euid
                                                    && caller.cred.euid == target.cred.suid
                                                    && caller.cred.egid == target.cred.rgid
                                                    && caller.cred.egid == target.cred.egid
                                                    && caller.cred.egid == target.cred.sgid
                                                    && target.dumpable != 0);
                                            if !allowed {
                                                -1
                                            } else {
                                                let nofile = caller.nofile.soft();
                                                match (caller.files.as_mut(), target.files.as_ref())
                                                {
                                                    (Some(cf), Some(tf)) => cf
                                                        .dup_from_other(
                                                            tf,
                                                            targetfd as usize,
                                                            true,
                                                            nofile,
                                                        )
                                                        .unwrap_or_else(|e| e),
                                                    _ => -3,
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    crate::syscall::SYS_RT_SIGQUEUEINFO => {
                        let target_tgid = a[0] as u32 as i32;
                        let sig = a[1] as u32 as i32;
                        let uinfo = a[2];
                        if !(0..=64).contains(&sig) {
                            -22
                        } else {
                            let mut raw = [0u8; 128];
                            let copy_ok = family.processes[proc_idx]
                                .as_ref()
                                .expect("sigqueueinfo caller")
                                .space
                                .as_ref()
                                .expect("live space")
                                .copy_from_user(uinfo, &mut raw)
                                .is_ok();
                            if !copy_ok {
                                -14
                            } else {
                                let si_code =
                                    i32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
                                if (si_code >= 0 || si_code == -6)
                                    && target_tgid != tgid.get() as i32
                                {
                                    -1
                                } else {
                                    family.kill(tgid, target_tgid, sig)
                                }
                            }
                        }
                    }
                    crate::syscall::SYS_IOPRIO_SET => {
                        let which = a[0] as u32 as i32;
                        let who = a[1] as u32 as i32;
                        let ioprio = a[2] as u32 as i32;
                        let class = (ioprio >> 13) & 7;
                        let data = ioprio & 0x1fff;
                        let caller_root =
                            family.processes[proc_idx].as_ref().unwrap().cred.is_root();
                        let caller_euid = family.processes[proc_idx].as_ref().unwrap().cred.euid;
                        let caller_pgid = family.table.lookup(tgid).unwrap().group().get();
                        let valid_prio = match class {
                            0 => data == 0,
                            1..=3 => (0..8).contains(&data),
                            _ => false,
                        };
                        if !matches!(which, 1..=3) || who < 0 || ioprio < 0 || !valid_prio {
                            -22
                        } else if class == 1 && !caller_root {
                            -1
                        } else {
                            let mut found = false;
                            let mut err = 0i64;
                            for idx in 0..family.proc_high {
                                let matched = match &family.processes[idx] {
                                    Some(p) if p.zombie.is_none() => match which {
                                        1 => {
                                            (who == 0 && idx == proc_idx)
                                                || p.tgid.get() == who as u32
                                        }
                                        2 => {
                                            let pgid =
                                                if who == 0 { caller_pgid } else { who as u32 };
                                            family
                                                .table
                                                .lookup(p.tgid)
                                                .is_some_and(|id| id.group().get() == pgid)
                                        }
                                        3 => {
                                            let uid =
                                                if who == 0 { caller_euid } else { who as u32 };
                                            p.cred.ruid == uid
                                        }
                                        _ => false,
                                    },
                                    _ => false,
                                };
                                if !matched {
                                    continue;
                                }
                                found = true;
                                let p = family.processes[idx].as_mut().unwrap();
                                if !caller_root && p.cred.euid != caller_euid {
                                    err = -1;
                                } else {
                                    p.ioprio = ioprio as u16;
                                }
                            }
                            if !found {
                                -3
                            } else {
                                err
                            }
                        }
                    }
                    crate::syscall::SYS_IOPRIO_GET => {
                        let which = a[0] as u32 as i32;
                        let who = a[1] as u32 as i32;
                        let caller_euid = family.processes[proc_idx].as_ref().unwrap().cred.euid;
                        let caller_pgid = family.table.lookup(tgid).unwrap().group().get();
                        if !matches!(which, 1..=3) || who < 0 {
                            -22
                        } else {
                            let mut best: Option<u16> = None;
                            for idx in 0..family.proc_high {
                                let Some(p) = family.processes[idx].as_ref() else {
                                    continue;
                                };
                                if p.zombie.is_some() {
                                    continue;
                                }
                                let matched = match which {
                                    1 => {
                                        (who == 0 && idx == proc_idx) || p.tgid.get() == who as u32
                                    }
                                    2 => {
                                        let pgid = if who == 0 { caller_pgid } else { who as u32 };
                                        family
                                            .table
                                            .lookup(p.tgid)
                                            .is_some_and(|id| id.group().get() == pgid)
                                    }
                                    3 => {
                                        let uid = if who == 0 { caller_euid } else { who as u32 };
                                        p.cred.ruid == uid
                                    }
                                    _ => false,
                                };
                                if matched {
                                    best = Some(match best {
                                        None => p.ioprio,
                                        Some(cur) => cur.min(p.ioprio),
                                    });
                                }
                            }
                            best.map_or(-3, i64::from)
                        }
                    }
                    crate::syscall::SYS_SCHED_SETATTR => {
                        let req_id = a[0] as u32 as i32;
                        let attr_ptr = a[1];
                        let flags = a[2] as u32;
                        if req_id < 0 || flags != 0 || attr_ptr == 0 {
                            -22
                        } else {
                            let mut size_raw = [0u8; 4];
                            let read_size_ok = family.processes[proc_idx]
                                .as_ref()
                                .unwrap()
                                .space
                                .as_ref()
                                .unwrap()
                                .copy_from_user(attr_ptr, &mut size_raw)
                                .is_ok();
                            if !read_size_ok {
                                -14
                            } else {
                                let sz = u32::from_le_bytes(size_raw) as usize;
                                if !(48..=4096).contains(&sz) {
                                    -22
                                } else {
                                    let mut raw = [0u8; 48];
                                    let copy_ok = family.processes[proc_idx]
                                        .as_ref()
                                        .unwrap()
                                        .space
                                        .as_ref()
                                        .unwrap()
                                        .copy_from_user(attr_ptr, &mut raw)
                                        .is_ok();
                                    if !copy_ok {
                                        -14
                                    } else {
                                        let policy =
                                            u32::from_le_bytes(raw[4..8].try_into().unwrap())
                                                as i32;
                                        let nice =
                                            i32::from_le_bytes(raw[16..20].try_into().unwrap());
                                        let prio =
                                            u32::from_le_bytes(raw[20..24].try_into().unwrap())
                                                as i32;
                                        let runtime =
                                            u64::from_le_bytes(raw[24..32].try_into().unwrap());
                                        let deadline =
                                            u64::from_le_bytes(raw[32..40].try_into().unwrap());
                                        let period =
                                            u64::from_le_bytes(raw[40..48].try_into().unwrap());
                                        let valid = match policy {
                                            0 | 3 | 5 => prio == 0 && (-20..=19).contains(&nice),
                                            1 | 2 => (1..=99).contains(&prio),
                                            6 => {
                                                prio == 0
                                                    && runtime > 0
                                                    && runtime <= deadline
                                                    && (period == 0 || deadline <= period)
                                            }
                                            _ => false,
                                        };
                                        if !valid {
                                            -22
                                        } else {
                                            let target_idx = if req_id == 0 {
                                                Some(index)
                                            } else {
                                                family.threads.iter().position(|slot| {
                                                    slot.as_ref().is_some_and(|t| {
                                                        t.tid.get() == req_id as u32
                                                    })
                                                })
                                            };
                                            match target_idx {
                                                None => -3,
                                                Some(tidx) => {
                                                    let caller_root = family.processes[proc_idx]
                                                        .as_ref()
                                                        .unwrap()
                                                        .cred
                                                        .is_root();
                                                    if !caller_root && matches!(policy, 1 | 2 | 6) {
                                                        -1
                                                    } else {
                                                        let t =
                                                            family.threads[tidx].as_mut().unwrap();
                                                        let tp = t.proc_idx;
                                                        t.sched_policy = policy;
                                                        t.sched_priority = prio;
                                                        if matches!(policy, 0 | 3 | 5) {
                                                            if let Some(p) =
                                                                family.processes[tp].as_mut()
                                                            {
                                                                p.nice = nice as i8;
                                                            }
                                                        }
                                                        0
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    crate::syscall::SYS_SCHED_GETATTR => {
                        let req_id = a[0] as u32 as i32;
                        let attr_ptr = a[1];
                        let size = a[2] as u32 as usize;
                        let flags = a[3] as u32;
                        if req_id < 0 || flags != 0 || size < 48 || attr_ptr == 0 {
                            -22
                        } else {
                            let target_idx = if req_id == 0 {
                                Some(index)
                            } else {
                                family.threads.iter().position(|slot| {
                                    slot.as_ref().is_some_and(|t| t.tid.get() == req_id as u32)
                                })
                            };
                            match target_idx {
                                None => -3,
                                Some(tidx) => {
                                    let t = family.threads[tidx].as_ref().unwrap();
                                    let tp = t.proc_idx;
                                    let nice = family.processes[tp]
                                        .as_ref()
                                        .map_or(0, |p| i32::from(p.nice));
                                    let mut raw = [0u8; 48];
                                    raw[0..4].copy_from_slice(&48u32.to_le_bytes());
                                    raw[4..8]
                                        .copy_from_slice(&(t.sched_policy as u32).to_le_bytes());
                                    raw[16..20].copy_from_slice(&nice.to_le_bytes());
                                    raw[20..24]
                                        .copy_from_slice(&(t.sched_priority as u32).to_le_bytes());
                                    let space = family.processes[proc_idx]
                                        .as_mut()
                                        .unwrap()
                                        .space
                                        .as_mut()
                                        .unwrap();
                                    if space.check_writable(attr_ptr, size).is_err()
                                        || space.copy_to_user(attr_ptr, &raw).is_err()
                                    {
                                        -14
                                    } else {
                                        0
                                    }
                                }
                            }
                        }
                    }
                    crate::syscall::SYS_KCMP => {
                        let pid1 = a[0] as u32 as i32;
                        let pid2 = a[1] as u32 as i32;
                        let kind = a[2] as u32 as i32;
                        let idx1 = a[3];
                        let idx2 = a[4];
                        let p1 = if pid1 > 0 {
                            family.processes[..family.proc_high].iter().position(|p| {
                                p.as_ref().is_some_and(|p| {
                                    p.zombie.is_none() && p.tgid.get() == pid1 as u32
                                })
                            })
                        } else {
                            None
                        };
                        let p2 = if pid2 > 0 {
                            family.processes[..family.proc_high].iter().position(|p| {
                                p.as_ref().is_some_and(|p| {
                                    p.zombie.is_none() && p.tgid.get() == pid2 as u32
                                })
                            })
                        } else {
                            None
                        };
                        match (p1, p2) {
                            (Some(i1), Some(i2)) => {
                                let cmp_ids = |x: usize, y: usize| -> i64 {
                                    if x == y {
                                        0
                                    } else if x < y {
                                        1
                                    } else {
                                        2
                                    }
                                };
                                match kind {
                                    0 => {
                                        // KCMP_FILE
                                        let id1 = family.processes[i1]
                                            .as_ref()
                                            .unwrap()
                                            .files
                                            .as_ref()
                                            .unwrap()
                                            .kcmp_file_id(idx1);
                                        let id2 = family.processes[i2]
                                            .as_ref()
                                            .unwrap()
                                            .files
                                            .as_ref()
                                            .unwrap()
                                            .kcmp_file_id(idx2);
                                        match (id1, id2) {
                                            (Ok(a), Ok(b)) => cmp_ids(a, b),
                                            (Err(e), _) | (_, Err(e)) => e,
                                        }
                                    }
                                    1..=6 => cmp_ids(i1, i2),
                                    _ => -22,
                                }
                            }
                            _ => -3,
                        }
                    }
                    crate::syscall::SYS_PROCESS_VM_READV
                    | crate::syscall::SYS_PROCESS_VM_WRITEV => {
                        let is_read = request.number == crate::syscall::SYS_PROCESS_VM_READV;
                        let target_pid = a[0] as u32 as i32;
                        let liov_ptr = a[1];
                        let liovcnt = a[2];
                        let riov_ptr = a[3];
                        let riovcnt = a[4];
                        let flags = a[5];
                        if flags != 0 || liovcnt > 1024 || riovcnt > 1024 {
                            -22
                        } else if liovcnt == 0 || riovcnt == 0 {
                            0
                        } else {
                            let target_idx = if target_pid > 0 {
                                family.processes[..family.proc_high].iter().position(|p| {
                                    p.as_ref().is_some_and(|p| {
                                        p.zombie.is_none() && p.tgid.get() == target_pid as u32
                                    })
                                })
                            } else {
                                None
                            };
                            match target_idx {
                                None => -3,
                                Some(tidx) => {
                                    let caller_euid =
                                        family.processes[proc_idx].as_ref().unwrap().cred.euid;
                                    let target_euid =
                                        family.processes[tidx].as_ref().unwrap().cred.euid;
                                    if caller_euid != 0 && caller_euid != target_euid {
                                        -1
                                    } else {
                                        let read_iovs = |space: &UserAddressSpace<'_, '_>,
                                                         ptr: usize,
                                                         cnt: usize|
                                         -> Result<Vec<(usize, usize)>, i64> {
                                            let mut out = Vec::new();
                                            out.try_reserve_exact(cnt).map_err(|_| -12i64)?;
                                            let mut total = 0usize;
                                            for i in 0..cnt {
                                                let mut rec = [0u8; 16];
                                                space
                                                    .copy_from_user(ptr + i * 16, &mut rec)
                                                    .map_err(|_| -14i64)?;
                                                let base = usize::from_le_bytes(
                                                    rec[0..8].try_into().unwrap(),
                                                );
                                                let len = usize::from_le_bytes(
                                                    rec[8..16].try_into().unwrap(),
                                                );
                                                total = total.checked_add(len).ok_or(-22i64)?;
                                                if total > isize::MAX as usize {
                                                    return Err(-22);
                                                }
                                                out.push((base, len));
                                            }
                                            Ok(out)
                                        };
                                        let iovs_res = {
                                            let space = family.processes[proc_idx]
                                                .as_ref()
                                                .unwrap()
                                                .space
                                                .as_ref()
                                                .unwrap();
                                            read_iovs(space, liov_ptr, liovcnt).and_then(|l| {
                                                read_iovs(space, riov_ptr, riovcnt).map(|r| (l, r))
                                            })
                                        };
                                        match iovs_res {
                                            Err(e) => e,
                                            Ok((liovs, riovs)) => {
                                                let mut li = 0usize;
                                                let mut lo = 0usize;
                                                let mut ri = 0usize;
                                                let mut ro = 0usize;
                                                let mut transferred = 0usize;
                                                let mut fault = false;
                                                let mut buf = [0u8; 4096];
                                                while li < liovs.len() && ri < riovs.len() {
                                                    if lo >= liovs[li].1 {
                                                        li += 1;
                                                        lo = 0;
                                                        continue;
                                                    }
                                                    if ro >= riovs[ri].1 {
                                                        ri += 1;
                                                        ro = 0;
                                                        continue;
                                                    }
                                                    let n = (liovs[li].1 - lo)
                                                        .min(riovs[ri].1 - ro)
                                                        .min(buf.len());
                                                    let laddr = liovs[li].0.wrapping_add(lo);
                                                    let raddr = riovs[ri].0.wrapping_add(ro);
                                                    let ok = if is_read {
                                                        let r_ok = family.processes[tidx]
                                                            .as_ref()
                                                            .unwrap()
                                                            .space
                                                            .as_ref()
                                                            .unwrap()
                                                            .copy_from_user(raddr, &mut buf[..n])
                                                            .is_ok();
                                                        r_ok && family.processes[proc_idx]
                                                            .as_mut()
                                                            .unwrap()
                                                            .space
                                                            .as_mut()
                                                            .unwrap()
                                                            .copy_to_user(laddr, &buf[..n])
                                                            .is_ok()
                                                    } else {
                                                        let r_ok = family.processes[proc_idx]
                                                            .as_ref()
                                                            .unwrap()
                                                            .space
                                                            .as_ref()
                                                            .unwrap()
                                                            .copy_from_user(laddr, &mut buf[..n])
                                                            .is_ok();
                                                        r_ok && family.processes[tidx]
                                                            .as_mut()
                                                            .unwrap()
                                                            .space
                                                            .as_mut()
                                                            .unwrap()
                                                            .copy_to_user(raddr, &buf[..n])
                                                            .is_ok()
                                                    };
                                                    if !ok {
                                                        fault = true;
                                                        break;
                                                    }
                                                    lo += n;
                                                    ro += n;
                                                    transferred += n;
                                                }
                                                if fault && transferred == 0 {
                                                    -14
                                                } else {
                                                    transferred as i64
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    crate::syscall::SYS_CAPGET => family.capget(proc_idx, a[0], a[1]),
                    crate::syscall::SYS_CAPSET => family.capset(proc_idx, a[0], a[1]),
                    163 | 164 | 261 => family.rlimit(proc_idx, request).map_or_else(|e| e, |_| 0),
                    _ => unreachable!("decoded thread request"),
                };
                family.threads[index]
                    .as_mut()
                    .expect("thread continuation")
                    .context
                    .as_mut()
                    .expect("thread context")
                    .set_return(value as usize);
            }
            UserEvent::Signal { request } if request.number == crate::syscall::SYS_RT_SIGRETURN => {
                let sigreturn_ok = {
                    let thread = family.threads[index].as_mut().expect("sigreturn thread");
                    let sp = thread
                        .context
                        .as_ref()
                        .expect("sigreturn context")
                        .stack_pointer();
                    let space = family.processes[proc_idx]
                        .as_ref()
                        .expect("sigreturn process")
                        .space
                        .as_ref()
                        .expect("live space");
                    thread.sigreturn(space, sp).is_ok()
                };
                if !sigreturn_ok {
                    family.stop_process(proc_idx, Some(index), UserEnd::Signaled(SIGSEGV));
                }
            }
            UserEvent::Signal { request }
                if request.number == crate::syscall::SYS_RT_SIGSUSPEND =>
            {
                let a = request.args;
                let process = family.processes[proc_idx]
                    .as_mut()
                    .expect("sigsuspend process");
                let space = process.space.as_mut().expect("sigsuspend space");
                let thread = family.threads[index].as_mut().expect("sigsuspend thread");
                let old = thread.signals.mask();
                let rc = if a[1] != 8 {
                    -22
                } else if a[0] == 0 {
                    -14
                } else {
                    process.signals.rt_sigprocmask_for(
                        &mut thread.signals,
                        space,
                        gensokyo::task::signal::SIG_SETMASK,
                        a[0],
                        0,
                        a[1],
                    )
                };
                if rc == 0 {
                    thread.state = State::SignalSuspending { saved_mask: old };
                } else {
                    thread
                        .context
                        .as_mut()
                        .expect("sigsuspend context")
                        .set_return(rc as usize);
                }
            }
            UserEvent::Signal { request }
                if request.number == crate::syscall::SYS_RT_SIGTIMEDWAIT =>
            {
                let process = family.processes[proc_idx]
                    .as_ref()
                    .expect("signal wait process");
                let space = process.space.as_ref().expect("signal wait space");
                let thread = family.threads[index].as_mut().expect("signal wait thread");
                match SignalWait::capture(request.args, space) {
                    Ok(wait) => thread.state = State::SignalWaiting(wait),
                    Err(error) => thread
                        .context
                        .as_mut()
                        .expect("signal wait context")
                        .set_return(error as usize),
                }
            }
            UserEvent::Signal { request } => {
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
                        if let Some(sp) = thread.context.as_ref().map(|c| c.stack_pointer()) {
                            space.set_current_sp(sp);
                        }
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
                    crate::syscall::SYS_RT_SIGPENDING => {
                        let thread = family.threads[index].as_mut().expect("signal thread");
                        let process = family.processes[proc_idx].as_mut().expect("signal process");
                        let space = process.space.as_mut().expect("live space");
                        if let Some(sp) = thread.context.as_ref().map(|c| c.stack_pointer()) {
                            space.set_current_sp(sp);
                        }
                        if a[1] != 8 {
                            -22
                        } else {
                            let pending =
                                process.signals.pending_mask() | thread.signals.pending_mask();
                            let bytes = pending.to_le_bytes();
                            if space.check_writable(a[0], 8).is_err()
                                || space.copy_to_user(a[0], &bytes).is_err()
                            {
                                -14
                            } else {
                                0
                            }
                        }
                    }
                    _ => unreachable!("decoded signal request"),
                };
                family.threads[index]
                    .as_mut()
                    .expect("signal thread")
                    .context
                    .as_mut()
                    .expect("signal context")
                    .set_return(value as usize);
            }
            UserEvent::Memory { request }
                if matches!(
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
                if matches!(
                    request.number,
                    crate::syscall::SYS_SHMAT | crate::syscall::SYS_SHMDT
                ) {
                    if let Some(space) = family.processes[proc_idx]
                        .as_mut()
                        .and_then(|p| p.space.as_mut())
                    {
                        space.mark_tlb_dirty();
                    }
                }
                family.threads[index]
                    .as_mut()
                    .expect("shm memory thread")
                    .context
                    .as_mut()
                    .expect("shm context")
                    .set_return(value as usize);
            }
            UserEvent::Memory { request } => {
                let need_kernel_root = request.number == crate::syscall::SYS_MREMAP
                    || family.processes[proc_idx]
                        .as_ref()
                        .and_then(|p| p.space.as_ref())
                        .is_none_or(|s| s.uses_shadow_tables());
                if need_kernel_root {
                    // SAFETY: restore kernel roots before mremap or shadow-table
                    // replacement frees/swaps page-table frames (sole hart, SIE=0).
                    unsafe { family.active_roots.restore_kernel() };
                }
                let mut view = filesystem_view(&mut filesystem);
                let process = family.processes[proc_idx].as_mut().expect("memory caller");
                let space = process.space.as_mut().expect("live space");
                let value = process.files.as_mut().expect("live file state").memory(
                    &mut view,
                    Some(&mut ext4_cache),
                    space,
                    request,
                );
                if request.number == crate::syscall::SYS_MREMAP {
                    space.mark_tlb_dirty();
                }
                family.threads[index]
                    .as_mut()
                    .expect("memory thread")
                    .context
                    .as_mut()
                    .expect("memory context")
                    .set_return(value as usize);
            }
            UserEvent::File { request }
                if matches!(
                    request.number,
                    crate::syscall::SYS_PSELECT6
                        | crate::syscall::SYS_PPOLL
                        | crate::syscall::SYS_EPOLL_PWAIT
                        | crate::syscall::SYS_EPOLL_PWAIT2
                ) =>
            {
                let result = {
                    let thread = family.threads[index].as_mut().expect("poll thread");
                    let process = family.processes[proc_idx].as_mut().expect("poll process");
                    let r = thread
                        .start_poll(process, request)
                        .map_or_else(|e| e, |()| 0);
                    if r == 0 {
                        if let State::Polling { fds, .. } = &thread.state {
                            if let Some(files) = process.files.as_ref() {
                                fds.register_waiters(files, index as u16);
                            }
                        }
                    }
                    r
                };
                family.threads[index]
                    .as_mut()
                    .expect("poll thread")
                    .context
                    .as_mut()
                    .expect("poll context")
                    .set_return(result as usize);
            }
            UserEvent::File { request } => {
                if let Some(deadline) = fast_pre_wait {
                    let timed_out = deadline.is_some_and(|at| crate::arch::time::ticks() >= at);
                    let thread = family.threads[index].as_mut().expect("fast wait thread");
                    if timed_out {
                        let timeout_err = if matches!(
                            request.number,
                            crate::syscall::SYS_MQ_TIMEDSEND | crate::syscall::SYS_MQ_TIMEDRECEIVE
                        ) {
                            -110i64
                        } else {
                            -11i64
                        };
                        thread
                            .context
                            .as_mut()
                            .expect("fast wait context")
                            .set_return(timeout_err as usize);
                        thread.state = State::Ready;
                    } else {
                        family.file_blocks = family.file_blocks.saturating_add(1);
                        thread.state = State::FileWaiting(request, deadline);
                        if let Some(files) = family.processes[proc_idx]
                            .as_ref()
                            .and_then(|p| p.files.as_ref())
                        {
                            files.register_file_waiter(request, index as u16);
                        }
                    }
                } else {
                    family.service_file(index, &open_files, &mut filesystem, request, false);
                }
            }
            UserEvent::ExitThread(code) => {
                if let Some(woken_idx) = family.exit_thread(index, code) {
                    if rt_len == 0
                        && !any_timers
                        && !family.wait_event_dirty
                        && family.zombie_count == 0
                        && family.threads[woken_idx].as_ref().is_some_and(|t| {
                            matches!(t.state, State::Ready)
                                && t.signals.pending_mask() == 0
                                && family.processes[t.proc_idx].as_ref().is_some_and(|p| {
                                    p.stopped_signal.is_none() && p.signals.pending_mask() == 0
                                })
                        })
                    {
                        #[cfg(feature = "disk-suite")]
                        if ready_snapshot > 1 && active_slice_deadline.is_none() {
                            let now = crate::arch::time::ticks();
                            active_slice_deadline = slice_quantum.map(|q| now.saturating_add(q));
                            last_slice_thread = Some(woken_idx);
                            crate::arch::watchdog::publish_alarm(active_slice_deadline, None);
                        }
                        fast_resume = Some(woken_idx);
                        cursor = woken_idx + 1;
                    }
                } else {
                    ready_snapshot = ready_snapshot.saturating_sub(1);
                    if rt_len == 0
                        && !any_waiters
                        && !any_timers
                        && !family.wait_event_dirty
                        && family.zombie_count == 0
                        && (1..=32).contains(&ready_snapshot)
                        && family.thread_high > 0
                    {
                        let bound = family.thread_high;
                        let start = cursor % bound;
                        if let Some(target_idx) = (0..bound).find_map(|off| {
                            let cand = (start + off) % bound;
                            family.threads[cand]
                                .as_ref()
                                .is_some_and(|t| {
                                    matches!(t.state, State::Ready)
                                        && t.signals.pending_mask() == 0
                                        && family.processes[t.proc_idx].as_ref().is_some_and(|p| {
                                            p.stopped_signal.is_none()
                                                && p.signals.pending_mask() == 0
                                        })
                                })
                                .then_some(cand)
                        }) {
                            #[cfg(feature = "disk-suite")]
                            if ready_snapshot > 1 && active_slice_deadline.is_none() {
                                let now = crate::arch::time::ticks();
                                active_slice_deadline =
                                    slice_quantum.map(|q| now.saturating_add(q));
                                last_slice_thread = Some(target_idx);
                                crate::arch::watchdog::publish_alarm(active_slice_deadline, None);
                            }
                            fast_resume = Some(target_idx);
                            cursor = target_idx + 1;
                        }
                    }
                }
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
            UserEvent::Yielded => {}
            UserEvent::PageFault { fault } => {
                let (read_fault, write_fault, exec_fault) = {
                    #[cfg(target_arch = "riscv64")]
                    {
                        (fault.cause == 13, fault.cause == 15, fault.cause == 12)
                    }
                    #[cfg(target_arch = "loongarch64")]
                    {
                        (
                            fault.cause == 1,
                            matches!(fault.cause, 2 | 4),
                            fault.cause == 3,
                        )
                    }
                };
                let process = family.processes[proc_idx].as_mut().expect("fault process");
                let space = process.space.as_mut().expect("live space");
                let cow_resolved =
                    write_fault && matches!(space.resolve_cow_fault(fault.fault_address), Ok(true));
                let demand_resolved = !cow_resolved
                    && matches!(
                        space.resolve_demand_fault(
                            fault.fault_address,
                            read_fault,
                            write_fault,
                            exec_fault,
                        ),
                        Ok(true)
                    );
                if cow_resolved || demand_resolved {
                    if demand_resolved {
                        crate::arch::paging::flush_demand_va(space.asid(), fault.fault_address);
                    }
                } else {
                    let user_sp = family.threads[index]
                        .as_ref()
                        .expect("fault thread")
                        .context
                        .as_ref()
                        .expect("fault context")
                        .stack_pointer();
                    let stack_candidate = fault.fault_address >= gensokyo::mm::user::STACK_GROW_LOW
                        && fault.fault_address < gensokyo::mm::user::USER_VA_END
                        && fault.fault_address >= user_sp.saturating_sub(4096)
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
                    let grew =
                        stack_candidate && space.grow_stack_page(fault.fault_address).is_ok();
                    if grew {
                        crate::arch::paging::flush_demand_va(space.asid(), fault.fault_address);
                    } else {
                        let process = family.processes[proc_idx].as_mut().expect("fault process");
                        let space = process.space.as_mut().expect("live space");
                        let fault_ctx = *family.threads[index]
                            .as_ref()
                            .expect("fault thread")
                            .context
                            .as_ref()
                            .expect("fault context");
                        if !space.file_eof_fault(fault.fault_address)
                            && family.threads[index]
                                .as_mut()
                                .expect("fault thread")
                                .deliver_fault_signal(
                                    &mut process.signals,
                                    space,
                                    fault_ctx,
                                    fault.fault_address,
                                )
                                .is_ok()
                        {
                            // Caught SIGSEGV handler frame installed; keep user roots
                            // active and resume directly into handler without flushing TLB.
                        } else {
                            // SAFETY: restore kernel roots before dropping the faulting
                            // address space on the sole hart with SIE=0.
                            unsafe { family.active_roots.restore_kernel() };
                            family.stop_process(proc_idx, Some(index), UserEnd::Faulted(fault));
                        }
                    }
                }
            }
            UserEvent::Fork {
                stack,
                flags,
                parent_tid,
                child_tid,
                tls,
            } => {
                rt_proc_ready = true;
                if flags & crate::syscall::CLONE_THREAD != 0 {
                    if let Some(child_slot) =
                        family.spawn_thread(index, stack, flags, parent_tid, child_tid, tls)
                    {
                        if rt_len > 0 {
                            let is_rt_proc = rt_slots[..rt_len].iter().any(|&s| {
                                family.threads[s as usize]
                                    .as_ref()
                                    .is_some_and(|t| t.proc_idx == proc_idx && t.sched_priority > 0)
                            });
                            if is_rt_proc {
                                for s in [index as u16, child_slot as u16] {
                                    if family.threads[s as usize]
                                        .as_ref()
                                        .is_some_and(|t| t.sched_priority == 0)
                                        && rt_sibling_len < rt_sibling_slots.len()
                                        && !rt_sibling_slots[..rt_sibling_len].contains(&s)
                                    {
                                        rt_sibling_slots[rt_sibling_len] = s;
                                        rt_sibling_len += 1;
                                    }
                                }
                            }
                        } else if !any_timers
                            && !any_waiters
                            && !family.wait_event_dirty
                            && family.zombie_count == 0
                            && family.thread_high <= 32
                        {
                            ready_snapshot = ready_snapshot.saturating_add(1);
                            if ready_snapshot <= 32
                                && completed_calls + shared_heavy_cost + fast_consumed
                                    < quantum_limit
                                && family.threads[index].as_ref().is_some_and(|t| {
                                    matches!(t.state, State::Ready)
                                        && t.signals.pending_mask() == 0
                                        && family.processes[t.proc_idx].as_ref().is_some_and(|p| {
                                            p.stopped_signal.is_none()
                                                && p.signals.pending_mask() == 0
                                        })
                                })
                            {
                                // Arm the preemption slice when transitioning from 1 to >1
                                // runnable threads so pure-CPU spin loops cannot starve the
                                // newly spawned thread by skipping the slow scheduler path.
                                #[cfg(feature = "disk-suite")]
                                if ready_snapshot > 1 && active_slice_deadline.is_none() {
                                    let now = crate::arch::time::ticks();
                                    active_slice_deadline =
                                        slice_quantum.map(|q| now.saturating_add(q));
                                    last_slice_thread = Some(index);
                                    crate::arch::watchdog::publish_alarm(
                                        active_slice_deadline,
                                        None,
                                    );
                                }
                                fast_resume = Some(index);
                            }
                        }
                    }
                } else {
                    family.fork(index, stack, flags, parent_tid, child_tid, kernel);
                }
            }
            UserEvent::Wait {
                pid,
                status,
                rusage,
                options,
            } => {
                let thread = family.threads[index].as_mut().expect("waiting thread");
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
                    nohang: options & 1 != 0,
                    siginfo: 0,
                    nowait: false,
                    is_waitid: false,
                    want_exited: true,
                    want_stopped: options & 2 != 0,
                    want_continued: options & 8 != 0,
                });
                any_child_wait = true;
                family.wait_event_dirty = true;
            }
        }
        if !fast_continue_event {
            if let Some(p) = family.processes[proc_idx].as_mut() {
                p.cred_dirty = true;
            }
        }
        if let Some(kind) = prof_evt_kind {
            let dt = crate::perf_prof::now().wrapping_sub(event_t0);
            crate::perf_prof::record_event(kind, dt);
            if let Some(nr) = prof_slow_nr {
                crate::perf_prof::record_slow_syscall(nr, dt);
            }
        }
        // O(rt_len) check that every tracked RT thread is still sleeping well
        // before its wakeup deadline so background SCHED_OTHER threads (e.g.
        // 400 hackbench workers during cyclictest) avoid 100us 3-pass scans.
        let rt_all_sleeping = |now_t: u64, slots: &[u16], threads: &[Option<Thread>]| -> bool {
            for &slot in slots {
                let Some(t) = threads[slot as usize].as_ref() else {
                    continue;
                };
                if t.sched_priority <= 0 {
                    continue;
                }
                match t.state {
                    State::ClockSleeping(sleep)
                        if now_t.saturating_add(RT_GUARD_TICKS) < sleep.deadline => {}
                    _ => return false,
                }
            }
            true
        };
        if keep_slice_cursor
            && family.threads[index]
                .as_ref()
                .is_some_and(|thread| matches!(thread.state, State::Ready))
        {
            completed_calls += shared_heavy_cost + fast_consumed;
            if completed_calls < quantum_limit {
                if current_prio == 0 && was_started {
                    cursor = index;
                }
                let timers_clear = !any_timers
                    || min_timer_deadline.is_some_and(|dl| crate::cpu::last_stamp() < dl);
                let rt_bg_clear = rt_len > 0
                    && !rt_overflow
                    && timers_clear
                    && current_prio == 0
                    && !rt_proc_ready
                    && rt_all_sleeping(
                        crate::arch::time::ticks(),
                        &rt_slots[..rt_len],
                        &family.threads,
                    );
                if fast_continue_event
                    && timers_clear
                    && (!any_waiters || rt_bg_clear)
                    && family.threads[index].as_ref().is_some_and(|t| {
                        t.signals.pending_mask() == 0
                            && family.processes[t.proc_idx].as_ref().is_some_and(|p| {
                                p.stopped_signal.is_none() && p.signals.pending_mask() == 0
                            })
                    })
                {
                    fast_resume = Some(index);
                }
            } else {
                completed_calls = 0;
                if current_prio == 0 && was_started {
                    cursor = index + 1;
                }
            }
        } else {
            completed_calls = 0;
            if current_prio == 0 && was_started {
                cursor = index + 1;
            }
            // O(1) direct pipe/socket handoff: when the current thread just
            // blocked on an untimed I/O wait after waking a peer via pipe/socket
            // I/O, dispatch that peer directly without O(N) scheduler scans.
            let handoff_now = crate::cpu::last_stamp();
            let timers_clear = !any_timers || min_timer_deadline.is_some_and(|dl| handoff_now < dl);
            let current_blocked = family.threads[index]
                .as_ref()
                .is_some_and(|t| match &t.state {
                    State::FileWaiting(_, None) => true,
                    State::Polling { timeout, .. } => {
                        timeout.is_none_or(|to| handoff_now < to.deadline)
                    }
                    _ => false,
                });
            let handoff_rt_ok = if rt_len == 0 {
                ready_snapshot <= 1 && direct_io_handoffs < 1024
            } else {
                !rt_overflow
                    && !any_timers
                    && current_prio == 0
                    && !rt_proc_ready
                    && direct_io_handoffs < 16
                    && rt_all_sleeping(
                        crate::arch::time::ticks(),
                        &rt_slots[..rt_len],
                        &family.threads,
                    )
            };
            if current_blocked && handoff_rt_ok && timers_clear && !family.wait_event_dirty {
                if let Some(target_idx) = gensokyo::pipe::take_io_wake_hint() {
                    if target_idx != index && target_idx < family.thread_high {
                        enum HandoffKind {
                            File(crate::syscall::FileRequest),
                            Poll(usize),
                        }
                        let candidate = family.threads[target_idx].as_ref().and_then(|t| {
                            if t.signals.pending_mask() != 0 {
                                return None;
                            }
                            let p = family.processes[t.proc_idx].as_ref()?;
                            if p.stopped_signal.is_some() || p.signals.pending_mask() != 0 {
                                return None;
                            }
                            match t.state {
                                State::FileWaiting(t_req, None) => Some(HandoffKind::File(t_req)),
                                State::Polling { .. } => Some(HandoffKind::Poll(t.proc_idx)),
                                _ => None,
                            }
                        });
                        if let Some(kind) = candidate {
                            match kind {
                                HandoffKind::File(target_req) => {
                                    let fast_done = {
                                        let t = family.threads[target_idx]
                                            .as_mut()
                                            .expect("handoff thread");
                                        let p = family.processes[t.proc_idx]
                                            .as_mut()
                                            .expect("handoff process");
                                        if let (Some(files), Some(space), Some(saved)) =
                                            (p.files.as_ref(), p.space.as_mut(), t.context.as_mut())
                                        {
                                            let slot = &mut pipe_read_cache[target_idx & 127];
                                            let mut entry = if slot.0 == target_idx as u16 {
                                                (slot.1, slot.2, slot.3)
                                            } else {
                                                (u64::MAX, usize::MAX, 0)
                                            };
                                            if let Some(val) = files.fast_pipe_handoff_read(
                                                space, target_req, &mut entry,
                                            ) {
                                                *slot =
                                                    (target_idx as u16, entry.0, entry.1, entry.2);
                                                saved.set_return(val as usize);
                                                t.state = State::Ready;
                                                true
                                            } else {
                                                false
                                            }
                                        } else {
                                            false
                                        }
                                    };
                                    if !fast_done {
                                        family.service_file(
                                            target_idx,
                                            &open_files,
                                            &mut filesystem,
                                            target_req,
                                            true,
                                        );
                                    }
                                }
                                HandoffKind::Poll(t_proc_idx) => {
                                    if let (Some(t), Some(p)) = (
                                        family.threads[target_idx].as_mut(),
                                        family.processes[t_proc_idx].as_mut(),
                                    ) {
                                        if let (Some(files), Some(space)) =
                                            (p.files.as_ref(), p.space.as_mut())
                                        {
                                            t.check_poll_ready(files, space, handoff_now);
                                        }
                                    }
                                }
                            }
                            if family.threads[target_idx]
                                .as_ref()
                                .is_some_and(|t| matches!(t.state, State::Ready))
                            {
                                fast_resume = Some(target_idx);
                                handoff_stamp = Some(handoff_now);
                                direct_io_handoffs += 1;
                                cursor = target_idx + 1;
                            }
                        }
                    }
                }
            }
        }
        if fast_resume != Some(index) {
            if keep_identity_on_self_resume {
                user_identity_clear();
            }
            if cpu_active {
                let delta = if let Some(stamp) = handoff_stamp {
                    crate::cpu::finish_at(stamp)
                } else {
                    crate::cpu::finish()
                };
                cpu_active = false;
                if let Some(thread) = family.threads[index].as_mut() {
                    thread.own_cpu.add(delta);
                }
                if let Some(process) = family.processes[proc_idx].as_mut() {
                    process.usage.own.add(delta);
                }
            }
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
    (euid, egid): (u32, u32),
) -> Result<(crate::file::Node, u64, Vec<u8>), i64> {
    use gensokyo::exec::{script_header, MAX_SCRIPT_DEPTH, SCRIPT_HEADER_BYTES};
    let mut resolved = resolve_proc_exe(original_path, current_pid, current_exec_path)?;
    let (mut node, mut size) = open_exec_image(view, &resolved, euid, egid)?;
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
        (node, size) = open_exec_image(view, &path, euid, egid)?;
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
    euid: u32,
    egid: u32,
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
    if euid != 0 {
        let shift = if euid == metadata.uid {
            6
        } else if egid == metadata.gid {
            3
        } else {
            0
        };
        if ((metadata.mode >> shift) & 1) == 0 {
            return Err(-13);
        }
    }
    if metadata.mode & 0o6000 != 0 {
        return Err(-95);
    }
    if metadata.size == 0 || metadata.size > crate::user_elf::MAX_STREAMED_PROGRAM_BYTES {
        return Err(-8);
    }
    Ok((node, metadata.size))
}

#[inline]
fn ensure_ext4_cache<'a, 'pool, 'storage>(
    slot: &'a mut Option<
        alloc::boxed::Box<gensokyo::mm::ext4_cache::Ext4PageCache<'pool, 'storage>>,
    >,
) -> Option<&'a mut gensokyo::mm::ext4_cache::Ext4PageCache<'pool, 'storage>> {
    if cfg!(feature = "user-probe") {
        return None;
    }
    if slot.is_none() {
        let cache = gensokyo::mm::ext4_cache::Ext4PageCache::try_new()?;
        let boxed = alloc::boxed::Box::try_new(cache).ok()?;
        *slot = Some(boxed);
    }
    slot.as_deref_mut()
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
