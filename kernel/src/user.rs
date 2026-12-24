//! Single-active-slice user-mode runner.
//!
//! The runner owns the switch between the kernel root and the user root. The
//! kernel root is restored and the TLB invalidated before the caller may drop
//! the user address space, so no user frame can stay reachable afterwards.

use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use gensokyo::mm::user::UserAddressSpace;
use gensokyo::mm::PhysAddr;

/// Terminal reason a user program stopped; no suspended context belongs here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserEnd {
    /// The program called `exit` with this code.
    Exited(i32),
    /// Default terminating signal; no handler or shared signal state implied.
    #[cfg(any(feature = "user-elf", feature = "disk-elf"))]
    Signaled(u8),
    /// The program took a fault.
    Faulted(UserFault),
    /// The wall-clock run budget expired. This is not an exit or assertion.
    #[cfg(feature = "disk-suite")]
    TimedOut { deadline: u64, observed: u64 },
}

/// One entry-slice result. Non-terminal user state is saved in-place into the
/// caller's `UserContext` slot (`ACTIVE_CONTEXT_DST`) on trap exit so slice
/// transitions never copy ~560 bytes of GPR/FP state through `UserEvent`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserEvent {
    Process {
        request: crate::syscall::ProcessRequest,
    },
    Thread {
        request: crate::syscall::ThreadRequest,
    },
    Signal {
        request: crate::syscall::SignalRequest,
    },
    Memory {
        request: crate::syscall::MemoryRequest,
    },
    File {
        request: crate::syscall::FileRequest,
    },
    Stopped(UserEnd),
    #[allow(dead_code)]
    ExitThread(i32),
    PageFault {
        fault: UserFault,
    },
    Yielded,
    Fork {
        stack: usize,
        flags: usize,
        parent_tid: usize,
        child_tid: usize,
        tls: usize,
    },
    Wait {
        pid: isize,
        status: usize,
        rusage: usize,
        options: u32,
    },
}
const _: () = assert!(core::mem::size_of::<UserEnd>() <= 32);
const _: () = assert!(core::mem::size_of::<UserEvent>() <= 64);

/// Details of a fault taken in user mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserFault {
    /// The exception cause without the interrupt bit.
    pub cause: usize,
    /// The faulting address.
    pub fault_address: usize,
    /// The faulting program counter.
    pub program_counter: usize,
}

/// Shared single-hart context read directly by `trap.S` for the pure-assembly
/// express regular-RAM-file fast path (`lseek`, single-page aligned `read`/
/// `pread64`/`write`/`pwrite64`) and shared with Rust fast-syscall handlers.
///
/// Field offsets are passed to `global_asm!` via `core::mem::offset_of!`.
/// `enabled` stays `0` outside live `FastFileGuard` slices (and under
/// `user-probe` / `perf-profile` builds), so non-elf and profiling runs never
/// enter the pure-assembly fast lane.
#[repr(C)]
#[allow(dead_code)]
pub struct ExpressAsmCtx {
    pub cached_fd: usize,
    pub desc_offset_ptr: *mut u64,
    pub file_ptrs: *const *mut u8,
    pub file_len_ptr: *mut usize,
    pub file_cap: usize,
    pub user_va_page: usize,
    pub user_pa_rw: usize,
    pub user2_va_page: usize,
    pub user2_pa_rw: usize,
    pub iov_va_page: usize,
    pub iov_pa: usize,
    pub clock_va_page: usize,
    pub clock_pa_rw: usize,
    pub non_ram_fd_mask: u64,
    pub null_write_fd_mask: u64,
    pub zero_read_fd_mask: u64,
    pub futex_waiter_bloom: u64,
    pub budget: usize,
    pub budget_step: usize,
    pub fsize_limit: u64,
    pub cached_flags: u32,
    pub cached_pid: u32,
    pub cached_ppid: u32,
    pub cached_tid: u32,
    pub enabled: u8,
    pub mtime_synced: u8,
    pub watchdog_stride: u8,
    pub _pad_u8: u8,
}

