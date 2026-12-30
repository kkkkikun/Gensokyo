//! LoongArch 64 PLV0 trap vector setup, exception diagnosis, and express syscall dispatch.
//!
//! Coordinates with `trap.S` via compile-time `offset_of!`/`size_of!` layout
//! bindings for `TrapFrame`, `ExpressAsmCtx`, `ClockAsmCtx`, `StatAsmCtx`, and
//! `SelectAsmCtx`. Handles user `syscall 0` fast/express lanes, Lazy FPU/FCC
//! activation (`CSR_EUEN`), page-fault and core-timer preemption callbacks,
//! and fatal PLV0 exception diagnostics.

use core::{
    arch::{asm, global_asm},
    mem::{offset_of, size_of},
};

use crate::syscall::{SyscallOutcome, SyscallRequest};
use crate::user::{UserEnd, UserFault};

#[repr(C, align(16))]
struct TrapFrame {
    registers: [usize; 32],
    era: usize,
    estat: usize,
    badv: usize,
    prmd: usize,
    crmd: usize,
    ecfg: usize,
}

const _: () = assert!(offset_of!(TrapFrame, registers) == 0);
const _: () = assert!(size_of::<TrapFrame>() == 304);
const _: () = assert!(size_of::<TrapFrame>().is_multiple_of(16));

impl TrapFrame {
    /// Snapshot the interrupted user GPRs, deferred scalar FP state, and PC.
    fn save_user_context(&self) {
        // SAFETY: sole hart in PLV0 with interrupts disabled while handling a
        // PLV3 trap; destination slot is exclusively owned by the active slice
        // and FP is saved only when hardware FP was activated or copied cross-slot.
        unsafe {
            let dst = crate::user::active_context_dst();
            gensokyo::mm::phys::copy_regs_256(
                self.registers.as_ptr(),
                (*dst).registers.as_mut_ptr(),
            );
            (*dst).pc = self.era;
            super::user::snapshot_user_fp_in_place(dst);
        }
    }
}

/// Resume the interrupted user context after a trap.
const RESUME: usize = 0;
/// End the user slice and unwind to the saved kernel continuation point.
const TERMINATE: usize = 1;
/// Fall back from `loongarch64_fast_sig_trap` to full `loongarch64_trap_handler`.
const FALLBACK_FULL: usize = 3;

#[no_mangle]
extern "C" fn loongarch64_fast_sig_trap(frame: &mut TrapFrame) -> usize {
    #[cfg(any(feature = "user-elf", feature = "disk-elf"))]
    crate::process::finish_unlinks_on_user_trap();
    #[cfg(all(
        any(feature = "user-elf", feature = "disk-elf"),
        not(feature = "user-probe")
    ))]
    {
        let nr = frame.registers[11];
        // SAFETY: sole hart in PLV0 with interrupts disabled while handling a PLV3 `syscall`.
        let fp = unsafe { super::user::capture_trap_fp_fast() };
        let handled = if nr == 139 {
            crate::process::try_fast_sigreturn(&mut frame.registers, &mut frame.era, &fp)
        } else {
            let a0 = frame.registers[4];
            let a1 = frame.registers[5];
            let a2 = frame.registers[6];
            crate::process::try_fast_self_signal(
                &mut frame.registers,
                &mut frame.era,
                nr,
                a0,
                a1,
                a2,
                Some(&fp),
            )
        };
        if handled {
            #[cfg(feature = "disk-suite")]
            return fast_signal_resume_guard(frame);
            #[cfg(not(feature = "disk-suite"))]
            return RESUME;
        }
        FALLBACK_FULL
    }
    #[cfg(not(all(
        any(feature = "user-elf", feature = "disk-elf"),
        not(feature = "user-probe")
    )))]
    {
        let _ = frame;
        FALLBACK_FULL
    }
}

use crate::user::ExpressReturn;

#[no_mangle]
extern "C" fn loongarch64_express_io(
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    nr: usize,
) -> ExpressReturn {
    #[cfg(all(
        any(feature = "user-elf", feature = "disk-elf"),
        not(feature = "user-probe")
    ))]
    {
        crate::process::try_express_io(a0, a1, a2, a3, a4, a5, nr)
    }
    #[cfg(not(all(
        any(feature = "user-elf", feature = "disk-elf"),
        not(feature = "user-probe")
    )))]
    {
        let _ = (a0, a1, a2, a3, a4, a5, nr);
        ExpressReturn::FALLBACK
    }
}

#[no_mangle]
extern "C" fn loongarch64_express_unlink(a0: usize) -> ExpressReturn {
    #[cfg(all(
        any(feature = "user-elf", feature = "disk-elf"),
        not(feature = "user-probe")
    ))]
    {
        crate::process::try_express_unlink(a0)
    }
    #[cfg(not(all(
        any(feature = "user-elf", feature = "disk-elf"),
        not(feature = "user-probe")
    )))]
    {
        let _ = a0;
        ExpressReturn::FALLBACK
    }
}

