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
    pub file_zero_cap: usize,
    pub dz_va_lo: usize,
    pub dz_va_hi: usize,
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
    /// Cached hot 1..=8 byte empty-pipe write target (`lat_ctx` 4B &
    /// `pipe_latency` 1B) handled directly in `trap.S` `.Lasm_pipe_write_small`.
    pub pipe_w_fd: usize,
    /// Cached blocking pipe read fd (`lat_ctx` / `pipe_latency`, works for any
    /// fd including `>= 64`) bypassing Rust express probing directly to
    /// `.Luser_full_from_scratch` -> `try_in_trap_pipe_switch`.
    pub pipe_r_fd: usize,
    pub pipe_w_buf: *mut u8,
    pub pipe_w_len_ptr: *mut usize,
    pub pipe_w_head_ptr: *mut usize,
    pub pipe_w_cow_ptr: *const usize,
    pub pipe_w_readers_ptr: *const usize,
    pub pipe_w_waiter_ptr: *mut u16,
    pub pipe_w_cost: usize,
    pub proc_sig_pending_ptr: *const u64,
    pub thread_sig_pending_ptr: *const u64,
    pub thread_sig_mask_ptr: *mut u64,
    pub sig_actions_ptr: *mut gensokyo::task::signal::SigAction,
    pub budget: usize,
    pub budget_step: usize,
    pub heavy_step: usize,
    pub stat_step: usize,
    pub fsize_limit: u64,
    pub cached_flags: u32,
    pub cached_pid: u32,
    pub cached_ppid: u32,
    pub cached_tid: u32,
    pub enabled: u8,
    pub mtime_synced: u8,
    pub watchdog_stride: u8,
    /// Bit 0: `STAT_ASM_CTX` fd slot valid (`fstat`/`AT_EMPTY_PATH`).
    /// Bit 1: `STAT_ASM_CTX` path slot valid (`newfstatat`/`statx` absolute path).
    /// Bit 2: `SELECT_ASM_CTX` slot valid (single-set all-regular `pselect6`).
    pub stat_valid: u8,
    /// Snapshot of `FileData::zero_mask` for a freshly created pre-promoted
    /// regular RAM file (`file_zero_cap != 0`): bit `p` (`p >= 1`) is 1 iff
    /// inline page `p` is already proven 100% zeroed.
    pub file_zero_mask: u8,
    /// `1` when `single_waiter` is active for `.Lasm_pipe_write_small` fairness.
    pub pipe_w_single_waiter: u8,
}

#[allow(dead_code)]
pub struct ExpressAsmCell(pub core::cell::UnsafeCell<ExpressAsmCtx>);

/// Maximum consecutive recyclable short-name files cached in `UNLINK_RUN_CTX`
/// for the pure-assembly `unlinkat(dirfd, path, 0)` fast path (`lat_fs`
/// `benchmark_rm`). Every `unlinkat` still traps into `trap.S`, verifies the
/// full user path prefix and exact NUL-terminated filename byte-for-byte, and
/// decrements the slice budget; verified unlinks are committed synchronously in
/// Rust before any other syscall, interrupt, signal, or slice exit executes.
#[allow(dead_code)]
pub const UNLINK_RUN_CAP: usize = 512;

/// Single-hart `.bss` context for pure-assembly verified `unlinkat` runs.
///
/// While `limit != 0`, `EXPRESS_ASM_CTX.enabled` is forced to `0`, so EVERY
/// other pure-assembly or Rust express path automatically exits to Rust and
/// synchronously flushes `done` verified unlinks via `flush_unlink_run_if_active`
/// before any other syscall, fault, signal, or clock read executes.
#[repr(C)]
#[allow(dead_code)]
pub struct UnlinkRunAsmCtx {
    pub va_page: usize,
    pub pa_page: usize,
    pub prefix_len: usize,
    /// Immutable validated extent. Only done advances on a successful trap.
    pub limit: usize,
    pub done: usize,
    pub start_hint: usize,
    /// Last admissible byte offset for the entire checked path window.
    pub max_offset: usize,
    pub prefix: [u8; 128],
    /// Each entry stores `[expected_word, mask]` for a `1..=7`-byte inline
    /// filename plus trailing NUL (`mask = u64::MAX >> ((7 - n) * 8)`).
    pub table: [[u64; 2]; UNLINK_RUN_CAP],
}

#[allow(dead_code)]
pub struct UnlinkRunAsmCell(pub core::cell::UnsafeCell<UnlinkRunAsmCtx>);

// SAFETY: accessed exclusively on the sole hart with S/PLV0 interrupts masked
// (`SIE=0` / `CRMD.IE=0`); never accessed concurrently from another hart or
// nested trap.
unsafe impl Sync for UnlinkRunAsmCell {}