#[allow(dead_code)]
pub struct ExpressAsmCell(pub core::cell::UnsafeCell<ExpressAsmCtx>);

// SAFETY: accessed exclusively on the sole hart with S/PLV0 interrupts masked
// (`SIE=0` / `CRMD.IE=0`); never accessed concurrently from another hart or
// nested trap.
unsafe impl Sync for ExpressAsmCell {}

/// Sentinel stored in `ExpressAsmCtx::cached_fd` when no regular RAM-file fd
/// is cached. Any 32-bit `sext.w` / `slli.w` sign-extended user fd has bits
/// `63..=32` equal to all `0` or all `1`, so `1 << 32` (`0x1_0000_0000`) is
/// mathematically unreachable for every valid or negative user fd (including
/// `fd = -1`, which sign-extends to `usize::MAX`).
#[allow(dead_code)]
pub const EXPRESS_INVALID_FD: usize = 1usize << 32;

#[used]
#[no_mangle]
#[allow(dead_code)]
pub static EXPRESS_ASM_CTX: ExpressAsmCell =
    ExpressAsmCell(core::cell::UnsafeCell::new(ExpressAsmCtx {
        cached_fd: EXPRESS_INVALID_FD,
        desc_offset_ptr: core::ptr::null_mut(),
        file_ptrs: core::ptr::null(),
        file_len_ptr: core::ptr::null_mut(),
        file_cap: 0,
        user_va_page: usize::MAX,
        user_pa_rw: 0,
        user2_va_page: usize::MAX,
        user2_pa_rw: 0,
        iov_va_page: usize::MAX,
        iov_pa: 0,
        clock_va_page: usize::MAX,
        clock_pa_rw: 0,
        non_ram_fd_mask: 0,
        null_write_fd_mask: 0,
        zero_read_fd_mask: 0,
        futex_waiter_bloom: 0,
        budget: 0,
        budget_step: 1,
        fsize_limit: u64::MAX,
        cached_flags: 0,
        cached_pid: 0,
        cached_ppid: 0,
        cached_tid: 0,
        enabled: 0,
        mtime_synced: 0,
        watchdog_stride: 0,
        _pad_u8: 0,
    }));

/// Single-hart clock parameters read directly by `trap.S` `.Ltry_asm_clock`
/// for pure-assembly `clock_gettime(113)` and `gettimeofday(169)`.
/// `tick_ns == 0` disables the assembly path (non-integer ns/tick fallback).
#[repr(C)]
#[allow(dead_code)]
pub struct ClockAsmCtx {
    pub origin: u64,
    pub freq: u64,
    pub tick_ns: u64,
    pub rt_tick: u64,
    pub rt_sec: i64,
    pub rt_ns: i64,
    pub rt_valid: u8,
    pub _pad: [u8; 7],
}

#[allow(dead_code)]
pub struct ClockAsmCell(pub core::cell::UnsafeCell<ClockAsmCtx>);

// SAFETY: updated only on the sole hart with S/PLV0 interrupts masked.
unsafe impl Sync for ClockAsmCell {}

#[used]
#[no_mangle]
#[allow(dead_code)]
pub static CLOCK_ASM_CTX: ClockAsmCell = ClockAsmCell(core::cell::UnsafeCell::new(ClockAsmCtx {
    origin: 0,
    freq: 0,
    tick_ns: 0,
    rt_tick: 0,
    rt_sec: 0,
    rt_ns: 0,
    rt_valid: 0,
    _pad: [0; 7],
}));

/// Publish monotonic clock parameters for the pure-assembly clock fast path.
pub fn publish_clock_asm_monotonic(freq: u64, origin: u64) {
    let tick_ns = if freq != 0 && 1_000_000_000 % freq == 0 {
        1_000_000_000 / freq
    } else {
        0
    };
    // SAFETY: sole hart, S/PLV0 interrupts disabled.
    unsafe {
        let clk = &mut *CLOCK_ASM_CTX.0.get();
        clk.origin = origin;
        clk.freq = freq;
        clk.tick_ns = tick_ns;
    }
}