#[no_mangle]
extern "C" fn loongarch64_express_openat(a0: usize, a1: usize, a2: usize) -> ExpressReturn {
    #[cfg(all(
        any(feature = "user-elf", feature = "disk-elf"),
        not(feature = "user-probe")
    ))]
    {
        crate::process::try_express_openat(a0, a1, a2)
    }
    #[cfg(not(all(
        any(feature = "user-elf", feature = "disk-elf"),
        not(feature = "user-probe")
    )))]
    {
        let _ = (a0, a1, a2);
        ExpressReturn::FALLBACK
    }
}

#[no_mangle]
extern "C" fn loongarch64_express_close(a0: usize) -> ExpressReturn {
    #[cfg(all(
        any(feature = "user-elf", feature = "disk-elf"),
        not(feature = "user-probe")
    ))]
    {
        crate::process::try_express_close(a0)
    }
    #[cfg(not(all(
        any(feature = "user-elf", feature = "disk-elf"),
        not(feature = "user-probe")
    )))]
    {
        let _ = a0;
        ExpressReturn::FALLBACK
    }
}

global_asm!(
    include_str!("trap.S"),
    per_cpu=const super::super::local::SMP,
    cpu_entry=const core::mem::offset_of!(super::super::local::Header,entry),
    cpu_prmd=const core::mem::offset_of!(super::super::local::Header,prmd),

    frame_size = const size_of::<TrapFrame>(),
    era = const offset_of!(TrapFrame, era),
    estat = const offset_of!(TrapFrame, estat),
    badv = const offset_of!(TrapFrame, badv),
    prmd = const offset_of!(TrapFrame, prmd),
    crmd = const offset_of!(TrapFrame, crmd),
    ecfg = const offset_of!(TrapFrame, ecfg),
    kernel_r21 = const super::user::CONTEXT_R21_OFFSET,
    kernel_tp = const super::user::CONTEXT_TP_OFFSET,
    ctx_cached_fd = const offset_of!(crate::user::ExpressAsmCtx, cached_fd),
    ctx_desc_offset_ptr = const offset_of!(crate::user::ExpressAsmCtx, desc_offset_ptr),
    ctx_file_ptrs = const offset_of!(crate::user::ExpressAsmCtx, file_ptrs),
    ctx_file_len_ptr = const offset_of!(crate::user::ExpressAsmCtx, file_len_ptr),
    ctx_file_cap = const offset_of!(crate::user::ExpressAsmCtx, file_cap),
    ctx_file_zero_cap = const offset_of!(crate::user::ExpressAsmCtx, file_zero_cap),
    ctx_dz_va_lo = const offset_of!(crate::user::ExpressAsmCtx, dz_va_lo),
    ctx_dz_va_hi = const offset_of!(crate::user::ExpressAsmCtx, dz_va_hi),
    ctx_user_va_page = const offset_of!(crate::user::ExpressAsmCtx, user_va_page),
    ctx_user_pa_rw = const offset_of!(crate::user::ExpressAsmCtx, user_pa_rw),
    ctx_user2_va_page = const offset_of!(crate::user::ExpressAsmCtx, user2_va_page),
    ctx_user2_pa_rw = const offset_of!(crate::user::ExpressAsmCtx, user2_pa_rw),
    ctx_iov_va_page = const offset_of!(crate::user::ExpressAsmCtx, iov_va_page),
    ctx_iov_pa = const offset_of!(crate::user::ExpressAsmCtx, iov_pa),
    ctx_clock_va_page = const offset_of!(crate::user::ExpressAsmCtx, clock_va_page),
    ctx_clock_pa_rw = const offset_of!(crate::user::ExpressAsmCtx, clock_pa_rw),
    ctx_non_ram_fd_mask = const offset_of!(crate::user::ExpressAsmCtx, non_ram_fd_mask),
    ctx_null_write_fd_mask = const offset_of!(crate::user::ExpressAsmCtx, null_write_fd_mask),
    ctx_zero_read_fd_mask = const offset_of!(crate::user::ExpressAsmCtx, zero_read_fd_mask),
    ctx_pipe_w_fd = const offset_of!(crate::user::ExpressAsmCtx, pipe_w_fd),
    ctx_pipe_r_fd = const offset_of!(crate::user::ExpressAsmCtx, pipe_r_fd),
    ctx_pipe_w_buf = const offset_of!(crate::user::ExpressAsmCtx, pipe_w_buf),
    ctx_pipe_w_len_ptr = const offset_of!(crate::user::ExpressAsmCtx, pipe_w_len_ptr),
    ctx_pipe_w_head_ptr = const offset_of!(crate::user::ExpressAsmCtx, pipe_w_head_ptr),
    ctx_pipe_w_cow_ptr = const offset_of!(crate::user::ExpressAsmCtx, pipe_w_cow_ptr),
    ctx_pipe_w_readers_ptr = const offset_of!(crate::user::ExpressAsmCtx, pipe_w_readers_ptr),
    ctx_pipe_w_waiter_ptr = const offset_of!(crate::user::ExpressAsmCtx, pipe_w_waiter_ptr),
    ctx_pipe_w_cost = const offset_of!(crate::user::ExpressAsmCtx, pipe_w_cost),
    ctx_pipe_w_single_waiter = const offset_of!(crate::user::ExpressAsmCtx, pipe_w_single_waiter),
    ctx_budget = const offset_of!(crate::user::ExpressAsmCtx, budget),
    ctx_budget_step = const offset_of!(crate::user::ExpressAsmCtx, budget_step),
    ctx_heavy_step = const offset_of!(crate::user::ExpressAsmCtx, heavy_step),
    ctx_stat_step = const offset_of!(crate::user::ExpressAsmCtx, stat_step),
    ctx_fsize_limit = const offset_of!(crate::user::ExpressAsmCtx, fsize_limit),
    ctx_flags = const offset_of!(crate::user::ExpressAsmCtx, cached_flags),
    ctx_cached_pid = const offset_of!(crate::user::ExpressAsmCtx, cached_pid),
    ctx_cached_ppid = const offset_of!(crate::user::ExpressAsmCtx, cached_ppid),
    ctx_cached_tid = const offset_of!(crate::user::ExpressAsmCtx, cached_tid),
    ctx_enabled = const offset_of!(crate::user::ExpressAsmCtx, enabled),
    ctx_mtime_synced = const offset_of!(crate::user::ExpressAsmCtx, mtime_synced),
    ctx_stride = const offset_of!(crate::user::ExpressAsmCtx, watchdog_stride),
    ctx_stat_valid = const offset_of!(crate::user::ExpressAsmCtx, stat_valid),
    ctx_file_zero_mask = const offset_of!(crate::user::ExpressAsmCtx, file_zero_mask),
    ctx_futex_waiter_bloom = const offset_of!(crate::user::ExpressAsmCtx, futex_waiter_bloom),
    ur_va_page = const offset_of!(crate::user::UnlinkRunAsmCtx, va_page),
    ur_pa_page = const offset_of!(crate::user::UnlinkRunAsmCtx, pa_page),
    ur_prefix_len = const offset_of!(crate::user::UnlinkRunAsmCtx, prefix_len),
    ur_limit = const offset_of!(crate::user::UnlinkRunAsmCtx, limit),
    ur_done = const offset_of!(crate::user::UnlinkRunAsmCtx, done),
    ur_max_offset = const offset_of!(crate::user::UnlinkRunAsmCtx, max_offset),
    ur_prefix = const offset_of!(crate::user::UnlinkRunAsmCtx, prefix),
    ur_table = const offset_of!(crate::user::UnlinkRunAsmCtx, table),
    ctx_proc_sig_pending_ptr = const offset_of!(crate::user::ExpressAsmCtx, proc_sig_pending_ptr),
    ctx_thread_sig_pending_ptr = const offset_of!(crate::user::ExpressAsmCtx, thread_sig_pending_ptr),
    ctx_thread_sig_mask_ptr = const offset_of!(crate::user::ExpressAsmCtx, thread_sig_mask_ptr),
    ctx_sig_actions_ptr = const offset_of!(crate::user::ExpressAsmCtx, sig_actions_ptr),
    unmaskable_sig_mask = const gensokyo::task::signal::UNMASKABLE_SIG_MASK,
    st_fd_cached = const offset_of!(crate::user::StatAsmCtx, fd_cached),
    st_fd_nr = const offset_of!(crate::user::StatAsmCtx, fd_nr),
    st_fd_empty_va = const offset_of!(crate::user::StatAsmCtx, fd_empty_va),
    st_fd_empty_pa = const offset_of!(crate::user::StatAsmCtx, fd_empty_pa),
    st_fd_flags = const offset_of!(crate::user::StatAsmCtx, fd_flags),
    st_fd_mask = const offset_of!(crate::user::StatAsmCtx, fd_mask),
    st_fd_buf = const offset_of!(crate::user::StatAsmCtx, fd_buf),
    st_path_nr = const offset_of!(crate::user::StatAsmCtx, path_nr),
    st_path_dirfd = const offset_of!(crate::user::StatAsmCtx, path_dirfd),
    st_path_va = const offset_of!(crate::user::StatAsmCtx, path_va),
    st_path_pa_aligned = const offset_of!(crate::user::StatAsmCtx, path_pa_aligned),
    st_path_flags = const offset_of!(crate::user::StatAsmCtx, path_flags),
    st_path_mask = const offset_of!(crate::user::StatAsmCtx, path_mask),
    st_path_mask0 = const offset_of!(crate::user::StatAsmCtx, path_mask_words),
    st_path_mask1 = const offset_of!(crate::user::StatAsmCtx, path_mask_words) + 8,
    st_path_mask2 = const offset_of!(crate::user::StatAsmCtx, path_mask_words) + 16,
    st_path_mask3 = const offset_of!(crate::user::StatAsmCtx, path_mask_words) + 24,
    st_path_mask4 = const offset_of!(crate::user::StatAsmCtx, path_mask_words) + 32,
    st_path_mask5 = const offset_of!(crate::user::StatAsmCtx, path_mask_words) + 40,
    st_path_exp0 = const offset_of!(crate::user::StatAsmCtx, path_exp_words),
    st_path_exp1 = const offset_of!(crate::user::StatAsmCtx, path_exp_words) + 8,
    st_path_exp2 = const offset_of!(crate::user::StatAsmCtx, path_exp_words) + 16,
    st_path_exp3 = const offset_of!(crate::user::StatAsmCtx, path_exp_words) + 24,
    st_path_exp4 = const offset_of!(crate::user::StatAsmCtx, path_exp_words) + 32,
    st_path_exp5 = const offset_of!(crate::user::StatAsmCtx, path_exp_words) + 40,
    st_path_buf = const offset_of!(crate::user::StatAsmCtx, path_buf),
    sel_nfds = const offset_of!(crate::user::SelectAsmCtx, nfds),
    sel_set_va = const offset_of!(crate::user::SelectAsmCtx, set_va),
    sel_set_pa = const offset_of!(crate::user::SelectAsmCtx, set_pa),
    sel_ts_va = const offset_of!(crate::user::SelectAsmCtx, ts_va),
    sel_ts_pa = const offset_of!(crate::user::SelectAsmCtx, ts_pa),
    sel_sig_va = const offset_of!(crate::user::SelectAsmCtx, sig_va),
    sel_sig_pa = const offset_of!(crate::user::SelectAsmCtx, sig_pa),
    sel_w0 = const offset_of!(crate::user::SelectAsmCtx, w0),
    sel_w1 = const offset_of!(crate::user::SelectAsmCtx, w1),
    sel_w0_out = const offset_of!(crate::user::SelectAsmCtx, w0_out),
    sel_w1_out = const offset_of!(crate::user::SelectAsmCtx, w1_out),
    sel_ready_count = const offset_of!(crate::user::SelectAsmCtx, ready_count),
    sel_set_is_write = const offset_of!(crate::user::SelectAsmCtx, set_is_write),
    sel_two_words = const offset_of!(crate::user::SelectAsmCtx, two_words),
    clk_origin = const offset_of!(crate::user::ClockAsmCtx, origin),
    clk_freq = const offset_of!(crate::user::ClockAsmCtx, freq),
    clk_tick_ns = const offset_of!(crate::user::ClockAsmCtx, tick_ns),
    clk_rt_tick = const offset_of!(crate::user::ClockAsmCtx, rt_tick),
    clk_rt_sec = const offset_of!(crate::user::ClockAsmCtx, rt_sec),
    clk_rt_ns = const offset_of!(crate::user::ClockAsmCtx, rt_ns),
    clk_rt_valid = const offset_of!(crate::user::ClockAsmCtx, rt_valid),
);