#[used]
#[no_mangle]
#[allow(dead_code)]
pub static UNLINK_RUN_CTX: UnlinkRunAsmCell =
    UnlinkRunAsmCell(core::cell::UnsafeCell::new(UnlinkRunAsmCtx {
        va_page: usize::MAX,
        pa_page: 0,
        prefix_len: 0,
        limit: 0,
        done: 0,
        start_hint: 0,
        max_offset: 0,
        prefix: [0; 128],
        table: [[0; 2]; UNLINK_RUN_CAP],
    }));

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
        file_zero_cap: 0,
        dz_va_lo: 0,
        dz_va_hi: 0,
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
        pipe_w_fd: EXPRESS_INVALID_FD,
        pipe_r_fd: EXPRESS_INVALID_FD,
        pipe_w_buf: core::ptr::null_mut(),
        pipe_w_len_ptr: core::ptr::null_mut(),
        pipe_w_head_ptr: core::ptr::null_mut(),
        pipe_w_cow_ptr: core::ptr::null(),
        pipe_w_readers_ptr: core::ptr::null(),
        pipe_w_waiter_ptr: core::ptr::null_mut(),
        pipe_w_cost: 1,
        proc_sig_pending_ptr: core::ptr::null(),
        thread_sig_pending_ptr: core::ptr::null(),
        thread_sig_mask_ptr: core::ptr::null_mut(),
        sig_actions_ptr: core::ptr::null_mut(),
        budget: 0,
        budget_step: 1,
        heavy_step: 1,
        stat_step: 1,
        fsize_limit: u64::MAX,
        cached_flags: 0,
        cached_pid: 0,
        cached_ppid: 0,
        cached_tid: 0,
        enabled: 0,
        mtime_synced: 0,
        watchdog_stride: 0,
        stat_valid: 0,
        file_zero_mask: 0,
        pipe_w_single_waiter: 0,
    }));

/// Single-hart cached `struct stat` (128 B) / `struct statx` (256 B) payload
/// read directly by `trap.S` `.Ltry_asm_stat` (`fstat(80)`, `newfstatat(79)`,
/// `statx(291)`). Stored in `.bss` (zero kernel heap cost) and invalidated via
/// `EXPRESS_ASM_CTX.stat_valid = 0` on slice switch, fd/fs mutation, writes,
/// and VM/COW changes.
#[repr(C, align(8))]
#[allow(dead_code)]
pub struct StatAsmCtx {
    pub fd_cached: i64,
    pub fd_nr: usize,
    pub fd_empty_va: usize,
    pub fd_empty_pa: usize,
    pub fd_flags: u32,
    pub fd_mask: u32,
    pub fd_buf: [u8; 256],
    pub path_nr: usize,
    pub path_dirfd: i64,
    pub path_va: usize,
    pub path_pa_aligned: usize,
    pub path_flags: u32,
    pub path_mask: u32,
    pub path_mask_words: [u64; 6],
    pub path_exp_words: [u64; 6],
    pub path_buf: [u8; 256],
}

#[allow(dead_code)]
pub struct StatAsmCell(pub core::cell::UnsafeCell<StatAsmCtx>);

// SAFETY: accessed exclusively on the sole hart with S/PLV0 interrupts masked
// (`SIE=0` / `CRMD.IE=0`); never accessed concurrently.
unsafe impl Sync for StatAsmCell {}

#[used]
#[no_mangle]
#[allow(dead_code)]
pub static STAT_ASM_CTX: StatAsmCell = StatAsmCell(core::cell::UnsafeCell::new(StatAsmCtx {
    fd_cached: -1,
    fd_nr: 0,
    fd_empty_va: 0,
    fd_empty_pa: 0,
    fd_flags: 0,
    fd_mask: 0,
    fd_buf: [0; 256],
    path_nr: 0,
    path_dirfd: -1,
    path_va: 0,
    path_pa_aligned: 0,
    path_flags: 0,
    path_mask: 0,
    path_mask_words: [0; 6],
    path_exp_words: [0; 6],
    path_buf: [0; 256],
}));

/// Single-hart cached `pselect6(72)` state read directly by `trap.S`
/// `.Ltry_asm_pselect6` for repeated single-set all-regular-file readiness
/// polls (`lmbench Select on 100 fd's`). Stored in `.bss` (zero heap cost) and
/// invalidated via bit 2 of `EXPRESS_ASM_CTX.stat_valid` on slice switch, fd
/// mutation, or VM/COW change.
#[repr(C, align(8))]
#[allow(dead_code)]
pub struct SelectAsmCtx {
    pub nfds: i64,
    pub set_va: usize,
    pub set_pa: usize,
    pub ts_va: usize,
    pub ts_pa: usize,
    pub sig_va: usize,
    pub sig_pa: usize,
    pub w0: u64,
    pub w1: u64,
    pub w0_out: u64,
    pub w1_out: u64,
    pub ready_count: usize,
    /// `0` = readfds (`a1`), `1` = writefds (`a2`).
    pub set_is_write: u8,
    /// `1` if `nfds > 64` (verify `w0` and `w1`), `0` if `1..=64` (verify `w0`).
    pub two_words: u8,
    pub _pad: [u8; 6],
}