/// Publish realtime anchor parameters for the pure-assembly clock fast path.
#[allow(dead_code)]
pub fn publish_clock_asm_realtime(tick: u64, sec: i64, ns: i64) {
    // SAFETY: sole hart, S/PLV0 interrupts disabled.
    unsafe {
        let clk = &mut *CLOCK_ASM_CTX.0.get();
        clk.rt_tick = tick;
        clk.rt_sec = sec;
        clk.rt_ns = ns;
        clk.rt_valid = u8::from(sec >= 0 && (0..1_000_000_000).contains(&ns));
    }
}

/// Compact dispatch table read by `trap.S` `.Lcheck_id_sys` for non-I/O
/// syscalls `< 296` (after the 3-instruction `172..=178` identity check):
/// - `0`: slow syscall -> `.Luser_full_from_scratch`
/// - `1`: caller-saved Rust express lane (`.Ltry_fs_meta`)
/// - `3`: `futex(98)` guarded in assembly by `no_futex_waiters` & `FUTEX_WAKE`
/// - `4`: `clock_gettime(113)` / `gettimeofday(169)` pure-assembly fast lane
#[used]
#[no_mangle]
#[allow(dead_code)]
pub static EXPRESS_NON_IO_LUT: [u8; 296] = {
    let mut lut = [0u8; 296];
    lut[34] = 1; // mkdirat
    lut[35] = 1; // unlinkat
    lut[56] = 1; // openat
    lut[57] = 1; // close
    lut[72] = 1; // pselect6
    lut[79] = 1; // newfstatat
    lut[80] = 1; // fstat
    lut[98] = 3; // futex (uncontended FUTEX_WAKE guard)
    lut[99] = 1; // set_robust_list
    lut[113] = 4; // clock_gettime (pure-asm fast lane)
    lut[134] = 1; // rt_sigaction
    lut[135] = 1; // rt_sigprocmask
    lut[169] = 4; // gettimeofday (pure-asm fast lane)
    lut[206] = 1; // sendto
    lut[207] = 1; // recvfrom
    lut[291] = 1; // statx
    lut
};

/// The user address space that is currently running.
///
/// The pointer is installed by the runner for the duration of one user slice
/// and cleared before the space is dropped, so the trap handler can never
/// observe a stale address space.
static ACTIVE_USER_SPACE: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

/// Pending event of one completed user-entry slice, consumed before reentry.
static mut USER_OUTCOME: Option<UserEvent> = None;

/// Destination `UserContext` for the currently running slice; written directly
/// on non-terminal trap exit so context switches avoid copying 560+ bytes.
static ACTIVE_CONTEXT_DST: AtomicPtr<crate::arch::user::UserContext> =
    AtomicPtr::new(core::ptr::null_mut());

/// Fallback context slot used only by standalone single-program probes where
/// no `Thread` context slot is installed.
static mut STANDALONE_CONTEXT: crate::arch::user::UserContext =
    crate::arch::user::UserContext::ZERO;

/// Return the writable `UserContext` destination for the active user slice.
///
/// # Safety
/// Sole hart with interrupts disabled while handling a user trap; the caller
/// of `run_cached`/`run_context` keeps `ACTIVE_CONTEXT_DST` exclusively owned
/// for the slice (or leaves it null for standalone probes using `STANDALONE_CONTEXT`).
#[inline]
pub(crate) unsafe fn active_context_dst() -> *mut crate::arch::user::UserContext {
    let ptr = ACTIVE_CONTEXT_DST.load(Ordering::Relaxed);
    if !ptr.is_null() {
        ptr
    } else {
        core::ptr::addr_of_mut!(STANDALONE_CONTEXT)
    }
}

/// Update the writable `UserContext` destination during an in-trap direct switch.
///
/// # Safety
/// Sole hart with interrupts disabled inside a user trap; `ptr` must remain live
/// and exclusively owned until the active user slice unwinds.
#[inline]
#[allow(dead_code)]
pub(crate) unsafe fn set_active_context_dst(ptr: *mut crate::arch::user::UserContext) {
    ACTIVE_CONTEXT_DST.store(ptr, Ordering::Relaxed);
}