unsafe extern "C" {
    fn loongarch64_trap_entry();
    #[cfg(any(feature = "trap-illegal", feature = "trap-nested"))]
    fn loongarch64_probe_illegal() -> !;
    #[cfg(feature = "trap-breakpoint")]
    fn loongarch64_probe_breakpoint() -> !;
}

pub fn initialize() {
    let entry = loongarch64_trap_entry as *const () as usize;
    assert_eq!(entry & 63, 0, "EENTRY must be aligned");
    // SAFETY: EENTRY points to the integer-register save stub. Zero ECFG selects
    // VS=0 (one entry) and masks local interrupts; zero SAVE0 establishes the
    // PLV0 trap-stack invariant. CRMD.IE remains disabled.
    unsafe {
        asm!(
            "csrwr {entry}, 0xc",
            "csrwr $zero, 0x4",
            "csrwr $zero, 0x30",
            entry = inout(reg) entry => _,
            options(nostack),
        );
    }
}

#[cfg(any(feature = "trap-illegal", feature = "trap-nested"))]
pub fn trigger_illegal() -> ! {
    // SAFETY: a deliberate kernel exception after installing the fatal handler.
    unsafe { loongarch64_probe_illegal() }
}

#[cfg(feature = "trap-breakpoint")]
pub fn trigger_breakpoint() -> ! {
    // SAFETY: as above; this never returns to its caller.
    unsafe { loongarch64_probe_breakpoint() }
}