#[allow(dead_code)]
pub struct SelectAsmCell(pub core::cell::UnsafeCell<SelectAsmCtx>);

// SAFETY: accessed exclusively on the sole hart with S/PLV0 interrupts masked
// (`SIE=0` / `CRMD.IE=0`); never accessed concurrently.
unsafe impl Sync for SelectAsmCell {}

#[used]
#[no_mangle]
#[allow(dead_code)]
pub static SELECT_ASM_CTX: SelectAsmCell =
    SelectAsmCell(core::cell::UnsafeCell::new(SelectAsmCtx {
        nfds: 0,
        set_va: 0,
        set_pa: 0,
        ts_va: 0,
        ts_pa: 0,
        sig_va: 0,
        sig_pa: 0,
        w0: 0,
        w1: 0,
        w0_out: 0,
        w1_out: 0,
        ready_count: 0,
        set_is_write: 0,
        two_words: 0,
        _pad: [0; 6],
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
/// - `2`: `rt_sigprocmask(135)` pure-assembly fast lane
/// - `3`: `futex(98)` pure-assembly uncontended `FUTEX_WAKE` / mismatched `FUTEX_WAIT`
/// - `4`: `clock_gettime(113)` / `gettimeofday(169)` pure-assembly fast lane
/// - `5`: `newfstatat(79)` / `fstat(80)` / `statx(291)` pure-assembly cached stat lane
/// - `6`: `pselect6(72)` pure-assembly cached single-set all-regular lane
/// - `7`: `rt_sigaction(134)` pure-assembly single-threaded caught-handler lane
/// - `8`: direct full-frame fast signal trap for `kill(129)`, `tgkill(131)`, `rt_sigreturn(139)`
/// - `9`: `unlinkat(35)` direct caller-saved Rust express leaf (`flags == 0`)
/// - `10`: `openat(56)` direct caller-saved Rust express leaf
/// - `11`: `close(57)` direct caller-saved Rust express leaf
#[used]
#[no_mangle]
#[allow(dead_code)]
pub static EXPRESS_NON_IO_LUT: [u8; 296] = {
    let mut lut = [0u8; 296];
    lut[34] = 1; // mkdirat
    lut[35] = 9; // unlinkat (direct caller-saved Rust leaf when flags == 0)
    lut[56] = 10; // openat (direct caller-saved Rust leaf)
    lut[57] = 11; // close (direct caller-saved Rust leaf)
    lut[72] = 6; // pselect6 (pure-asm cached single-set regular lane)
    lut[79] = 5; // newfstatat (pure-asm cached stat lane)
    lut[80] = 5; // fstat (pure-asm cached stat lane)
    lut[98] = 3; // futex (pure-asm uncontended wake / mismatched wait)
    lut[99] = 1; // set_robust_list
    lut[113] = 4; // clock_gettime (pure-asm fast lane)
    lut[129] = 8; // kill (direct full-frame fast signal trap)
    lut[131] = 8; // tgkill (direct full-frame fast signal trap)
    lut[134] = 7; // rt_sigaction (pure-asm single-threaded caught-handler lane)
    lut[135] = 2; // rt_sigprocmask (pure-asm fast lane)
    lut[139] = 8; // rt_sigreturn (direct full-frame fast signal trap)
    lut[169] = 4; // gettimeofday (pure-asm fast lane)
    lut[198] = 1; // socket (caller-saved express)
    lut[200] = 1; // bind (caller-saved express)
    lut[203] = 1; // connect (caller-saved express)
    lut[206] = 1; // sendto
    lut[207] = 1; // recvfrom
    lut[208] = 1; // setsockopt (caller-saved express)
    lut[209] = 1; // getsockopt (caller-saved express)
    lut[214] = 1; // brk (caller-saved express)
    lut[215] = 1; // munmap (caller-saved express)
    lut[222] = 1; // mmap (caller-saved express)
    lut[226] = 1; // mprotect (caller-saved express)
    lut[233] = 1; // madvise (caller-saved express)
    lut[291] = 5; // statx (pure-asm cached stat lane)
    lut
};

/// Two-register ABI return value shared by assembly express trap trampolines
/// and Rust express handlers (`a0`/`$r4` = syscall return value, `a1`/`$r5` = 1
/// if handled, 0 to fall back). Sharing one `#[repr(C)]` layout enables
/// zero-stack-frame sibling tail calls from express leaves to slow fallbacks.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ExpressReturn {
    pub val: i64,
    pub ok: usize,
}

impl ExpressReturn {
    #[allow(dead_code)]
    pub const FALLBACK: Self = Self { val: 0, ok: 0 };

    #[allow(dead_code)]
    #[inline(always)]
    pub const fn handled(val: i64) -> Self {
        Self { val, ok: 1 }
    }
}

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
#[no_mangle]
pub static ACTIVE_CONTEXT_DST: AtomicPtr<crate::arch::user::UserContext> =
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