/// Install the running user address space.
///
/// # Safety
/// The pointer must stay valid until the matching clear, and nothing else may
/// use the space while it is active.
#[allow(dead_code)]
pub unsafe fn set_active_user_space(space: *mut UserAddressSpace<'_, '_>) {
    ACTIVE_USER_SPACE.store(space.cast(), Ordering::Relaxed);
}

/// Forget the running user address space.
///
/// # Safety
/// No trap may use the space afterwards.
#[allow(dead_code)]
pub unsafe fn clear_active_user_space() {
    ACTIVE_USER_SPACE.store(core::ptr::null_mut(), Ordering::Relaxed);
}

/// Guard that proves the running user address space is borrowed at most once.
static USER_SPACE_BORROWED: AtomicBool = AtomicBool::new(false);

/// Dispatch a system call against the running user address space.
///
/// # Safety
/// The caller must guarantee that a single CPU runs the kernel, that
/// interrupts stay disabled, that this call is not reentered while the borrow
/// is live, and that the running user address space stays alive and unchanged
/// for the whole call. The borrow guard only refuses a second, overlapping
/// borrow; the space lifetime, its mapping and the reentrancy precondition
/// stay the responsibility of this unsafe caller.
///
/// The exclusive borrow never leaves this function, so no reference to the
/// space can outlive the call. The pool lifetime is erased inside the
/// function; only the caller can uphold that erasure.
pub(crate) unsafe fn dispatch_user_syscall(
    request: &crate::syscall::SyscallRequest,
) -> Option<crate::syscall::SyscallOutcome> {
    // Sole hart with interrupts disabled (caller safety contract): relaxed
    // load/store prevents reentrant aliasing without an atomic RMW / barrier
    // on every fast syscall.
    if USER_SPACE_BORROWED.load(Ordering::Relaxed) {
        // A borrow is already live, so the call would alias it.
        return None;
    }
    USER_SPACE_BORROWED.store(true, Ordering::Relaxed);
    let pointer = ACTIVE_USER_SPACE.load(Ordering::Relaxed);
    if pointer.is_null() {
        USER_SPACE_BORROWED.store(false, Ordering::Relaxed);
        return None;
    }
    // SAFETY: the pointer was installed by `set_active_user_space` for the
    // running user program and is cleared before the space is dropped. The
    // caller guarantees that the space outlives this call, that no other
    // borrow exists and that the pool outlives the space.
    let space = unsafe { &mut *(pointer as *mut UserAddressSpace<'static, 'static>) };
    let outcome = crate::syscall::dispatch(request, space);
    USER_SPACE_BORROWED.store(false, Ordering::Relaxed);
    Some(outcome)
}

/// Record how the user program stopped.
pub fn record_outcome(outcome: UserEnd) {
    record_event(UserEvent::Stopped(outcome));
}

/// Record that the current user thread exited via `exit(2)` (`SYS_EXIT`).
pub fn record_exit_thread(code: i32) {
    record_event(UserEvent::ExitThread(code));
}

pub fn record_yield() {
    record_event(UserEvent::Yielded);
}

pub fn record_process_event(event: UserEvent) {
    record_event(event);
}

fn record_event(outcome: UserEvent) {
    // SAFETY: one CPU and non-interruptible S-mode serialize the runner's
    // reads with the user-trap handlers' writes, one user program at a time.
    unsafe { *core::ptr::addr_of_mut!(USER_OUTCOME) = Some(outcome) };
}

/// Take the recorded outcome of the user program.
#[allow(dead_code)]
pub fn take_outcome() -> UserEvent {
    // SAFETY: as above; each serialized slice writes once before this take.
    let outcome = unsafe { *core::ptr::addr_of!(USER_OUTCOME) };
    // SAFETY: as above.
    unsafe { *core::ptr::addr_of_mut!(USER_OUTCOME) = None };
    outcome.expect("user program ended without a recorded outcome")
}