#[cfg(feature = "trap-nested")]
static NESTED_PROBE_ARMED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(true);

#[cfg(feature = "trap-nested")]
static OUTER_TRAP_FRAME: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

#[cfg(feature = "trap-nested")]
const NESTED_PROBE_TARGET: usize = 0xdead_0000;

/// Report a PLV0 trap frame and deliberately fault once while live to verify
/// nested supervisor frames never overlap the outer frame.
#[cfg(feature = "trap-nested")]
fn nested_probe(frame: &TrapFrame) {
    let address = frame as *const TrapFrame as usize;
    let size = core::mem::size_of::<TrapFrame>();
    let outer = OUTER_TRAP_FRAME.load(core::sync::atomic::Ordering::Relaxed);
    // `$t0` is `$r12` on LoongArch64; verify outer frame slot 12 remained intact.
    let outer_t0 = if outer == 0 {
        0
    } else {
        // SAFETY: the outer frame sits live on the kernel stack until fatal exit.
        unsafe { core::ptr::read_volatile((outer + 12 * size_of::<usize>()) as *const usize) }
    };
    crate::println!(
        "Gensokyo: nested trap probe frame={:#x} frame-size={} interrupted-sp={:#x} outer-frame={:#x} outer-t0={:#x}",
        address,
        size,
        frame.registers[3],
        outer,
        outer_t0
    );
    if NESTED_PROBE_ARMED.swap(false, core::sync::atomic::Ordering::Relaxed) {
        OUTER_TRAP_FRAME.store(address, core::sync::atomic::Ordering::Relaxed);
        crate::println!(
            "Gensokyo: nested trap probe target={:#x}",
            NESTED_PROBE_TARGET
        );
        // SAFETY: unmapped virtual address triggers an intentional PIL inside PLV0.
        unsafe { core::ptr::read_volatile(NESTED_PROBE_TARGET as *const u64) };
    }
}