/// Query the kernel's reserved ABI registers to verify user mode preserves them.
fn kernel_call_environment() -> (usize, usize) {
    crate::arch::user::kernel_call_environment()
}

/// Run the user program at `entry` on the user stack `stack`.
///
/// `argument` is passed to the program in its first argument register. The
/// kernel root is restored before this function returns, so the caller can drop
/// the user address space safely.
///
/// # Safety
/// `space` must point to a live user address space whose mappings are
/// complete and its kernel half covers the code, continuation and trusted
/// stacks. User PC/SP may be invalid for directed fault probes; neither is
/// dereferenced in S-mode. No other space reference is used during a slice.
#[allow(dead_code)]
pub unsafe fn run_user(
    space: *mut UserAddressSpace<'_, '_>,
    kernel_roots: [PhysAddr; 2],
    entry: usize,
    stack: usize,
    argument: usize,
) -> UserEnd {
    // A convenience for single-program probes. The ELF dispatcher uses the
    // slice APIs directly so it can track handoffs and later select tasks.
    let mut context = crate::arch::user::UserContext::ZERO;
    let ctx_ptr = &mut context as *mut crate::arch::user::UserContext;
    let mut event = unsafe {
        run_context(
            space,
            kernel_roots,
            ctx_ptr,
            Entry::Fresh {
                entry,
                stack,
                argument,
            },
            true,
        )
    };
    loop {
        match event {
            UserEvent::File { request } => {
                // SAFETY: run_context restored the kernel root and cleared
                // its active pointer; this runner still owns the live space
                // exclusively, and the borrow ends before the next U slice.
                context.set_return(
                    unsafe { crate::syscall::standalone_file(request, &mut *space) } as usize,
                );
                event = unsafe { run_context(space, kernel_roots, ctx_ptr, Entry::Saved, true) };
            }
            UserEvent::Stopped(end) => return end,
            UserEvent::ExitThread(code) => return UserEnd::Exited(code),
            UserEvent::PageFault { fault } => return UserEnd::Faulted(fault),
            UserEvent::Yielded => {
                event = unsafe { run_context(space, kernel_roots, ctx_ptr, Entry::Saved, true) };
            }
            UserEvent::Fork { .. }
            | UserEvent::Wait { .. }
            | UserEvent::Memory { .. }
            | UserEvent::Process { .. }
            | UserEvent::Signal { .. }
            | UserEvent::Thread { .. } => {
                // This convenience owns no process table/queue. Production
                // ELF runs use the family dispatcher; standalone probes
                // explicitly report an unsupported request, never a fake PID.
                crate::syscall::record_unsupported(context.syscall_number());
                context.set_return(crate::syscall::ERRNO_ENOSYS as usize);
                event = unsafe { run_context(space, kernel_roots, ctx_ptr, Entry::Saved, true) };
            }
        }
    }
}

/// Enter one fresh slice. Returns only after restoring the kernel root and
/// clearing the active-space pointer, including a nonterminal suspension.
///
/// # Safety
/// Same mapping/lifetime and exclusive-access contract as run_user.
#[allow(dead_code)]
pub unsafe fn enter_user_slice(
    space: *mut UserAddressSpace<'_, '_>,
    kernel_roots: [PhysAddr; 2],
    context_dst: *mut crate::arch::user::UserContext,
    entry: usize,
    stack: usize,
    argument: usize,
) -> UserEvent {
    // SAFETY: inherited from this function's active-space contract.
    unsafe {
        run_context(
            space,
            kernel_roots,
            context_dst,
            Entry::Fresh {
                entry,
                stack,
                argument,
            },
            false,
        )
    }
}

enum Entry {
    Fresh {
        entry: usize,
        stack: usize,
        argument: usize,
    },
    Saved,
}