/// Snapshot of the most recent PLV3 user trap for `invalid-sp` verification.
#[cfg(feature = "user-probe")]
#[derive(Clone, Copy)]
pub struct UserTrapRecord {
    pub frame: usize,
    pub stack_low: usize,
    pub stack_high: usize,
    pub interrupted_sp: usize,
}

#[cfg(feature = "user-probe")]
static USER_TRAP_FRAME: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
#[cfg(feature = "user-probe")]
static USER_TRAP_STACK_LOW: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
#[cfg(feature = "user-probe")]
static USER_TRAP_STACK_HIGH: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
#[cfg(feature = "user-probe")]
static USER_TRAP_SP: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(usize::MAX);

#[cfg(feature = "user-probe")]
pub fn last_user_trap() -> Option<UserTrapRecord> {
    let frame = USER_TRAP_FRAME.load(core::sync::atomic::Ordering::Relaxed);
    if frame == 0 {
        return None;
    }
    Some(UserTrapRecord {
        frame,
        stack_low: USER_TRAP_STACK_LOW.load(core::sync::atomic::Ordering::Relaxed),
        stack_high: USER_TRAP_STACK_HIGH.load(core::sync::atomic::Ordering::Relaxed),
        interrupted_sp: USER_TRAP_SP.load(core::sync::atomic::Ordering::Relaxed),
    })
}

/// Watchdog and fatal-alarm guard before resuming user mode directly from an
/// in-trap signal fast path (`rt_sigreturn`, self-`kill`, or caught `SIGSEGV`).
#[cfg(all(
    feature = "disk-suite",
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
#[inline(always)]
fn fast_signal_resume_guard(frame: &TrapFrame) -> usize {
    static FAST_SIG_WATCHDOG_STRIDE: gensokyo::boot::CpuLocal<core::sync::atomic::AtomicU8> =
        gensokyo::cpu_local!(core::sync::atomic::AtomicU8::new(0));
    let tick = FAST_SIG_WATCHDOG_STRIDE.load(core::sync::atomic::Ordering::Relaxed);
    FAST_SIG_WATCHDOG_STRIDE.store(tick.wrapping_add(1), core::sync::atomic::Ordering::Relaxed);
    if tick == 0 || (frame.estat & (1 << 11)) != 0 {
        if let Some(outcome) = super::watchdog::expired() {
            crate::println!("Gensokyo: watchdog signal boundary: {:?}", outcome);
            crate::user::record_outcome(outcome);
            return TERMINATE;
        }
    }
    if super::watchdog::has_fatal_alarm() && super::watchdog::current_fatal_alarm_due() {
        frame.save_user_context();
        crate::user::record_yield();
        return TERMINATE;
    }
    RESUME
}

#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
#[inline(never)]
fn try_in_trap_signal_syscall(frame: &mut TrapFrame, nr: usize) -> Option<usize> {
    let handled = if nr == 226 {
        let addr = frame.registers[4];
        let len = frame.registers[5];
        let prot = frame.registers[6];
        crate::process::try_fast_mprotect(&mut frame.registers, &mut frame.era, addr, len, prot)
    } else if matches!(nr, 129 | 130) && (frame.registers[5] as u32 as i32) == 0 {
        let a0 = frame.registers[4];
        crate::process::try_fast_self_signal(
            &mut frame.registers,
            &mut frame.era,
            nr,
            a0,
            0,
            0,
            None,
        )
    } else if nr == 131 && (frame.registers[6] as u32 as i32) == 0 {
        let a0 = frame.registers[4];
        let a1 = frame.registers[5];
        crate::process::try_fast_self_signal(
            &mut frame.registers,
            &mut frame.era,
            nr,
            a0,
            a1,
            0,
            None,
        )
    } else {
        // SAFETY: sole hart in PLV0 with interrupts disabled.
        let fp = unsafe { super::user::capture_trap_fp() };
        if nr == 139 {
            crate::process::try_fast_sigreturn(&mut frame.registers, &mut frame.era, &fp)
        } else {
            let a0 = frame.registers[4];
            let a1 = frame.registers[5];
            let a2 = frame.registers[6];
            crate::process::try_fast_self_signal(
                &mut frame.registers,
                &mut frame.era,
                nr,
                a0,
                a1,
                a2,
                Some(&fp),
            )
        }
    };
    if handled {
        #[cfg(feature = "disk-suite")]
        return Some(fast_signal_resume_guard(frame));
        #[cfg(not(feature = "disk-suite"))]
        return Some(RESUME);
    }
    None
}