/// Tracks the currently activated hardware page-table roots across slices of
/// one `Family::run` loop on the sole hart with SIE=0, avoiding redundant root
/// switches and TLB flushes when resuming the same address space.
///
/// # Safety invariant
/// The owner must call [`Self::restore_kernel`] or [`Self::restore_if_active`]
/// before dropping, replacing, or modifying page tables of the active user
/// address space. Dropping this guard unconditionally restores `kernel_roots`.
#[allow(dead_code)]
pub struct ActiveRoots {
    kernel_roots: [PhysAddr; 2],
    active_roots: core::cell::Cell<[PhysAddr; 2]>,
    active_asid: core::cell::Cell<u16>,
}

#[allow(dead_code)]
impl ActiveRoots {
    /// Start with the kernel root active (ASID 0).
    pub fn new(kernel_roots: [PhysAddr; 2]) -> Self {
        Self {
            kernel_roots,
            active_roots: core::cell::Cell::new(kernel_roots),
            active_asid: core::cell::Cell::new(0),
        }
    }

    /// Restore `kernel_roots` (ASID 0) if a user root is currently installed.
    ///
    /// # Safety
    /// `kernel_roots` must remain a complete, live kernel mapping on the sole
    /// hart with interrupts disabled.
    pub unsafe fn restore_kernel(&self) {
        if self.active_roots.get() != self.kernel_roots || self.active_asid.get() != 0 {
            // SAFETY: caller upholds live kernel_roots on the sole hart with SIE=0.
            unsafe { crate::arch::paging::switch_roots_asid(self.kernel_roots, 0) };
            self.active_roots.set(self.kernel_roots);
            self.active_asid.set(0);
        }
    }

    /// Restore `kernel_roots` if `roots` is the currently active hardware root.
    ///
    /// # Safety
    /// Same requirements as [`Self::restore_kernel`].
    pub unsafe fn restore_if_active(&self, roots: [PhysAddr; 2]) {
        if self.active_roots.get() == roots {
            // SAFETY: caller upholds live kernel_roots on the sole hart with SIE=0.
            unsafe { self.restore_kernel() };
        }
    }

    /// Switch hardware user roots and ASID directly inside a user trap handler
    /// during an in-trap peer pipe handoff without unwinding to the scheduler.
    ///
    /// # Safety
    /// Sole hart with interrupts disabled; `space_roots` shares the live kernel
    /// half and `asid` is a valid current-generation non-zero ASID with clean TLB.
    #[inline]
    pub unsafe fn switch_in_trap(&self, space_roots: [PhysAddr; 2], asid: u16) {
        let prev_roots = self.active_roots.get();
        if prev_roots != space_roots || self.active_asid.get() != asid {
            #[cfg(target_arch = "loongarch64")]
            unsafe {
                crate::arch::paging::switch_roots_asid_pgdh(
                    space_roots,
                    asid,
                    prev_roots[1] != space_roots[1],
                );
            }
            #[cfg(not(target_arch = "loongarch64"))]
            unsafe {
                crate::arch::paging::switch_roots_asid(space_roots, asid);
            }
            self.active_roots.set(space_roots);
            self.active_asid.set(asid);
        }
    }

    /// Enter a fresh user slice while caching its active page-table roots.
    ///
    /// # Safety
    /// Same mapping/lifetime and exclusive-access contract as [`enter_user_slice`],
    /// plus the caller must restore `kernel_roots` before mutating or dropping
    /// `space`.
    pub unsafe fn enter_user_slice(
        &self,
        space: *mut UserAddressSpace<'_, '_>,
        context_dst: *mut crate::arch::user::UserContext,
        entry: usize,
        stack: usize,
        argument: usize,
    ) -> UserEvent {
        // SAFETY: caller upholds mapping/lifetime and exclusive-access contract.
        unsafe {
            self.run_cached(
                space,
                context_dst,
                Entry::Fresh {
                    entry,
                    stack,
                    argument,
                },
            )
        }
    }