#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
#[inline(never)]
fn try_in_trap_fault_signal(frame: &mut TrapFrame, fault: UserFault) -> Option<usize> {
    // SAFETY: sole hart in PLV0 with interrupts disabled.
    let fp = unsafe { super::user::capture_trap_fp() };
    if crate::process::try_fast_fault_signal(&mut frame.registers, &mut frame.era, fault, &fp) {
        #[cfg(feature = "disk-suite")]
        return Some(fast_signal_resume_guard(frame));
        #[cfg(not(feature = "disk-suite"))]
        return Some(RESUME);
    }
    None
}

fn handle_user_trap(frame: &mut TrapFrame) -> usize {
    #[cfg(any(feature = "user-elf", feature = "disk-elf"))]
    crate::process::finish_unlinks_on_user_trap();
    let code = (frame.estat >> 16) & 0x3f;
    #[cfg(feature = "disk-suite")]
    if code == 0 && (frame.estat & (1 << 11)) != 0 {
        let stack = super::user::trap_base();
        let address = frame as *const TrapFrame as usize;
        assert!(
            address >= stack
                && address + size_of::<TrapFrame>() <= stack + super::user::TRAP_STACK_SIZE
        );
        return match super::watchdog::timer_interrupt() {
            super::watchdog::TimerInterrupt::BudgetExpired(outcome) => {
                crate::println!(
                    "Gensokyo: watchdog trap stack: frame={:#x} size={} low={:#x} high={:#x} interrupted-sp={:#x}",
                    address,
                    size_of::<TrapFrame>(),
                    stack,
                    stack + super::user::TRAP_STACK_SIZE,
                    frame.registers[3]
                );
                crate::user::record_outcome(outcome);
                TERMINATE
            }
            super::watchdog::TimerInterrupt::PollAlarms => {
                // Keep the interrupted PC and all registers. This is a
                // timer event, so there was no syscall to finish.
                frame.save_user_context();
                crate::user::record_yield();
                TERMINATE
            }
            super::watchdog::TimerInterrupt::Continue => RESUME,
        };
    }
    #[cfg(feature = "user-probe")]
    {
        let stack = super::user::trap_base();
        let frame_address = frame as *const TrapFrame as usize;
        crate::println!(
            "Gensokyo: user trap frame={:#x} trap-stack={:#x}..{:#x} interrupted-sp={:#x} cause={}",
            frame_address,
            stack,
            stack + super::user::TRAP_STACK_SIZE,
            frame.registers[3],
            code
        );
        USER_TRAP_FRAME.store(frame_address, core::sync::atomic::Ordering::Relaxed);
        USER_TRAP_STACK_LOW.store(stack, core::sync::atomic::Ordering::Relaxed);
        USER_TRAP_STACK_HIGH.store(
            stack + super::user::TRAP_STACK_SIZE,
            core::sync::atomic::Ordering::Relaxed,
        );
        USER_TRAP_SP.store(frame.registers[3], core::sync::atomic::Ordering::Relaxed);
    }
    // LoongArch Ecode=11 (SYS): $r11 ($a7) = syscall number, $r4..$r9 ($a0..$a5) = args.
    if code == 11 {
        #[cfg(all(
            any(feature = "user-elf", feature = "disk-elf"),
            not(feature = "user-probe")
        ))]
        {
            let nr = frame.registers[11];
            let pre_wait = crate::process::take_express_pre_wait();
            if pre_wait
                || (nr == 63
                    && (gensokyo::pipe::peek_io_wake_hint().is_some()
                        || frame.registers[6] >= gensokyo::pipe::COW_MIN_BYTES))
                || (nr == 64 && frame.registers[6] >= gensokyo::pipe::COW_MIN_BYTES)
            {
                let request = crate::syscall::FileRequest {
                    number: nr,
                    args: [
                        frame.registers[4],
                        frame.registers[5],
                        frame.registers[6],
                        frame.registers[7],
                        frame.registers[8],
                        frame.registers[9],
                    ],
                };
                // SAFETY: sole hart with CRMD.IE=0 inside user trap.
                if unsafe {
                    crate::process::try_in_trap_pipe_switch(
                        &mut frame.registers,
                        &mut frame.era,
                        request,
                        pre_wait,
                        super::user::fp_source(),
                        || super::user::park_user_fp_for_switch(),
                    )
                } {
                    return RESUME;
                }
                if pre_wait {
                    frame.era += 4;
                    frame.save_user_context();
                    crate::user::record_process_event(crate::user::UserEvent::File { request });
                    return TERMINATE;
                }
            }
            if nr == 98 {
                let args = [
                    frame.registers[4],
                    frame.registers[5],
                    frame.registers[6],
                    frame.registers[7],
                    frame.registers[8],
                    frame.registers[9],
                ];
                // SAFETY: sole hart with CRMD.IE=0 inside user trap.
                if unsafe {
                    crate::process::try_in_trap_futex_switch(
                        &mut frame.registers,
                        &mut frame.era,
                        args,
                        |next_ctx| super::user::switch_user_fp_for_switch(next_ctx),
                    )
                } {
                    return RESUME;
                }
            }
            if nr == 220 || nr == 435 {
                let args = [
                    frame.registers[4],
                    frame.registers[5],
                    frame.registers[6],
                    frame.registers[7],
                    frame.registers[8],
                    frame.registers[9],
                ];
                // SAFETY: sole hart with CRMD.IE=0 inside user trap.
                let handled = if nr == 220 {
                    unsafe {
                        crate::process::try_in_trap_clone_thread(
                            &mut frame.registers,
                            &mut frame.era,
                            args,
                            || super::user::save_user_fp_for_clone(),
                            |child_ctx| super::user::set_user_fp_source_for_clone(child_ctx),
                        )
                    }
                } else {
                    unsafe {
                        crate::process::try_in_trap_clone3_thread(
                            &mut frame.registers,
                            &mut frame.era,
                            args,
                            || super::user::save_user_fp_for_clone(),
                            |child_ctx| super::user::set_user_fp_source_for_clone(child_ctx),
                        )
                    }
                };
                if handled {
                    return RESUME;
                }
            }
            if nr == 93 {
                // SAFETY: sole hart with CRMD.IE=0 inside user trap.
                if unsafe {
                    crate::process::try_in_trap_exit_thread(
                        &mut frame.registers,
                        &mut frame.era,
                        |next_ctx| super::user::discard_user_fp_for_exit(next_ctx),
                    )
                } {
                    return RESUME;
                }
            }
            if matches!(nr, 129 | 130 | 131 | 139 | 226) {
                if let Some(res) = try_in_trap_signal_syscall(frame, nr) {
                    return res;
                }
            }
        }
        let request = SyscallRequest {
            number: frame.registers[11],
            args: [
                frame.registers[4],
                frame.registers[5],
                frame.registers[6],
                frame.registers[7],
                frame.registers[8],
                frame.registers[9],
            ],
        };
        // SAFETY: one CPU runs PLV0 with interrupts disabled; the runner owns
        // and keeps `ACTIVE_USER_SPACE` alive for this slice.
        let Some(outcome) = (unsafe { crate::user::dispatch_user_syscall(&request) }) else {
            crate::println!("Gensokyo: user system call without a user address space");
            crate::arch::shutdown(true);
        };
        // Hardware ECFG.TI preempts PLV3 immediately on `ertn` if the watchdog
        // expired during a fast syscall, and `frame.estat & (1 << 11)` already
        // reflects any latched TI pending at entry with zero CSR reads. Skip
        // synchronous `rdtime` on normal `Return(v != -4)` except on pending TI
        // or a 256-call safety stride; slow syscalls and `-4` always check.
        #[cfg(feature = "disk-suite")]
        {
            static FAST_WATCHDOG_STRIDE: gensokyo::boot::CpuLocal<core::sync::atomic::AtomicU8> =
                gensokyo::cpu_local!(core::sync::atomic::AtomicU8::new(0));
            let check_watchdog = match outcome {
                SyscallOutcome::Return(value) if value != -4 => {
                    let tick = FAST_WATCHDOG_STRIDE.load(core::sync::atomic::Ordering::Relaxed);
                    FAST_WATCHDOG_STRIDE
                        .store(tick.wrapping_add(1), core::sync::atomic::Ordering::Relaxed);
                    tick == 0 || (frame.estat & (1 << 11)) != 0
                }
                _ => true,
            };
            if check_watchdog {
                if let Some(outcome) = super::watchdog::expired() {
                    crate::println!("Gensokyo: watchdog syscall boundary: {:?}", outcome);
                    crate::user::record_outcome(outcome);
                    return TERMINATE;
                }
            }
        }
        return match outcome {
            SyscallOutcome::Return(value) => {
                frame.registers[4] = value as usize;
                frame.era += 4;
                #[cfg(feature = "disk-suite")]
                if super::watchdog::current_fatal_alarm_due() {
                    // The timer may have elapsed with interrupts masked in
                    // PLV0 (e.g. nanosleep). Do not expose even one user
                    // instruction before the family applies default SIGALRM.
                    frame.save_user_context();
                    crate::user::record_yield();
                    return TERMINATE;
                }
                RESUME
            }
            SyscallOutcome::Exit { code, group } => {
                if group {
                    crate::user::record_outcome(UserEnd::Exited(code));
                } else {
                    crate::user::record_exit_thread(code);
                }
                TERMINATE
            }
            SyscallOutcome::Yield => {
                frame.registers[4] = 0;
                frame.era += 4;
                frame.save_user_context();
                crate::user::record_yield();
                TERMINATE
            }
            request @ (SyscallOutcome::Fork { .. }
            | SyscallOutcome::Wait { .. }
            | SyscallOutcome::File(_)
            | SyscallOutcome::Memory(_)
            | SyscallOutcome::Process(_)
            | SyscallOutcome::Signal(_)
            | SyscallOutcome::Thread(_)) => {
                frame.era += 4;
                frame.save_user_context();
                let event = match request {
                    SyscallOutcome::Process(request) => crate::user::UserEvent::Process { request },
                    SyscallOutcome::Thread(request) => crate::user::UserEvent::Thread { request },
                    SyscallOutcome::Signal(request) => crate::user::UserEvent::Signal { request },
                    SyscallOutcome::Memory(request) => crate::user::UserEvent::Memory { request },
                    SyscallOutcome::File(request) => crate::user::UserEvent::File { request },
                    SyscallOutcome::Fork {
                        stack,
                        flags,
                        parent_tid,
                        child_tid,
                        tls,
                    } => crate::user::UserEvent::Fork {
                        stack,
                        flags,
                        parent_tid,
                        child_tid,
                        tls,
                    },
                    SyscallOutcome::Wait {
                        pid,
                        status,
                        rusage,
                        options,
                    } => crate::user::UserEvent::Wait {
                        pid,
                        status,
                        rusage,
                        options,
                    },
                    _ => unreachable!(),
                };
                crate::user::record_process_event(event);
                TERMINATE
            }
        };
    }
    // On-demand lazy scalar FPU activation on LoongArch64: Ecode 15 (FPD) fires
    // on the first scalar FP instruction while EUEN.FPE == 0, restoring saved
    // FP state (or zeroing fresh state) and retrying once.
    if code == 15 && !super::user::user_fp_enabled() {
        // SAFETY: sole hart in PLV0 with interrupts disabled.
        unsafe { super::user::activate_user_fp() };
        return RESUME;
    }
    let fault = UserFault {
        cause: code,
        fault_address: frame.badv,
        program_counter: frame.era,
    };
    if matches!(code, 1..=7) {
        #[cfg(any(feature = "user-elf", feature = "disk-elf"))]
        if crate::process::try_fast_page_fault(fault) {
            return RESUME;
        }
        #[cfg(all(
            any(feature = "user-elf", feature = "disk-elf"),
            not(feature = "user-probe")
        ))]
        if let Some(res) = try_in_trap_fault_signal(frame, fault) {
            return res;
        }
        frame.save_user_context();
        crate::user::record_process_event(crate::user::UserEvent::PageFault { fault });
        return TERMINATE;
    }
    crate::user::record_outcome(UserEnd::Faulted(fault));
    TERMINATE
}