    /// Resume a saved user context in-place while caching its active page-table roots.
    ///
    /// # Safety
    /// Same mapping/lifetime and exclusive-access contract as [`resume_user`],
    /// plus `context` must point to live, aligned, exclusively owned storage
    /// for the duration of the slice and the caller must restore `kernel_roots`
    /// before mutating or dropping `space`.
    pub unsafe fn resume_user(
        &self,
        space: *mut UserAddressSpace<'_, '_>,
        context: *mut crate::arch::user::UserContext,
    ) -> UserEvent {
        // SAFETY: caller upholds mapping/lifetime and exclusive-access contract.
        unsafe { self.run_cached(space, context, Entry::Saved) }
    }

    unsafe fn run_cached(
        &self,
        space: *mut UserAddressSpace<'_, '_>,
        context_dst: *mut crate::arch::user::UserContext,
        entry: Entry,
    ) -> UserEvent {
        let environment_before = kernel_call_environment();
        // SAFETY: the caller keeps `space` and `context_dst` alive and exclusively
        // owned for the whole slice.
        unsafe { set_active_user_space(space) };
        ACTIVE_CONTEXT_DST.store(context_dst, Ordering::Relaxed);
        let space_roots = unsafe { (*space).roots() };
        let cur_gen = crate::arch::paging::current_asid_gen();
        let (asid, fresh_asid) = unsafe {
            let existing = (*space).asid();
            if existing != 0 && (*space).asid_gen() == cur_gen {
                (existing, false)
            } else {
                let (gen, tag) = crate::arch::paging::alloc_asid();
                (*space).set_asid(gen, tag);
                (tag, true)
            }
        };
        let tlb_dirty = unsafe { (*space).take_tlb_dirty() };
        let pending_va_flush = unsafe { (*space).take_pending_va_flush() };
        let prev_roots = self.active_roots.get();
        if prev_roots != space_roots || self.active_asid.get() != asid {
            // SAFETY: `space_roots` shares the live kernel half and covers the
            // user slice; sole hart with interrupts disabled.
            #[cfg(target_arch = "loongarch64")]
            unsafe {
                crate::arch::paging::switch_roots_asid_pgdh(
                    space_roots,
                    asid,
                    prev_roots[1] != space_roots[1],
                );
            }
            #[cfg(not(target_arch = "loongarch64"))]
            unsafe {
                crate::arch::paging::switch_roots_asid(space_roots, asid);
            }
            self.active_roots.set(space_roots);
            self.active_asid.set(asid);
        }
        if !fresh_asid {
            if tlb_dirty {
                crate::arch::paging::flush_asid(asid);
            } else if let Some((lo, hi)) = pending_va_flush {
                #[cfg(target_arch = "loongarch64")]
                {
                    let mut va = lo & !0x1fff;
                    let end = hi & !0x1fff;
                    loop {
                        crate::arch::paging::flush_demand_va(asid, va);
                        if va >= end {
                            break;
                        }
                        va = va.wrapping_add(0x2000);
                    }
                }
                #[cfg(target_arch = "riscv64")]
                {
                    let mut va = lo & !0xfff;
                    let end = hi & !0xfff;
                    loop {
                        crate::arch::paging::flush_va(asid, va);
                        if va >= end {
                            break;
                        }
                        va = va.wrapping_add(0x1000);
                    }
                }
            }
        }
        // SAFETY: caller guarantees the user mappings; assembly returns here
        // when the slice yields, traps, or stops.
        let outcome = match entry {
            Entry::Fresh {
                entry,
                stack,
                argument,
            } => unsafe { crate::arch::user::enter_user(entry, stack, argument) },
            Entry::Saved => unsafe { crate::arch::user::resume_user(context_dst) },
        };
        ACTIVE_CONTEXT_DST.store(core::ptr::null_mut(), Ordering::Relaxed);
        let environment_after = kernel_call_environment();
        assert_eq!(
            environment_before, environment_after,
            "user slice changed kernel gp/tp"
        );
        // SAFETY: this user slice has stopped; clear the trap-visible pointer
        // while keeping `space_roots` installed for same-space resumptions.
        unsafe { clear_active_user_space() };
        outcome
    }
}

impl Drop for ActiveRoots {
    fn drop(&mut self) {
        // SAFETY: `kernel_roots` outlives `ActiveRoots` on the sole hart with SIE=0.
        unsafe { self.restore_kernel() };
    }
}

/// Resume a saved user context. No trap-frame reference survives the
/// previous return; space is published only during this one resumed slice.
///
/// # Safety
/// space remains live, its kernel half covers the continuation, and no other
/// reference to the space is used while U or its trap handler runs.
#[allow(dead_code)]
pub unsafe fn resume_user(
    space: *mut UserAddressSpace<'_, '_>,
    kernel_roots: [PhysAddr; 2],
    context: *mut crate::arch::user::UserContext,
) -> UserEvent {
    // SAFETY: the caller upholds the same mapping/lifetime contract.
    unsafe { run_context(space, kernel_roots, context, Entry::Saved, false) }
}

unsafe fn run_context(
    space: *mut UserAddressSpace<'_, '_>,
    kernel_roots: [PhysAddr; 2],
    context_dst: *mut crate::arch::user::UserContext,
    entry: Entry,
    diagnostics: bool,
) -> UserEvent {
    let environment_before = kernel_call_environment();
    // SAFETY: the caller keeps `space` and `context_dst` alive for the whole call.
    unsafe { set_active_user_space(space) };
    ACTIVE_CONTEXT_DST.store(context_dst, Ordering::Relaxed);
    // SAFETY: the space is published and its kernel half covers the code, the
    // stack and every table the kernel touches while the program runs.
    let (pc, stack) = match entry {
        Entry::Fresh { entry, stack, .. } => (entry, stack),
        Entry::Saved => unsafe { ((*context_dst).pc, (*context_dst).stack_pointer()) },
    };
    if diagnostics && matches!(entry, Entry::Fresh { .. }) {
        crate::println!(
            "Gensokyo: user mode entry, roots={:#x} entry={:#x} stack={:#x}",
            (*space).roots()[0].0,
            pc,
            stack
        );
    }
    unsafe { crate::arch::paging::activate((*space).roots()) };
    // SAFETY: the caller guarantees the user mappings; the assembly returns
    // here when the program exits or faults.
    let outcome = match entry {
        Entry::Fresh {
            entry,
            stack,
            argument,
        } => unsafe { crate::arch::user::enter_user(entry, stack, argument) },
        Entry::Saved => unsafe { crate::arch::user::resume_user(context_dst) },
    };
    ACTIVE_CONTEXT_DST.store(core::ptr::null_mut(), Ordering::Relaxed);
    // Restore the kernel root and invalidate the TLB before the user mappings
    // are destroyed, so no user frame stays reachable.
    let environment_after = kernel_call_environment();
    assert_eq!(
        environment_before, environment_after,
        "user slice changed kernel gp/tp"
    );
    // A suspended slice is inside the user's output interval. Do not insert
    // transition diagnostics into an upstream program's START/END payload.
    if diagnostics
        && matches!(
            outcome,
            UserEvent::Stopped(_) | UserEvent::ExitThread(_) | UserEvent::PageFault { .. }
        )
    {
        match outcome {
            UserEvent::Stopped(UserEnd::Exited(code)) | UserEvent::ExitThread(code) => {
                crate::println!("Gensokyo: user program exited with code {}", code)
            }
            UserEvent::Stopped(UserEnd::Faulted(fault)) | UserEvent::PageFault { fault, .. } => {
                crate::println!(
                    "Gensokyo: user fault cause={} fault-address={:#x} epc={:#x}",
                    fault.cause,
                    fault.fault_address,
                    fault.program_counter
                )
            }
            _ => {}
        }
        crate::println!(
            "Gensokyo: user mode returned gp={:#x} tp={:#x} gp-before={:#x} tp-before={:#x}",
            environment_after.0,
            environment_after.1,
            environment_before.0,
            environment_before.1
        );
    }
    // SAFETY: the kernel root is the active, complete address space.
    unsafe { crate::arch::paging::activate(kernel_roots) };
    // SAFETY: this user slice has stopped; no trap can use the space until
    // the caller explicitly installs it again for a new slice.
    unsafe { clear_active_user_space() };
    outcome
}