#[no_mangle]
extern "C" fn loongarch64_trap_handler(frame: &mut TrapFrame) -> usize {
    if frame.prmd & 3 != 0 {
        let result = handle_user_trap(frame);
        if result != RESUME {
            crate::cpu::kernel();
        }
        return result;
    }
    #[cfg(feature = "trap-nested")]
    nested_probe(frame);
    let code = (frame.estat >> 16) & 0x3f;
    let subcode = (frame.estat >> 22) & 0x1ff;
    let reason = match code {
        0 => "interrupt",
        1 => "load-page-invalid",
        2 => "store-page-invalid",
        3 => "instruction-page-invalid",
        4 => "page-modification-fault",
        5 => "page-not-readable",
        6 => "page-not-executable",
        7 => "page-privilege-fault",
        8 => "address-error",
        9 => "address-misaligned",
        10 => "bound-check-fault",
        11 => "syscall",
        12 => "breakpoint",
        13 => "illegal-instruction",
        14 => "instruction-privilege-fault",
        15 => "floating-point-disabled",
        16 => "simd-disabled",
        17 => "lasx-disabled",
        _ => "unknown-exception",
    };
    crate::trap::begin_report(reason, frame.era);
    crate::println!(
        "  estat={:#x} era={:#x} badv={:#x} ecode={} esubcode={}",
        frame.estat,
        frame.era,
        frame.badv,
        code,
        subcode
    );
    crate::println!(
        "  prmd={:#x} crmd={:#x} ecfg={:#x}",
        frame.prmd,
        frame.crmd,
        frame.ecfg
    );
    if matches!(code, 1..=9) {
        crate::println!("  fault-address={:#x}", frame.badv);
    } else {
        crate::println!("  fault-address=not-applicable");
    }
    crate::trap::dump_registers("r", &frame.registers);
    crate::trap::finish_report()
}
