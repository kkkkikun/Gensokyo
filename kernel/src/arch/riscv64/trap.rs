//! RISC-V 64 S-mode trap vector setup, exception diagnosis, and express syscall dispatch.
//!
//! Coordinates with `trap.S` via compile-time `offset_of!`/`size_of!` layout
//! bindings for `TrapFrame`, `ExpressAsmCtx`, `ClockAsmCtx`, `StatAsmCtx`, and
//! `SelectAsmCtx`. Handles user `ecall` fast/express lanes, Lazy FPU fault
//! activation, page-fault and timer preemption callbacks, and fatal supervisor
//! exception diagnostics.

use core::{
    arch::{asm, global_asm},
    mem::{offset_of, size_of},
};

use crate::syscall::{SyscallOutcome, SyscallRequest};
use crate::user::{UserEnd, UserFault};

#[repr(C, align(16))]
struct TrapFrame {
    registers: [usize; 32],
    sstatus: usize,
    sepc: usize,
    scause: usize,
    stval: usize,
}

const _: () = assert!(offset_of!(TrapFrame, registers) == 0);
const _: () = assert!(size_of::<TrapFrame>().is_multiple_of(16));

impl TrapFrame {
    /// Snapshot the interrupted user registers, deferred FP state, and PC.
    fn save_user_context(&self) {
        // SAFETY: sole hart with SIE=0 while handling a user trap; destination
        // slot is exclusively owned by the active slice and FP is saved only
        // when hardware FP was dirtied or a cross-slot copy is required.
        unsafe {
            let dst = crate::user::active_context_dst();
            gensokyo::mm::phys::copy_regs_256(
                self.registers.as_ptr(),
                (*dst).registers.as_mut_ptr(),
            );
            (*dst).pc = self.sepc;
            super::user::snapshot_user_fp_in_place(self.sstatus, dst);
        }
    }
}

/// Resume the interrupted context after a trap (hardware `sstatus` unchanged).
const RESUME: usize = 0;
/// End the user program and return to the kernel continuation point.
const TERMINATE: usize = 1;
/// Resume after writing `frame.sstatus` back to hardware (lazy FP activation).
const RESUME_WITH_SSTATUS: usize = 2;
/// Fall back from `riscv64_fast_sig_trap` to full `riscv64_trap_handler`.
const FALLBACK_FULL: usize = 3;

#[no_mangle]
extern "C" fn riscv64_fast_sig_trap(frame: &mut TrapFrame) -> usize {
    #[cfg(any(feature = "user-elf", feature = "disk-elf"))]
    crate::process::finish_unlinks_on_user_trap();
    #[cfg(all(
        any(feature = "user-elf", feature = "disk-elf"),
        not(feature = "user-probe")
    ))]
    {
        let nr = frame.registers[17];
        // SAFETY: sole hart with SIE=0 while handling a user `ecall`.
        let (fp, fs_changed) = unsafe { super::user::capture_trap_fp_fast(&mut frame.sstatus) };
        let handled = if nr == 139 {
            crate::process::try_fast_sigreturn(&mut frame.registers, &mut frame.sepc, &fp)
        } else {
            let a0 = frame.registers[10];
            let a1 = frame.registers[11];
            let a2 = frame.registers[12];
            crate::process::try_fast_self_signal(
                &mut frame.registers,
                &mut frame.sepc,
                nr,
                a0,
                a1,
                a2,
                Some(&fp),
            )
        };
        if handled {
            let code = if fs_changed {
                RESUME_WITH_SSTATUS
            } else {
                RESUME
            };
            #[cfg(feature = "disk-suite")]
            return fast_signal_resume_guard(frame, code);
            #[cfg(not(feature = "disk-suite"))]
            return code;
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
extern "C" fn riscv64_express_io(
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
extern "C" fn riscv64_express_unlink(a0: usize) -> ExpressReturn {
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
extern "C" fn riscv64_express_openat(a0: usize, a1: usize, a2: usize) -> ExpressReturn {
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
extern "C" fn riscv64_express_close(a0: usize) -> ExpressReturn {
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

    frame_size = const size_of::<TrapFrame>(),
    sstatus = const offset_of!(TrapFrame, sstatus),
    sepc = const offset_of!(TrapFrame, sepc),
    scause = const offset_of!(TrapFrame, scause),
    stval = const offset_of!(TrapFrame, stval),
    kernel_gp = const super::user::CONTEXT_GP_OFFSET,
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
    fn riscv64_trap_entry();
    #[cfg(any(feature = "trap-illegal", feature = "trap-nested"))]
    fn riscv64_probe_illegal() -> !;
    #[cfg(feature = "trap-breakpoint")]
    fn riscv64_probe_breakpoint() -> !;
}

pub fn initialize() {
    let entry = riscv64_trap_entry as *const () as usize;
    assert_eq!(entry & 3, 0, "stvec direct entry must be aligned");
    // SAFETY: the aligned assembly entry saves all integer registers before
    // calling Rust. Interrupts remain disabled and only kernel S-mode runs.
    unsafe { asm!("csrw stvec, {entry}", entry = in(reg) entry, options(nostack)) };
    // Contract: sscratch is zero while the CPU runs in supervisor mode. Only
    // the user-mode entry arms it with the private trap stack top, so a
    // supervisor trap always builds its frame below the current stack pointer.
    // SAFETY: sscratch is only used by the trap entry and the user-mode entry,
    // and interrupts stay disabled.
    unsafe { asm!("csrw sscratch, zero", options(nostack)) };
}

#[cfg(any(feature = "trap-illegal", feature = "trap-nested"))]
pub fn trigger_illegal() -> ! {
    // SAFETY: a deliberate kernel exception after installing the fatal handler.
    unsafe { riscv64_probe_illegal() }
}

#[cfg(feature = "trap-breakpoint")]
pub fn trigger_breakpoint() -> ! {
    // SAFETY: as above; this never returns to its caller.
    unsafe { riscv64_probe_breakpoint() }
}

/// Armed once, so the probe faults again exactly one time.
#[cfg(feature = "trap-nested")]
static NESTED_PROBE_ARMED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(true);

/// Address of the outer trap frame, so the nested trap can read it.
#[cfg(feature = "trap-nested")]
static OUTER_TRAP_FRAME: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Unmapped address the nested probe dereferences to force a second fault.
#[cfg(feature = "trap-nested")]
const NESTED_PROBE_TARGET: usize = 0xdead_0000;

/// Report the frame of a supervisor-mode trap and, once, fault again while
/// that frame is still live.
///
/// A nested trap must build its frame below the outer frame, never inside it.
/// The log therefore shows two different frame addresses, with the nested one
/// below the outer one.
#[cfg(feature = "trap-nested")]
fn nested_probe(frame: &TrapFrame) {
    let address = frame as *const TrapFrame as usize;
    let size = core::mem::size_of::<TrapFrame>();
    let outer = OUTER_TRAP_FRAME.load(core::sync::atomic::Ordering::Relaxed);
    // Read the saved t0 of the outer frame. If the nested trap had reused the
    // outer frame region, this sentinel would be gone.
    let outer_t0 = if outer == 0 {
        0
    } else {
        // SAFETY: the outer frame was allocated by the trap entry and is not
        // released while the outer handler is live.
        unsafe { core::ptr::read_volatile((outer + 5 * size_of::<usize>()) as *const usize) }
    };
    crate::println!(
        "Gensokyo: nested trap probe frame={:#x} frame-size={} interrupted-sp={:#x} outer-frame={:#x} outer-t0={:#x}",
        address,
        size,
        frame.registers[2],
        outer,
        outer_t0
    );
    if NESTED_PROBE_ARMED.swap(false, core::sync::atomic::Ordering::Relaxed) {
        OUTER_TRAP_FRAME.store(address, core::sync::atomic::Ordering::Relaxed);
        crate::println!(
            "Gensokyo: nested trap probe target={:#x}",
            NESTED_PROBE_TARGET
        );
        // SAFETY: the address is unmapped, so the load must fault while the
        // outer frame is still live.
        unsafe { core::ptr::read_volatile(NESTED_PROBE_TARGET as *const u64) };
    }
}

/// The frame of the most recent trap taken in user mode.
///
/// The directed probes use this to show that a broken user stack pointer does
/// not move the trap frame off the trusted kernel stack.
#[cfg(feature = "user-probe")]
#[derive(Clone, Copy)]
pub struct UserTrapRecord {
    /// Address of the trap frame.
    pub frame: usize,
    /// Lowest address of the private kernel trap stack.
    pub stack_low: usize,
    /// Highest address of the private kernel trap stack.
    pub stack_high: usize,
    /// The stack pointer the user program had when it was interrupted.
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

/// The most recent user trap, or `None` if no user trap happened yet.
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
fn fast_signal_resume_guard(frame: &TrapFrame, resume_code: usize) -> usize {
    static FAST_SIG_WATCHDOG_STRIDE: gensokyo::boot::CpuLocal<core::sync::atomic::AtomicU8> =
        gensokyo::cpu_local!(core::sync::atomic::AtomicU8::new(0));
    let tick = FAST_SIG_WATCHDOG_STRIDE.load(core::sync::atomic::Ordering::Relaxed);
    FAST_SIG_WATCHDOG_STRIDE.store(tick.wrapping_add(1), core::sync::atomic::Ordering::Relaxed);
    if tick == 0 {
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
    resume_code
}

#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
#[inline(never)]
fn try_in_trap_signal_syscall(frame: &mut TrapFrame, nr: usize) -> Option<usize> {
    let mut fs_changed = false;
    let handled = if nr == 226 {
        let addr = frame.registers[10];
        let len = frame.registers[11];
        let prot = frame.registers[12];
        crate::process::try_fast_mprotect(&mut frame.registers, &mut frame.sepc, addr, len, prot)
    } else if matches!(nr, 129 | 130) && (frame.registers[11] as u32 as i32) == 0 {
        let a0 = frame.registers[10];
        crate::process::try_fast_self_signal(
            &mut frame.registers,
            &mut frame.sepc,
            nr,
            a0,
            0,
            0,
            None,
        )
    } else if nr == 131 && (frame.registers[12] as u32 as i32) == 0 {
        let a0 = frame.registers[10];
        let a1 = frame.registers[11];
        crate::process::try_fast_self_signal(
            &mut frame.registers,
            &mut frame.sepc,
            nr,
            a0,
            a1,
            0,
            None,
        )
    } else {
        // SAFETY: sole hart with SIE=0 while handling a user trap.
        let (fp, changed) = unsafe { super::user::capture_trap_fp(&mut frame.sstatus) };
        fs_changed = changed;
        if nr == 139 {
            crate::process::try_fast_sigreturn(&mut frame.registers, &mut frame.sepc, &fp)
        } else {
            let a0 = frame.registers[10];
            let a1 = frame.registers[11];
            let a2 = frame.registers[12];
            crate::process::try_fast_self_signal(
                &mut frame.registers,
                &mut frame.sepc,
                nr,
                a0,
                a1,
                a2,
                Some(&fp),
            )
        }
    };
    if handled {
        let code = if fs_changed {
            RESUME_WITH_SSTATUS
        } else {
            RESUME
        };
        #[cfg(feature = "disk-suite")]
        return Some(fast_signal_resume_guard(frame, code));
        #[cfg(not(feature = "disk-suite"))]
        return Some(code);
    }
    None
}

#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
#[inline(never)]
fn try_in_trap_fault_signal(frame: &mut TrapFrame, fault: UserFault) -> Option<usize> {
    // SAFETY: sole hart with SIE=0 while handling a user trap.
    let (fp, fs_changed) = unsafe { super::user::capture_trap_fp(&mut frame.sstatus) };
    if crate::process::try_fast_fault_signal(&mut frame.registers, &mut frame.sepc, fault, &fp) {
        let code = if fs_changed {
            RESUME_WITH_SSTATUS
        } else {
            RESUME
        };
        #[cfg(feature = "disk-suite")]
        return Some(fast_signal_resume_guard(frame, code));
        #[cfg(not(feature = "disk-suite"))]
        return Some(code);
    }
    None
}

/// Handle a trap that was taken in user mode.
///
/// A user program continues after a system call or an early owned timer
/// delivery. Expired budgets and other exceptions end it and return to the
/// kernel, which reclaims the user mappings after restoring the kernel root.
fn handle_user_trap(frame: &mut TrapFrame) -> usize {
    #[cfg(any(feature = "user-elf", feature = "disk-elf"))]
    crate::process::finish_unlinks_on_user_trap();
    let interrupt = frame.scause >> (usize::BITS - 1) != 0;
    let code = frame.scause & !(1usize << (usize::BITS - 1));
    #[cfg(feature = "disk-suite")]
    if interrupt && code == 5 {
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
                    frame.registers[2]
                );
                crate::user::record_outcome(outcome);
                TERMINATE
            }
            super::watchdog::TimerInterrupt::PollAlarms => {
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
            frame.registers[2],
            code
        );
        // Record the frame so a directed probe can check the invariant that
        // the frame stays on the trusted trap stack.
        USER_TRAP_FRAME.store(frame_address, core::sync::atomic::Ordering::Relaxed);
        USER_TRAP_STACK_LOW.store(stack, core::sync::atomic::Ordering::Relaxed);
        USER_TRAP_STACK_HIGH.store(
            stack + super::user::TRAP_STACK_SIZE,
            core::sync::atomic::Ordering::Relaxed,
        );
        USER_TRAP_SP.store(frame.registers[2], core::sync::atomic::Ordering::Relaxed);
    }
    if !interrupt && code == 8 {
        #[cfg(all(
            any(feature = "user-elf", feature = "disk-elf"),
            not(feature = "user-probe")
        ))]
        {
            let nr = frame.registers[17];
            let pre_wait = crate::process::take_express_pre_wait();
            if pre_wait
                || (nr == 63
                    && (gensokyo::pipe::peek_io_wake_hint().is_some()
                        || frame.registers[12] >= gensokyo::pipe::COW_MIN_BYTES))
                || (nr == 64 && frame.registers[12] >= gensokyo::pipe::COW_MIN_BYTES)
            {
                let request = crate::syscall::FileRequest {
                    number: nr,
                    args: [
                        frame.registers[10],
                        frame.registers[11],
                        frame.registers[12],
                        frame.registers[13],
                        frame.registers[14],
                        frame.registers[15],
                    ],
                };
                // SAFETY: sole hart with SIE=0 inside user trap.
                let mut fs_changed = false;
                if unsafe {
                    crate::process::try_in_trap_pipe_switch(
                        &mut frame.registers,
                        &mut frame.sepc,
                        request,
                        pre_wait,
                        super::user::fp_source(),
                        || {
                            fs_changed = super::user::park_user_fp_for_switch(&mut frame.sstatus);
                        },
                    )
                } {
                    return if fs_changed {
                        RESUME_WITH_SSTATUS
                    } else {
                        RESUME
                    };
                }
                if pre_wait {
                    frame.sepc += 4;
                    frame.save_user_context();
                    crate::user::record_process_event(crate::user::UserEvent::File { request });
                    return TERMINATE;
                }
            }
            if nr == 98 {
                let args = [
                    frame.registers[10],
                    frame.registers[11],
                    frame.registers[12],
                    frame.registers[13],
                    frame.registers[14],
                    frame.registers[15],
                ];
                let mut fs_changed = false;
                // SAFETY: sole hart with SIE=0 inside user trap.
                if unsafe {
                    crate::process::try_in_trap_futex_switch(
                        &mut frame.registers,
                        &mut frame.sepc,
                        args,
                        |next_ctx| {
                            fs_changed = super::user::switch_user_fp_for_switch(
                                &mut frame.sstatus,
                                next_ctx,
                            );
                        },
                    )
                } {
                    return if fs_changed {
                        RESUME_WITH_SSTATUS
                    } else {
                        RESUME
                    };
                }
            }
            if nr == 220 || nr == 435 {
                let args = [
                    frame.registers[10],
                    frame.registers[11],
                    frame.registers[12],
                    frame.registers[13],
                    frame.registers[14],
                    frame.registers[15],
                ];
                let mut fs_changed = false;
                // SAFETY: sole hart with SIE=0 inside user trap.
                let handled = if nr == 220 {
                    unsafe {
                        crate::process::try_in_trap_clone_thread(
                            &mut frame.registers,
                            &mut frame.sepc,
                            args,
                            || {
                                fs_changed =
                                    super::user::save_user_fp_for_clone(&mut frame.sstatus);
                            },
                            |child_ctx| super::user::set_user_fp_source_for_clone(child_ctx),
                        )
                    }
                } else {
                    unsafe {
                        crate::process::try_in_trap_clone3_thread(
                            &mut frame.registers,
                            &mut frame.sepc,
                            args,
                            || {
                                fs_changed =
                                    super::user::save_user_fp_for_clone(&mut frame.sstatus);
                            },
                            |child_ctx| super::user::set_user_fp_source_for_clone(child_ctx),
                        )
                    }
                };
                if handled {
                    return if fs_changed {
                        RESUME_WITH_SSTATUS
                    } else {
                        RESUME
                    };
                }
            }
            if nr == 93 {
                let mut fs_changed = false;
                // SAFETY: sole hart with SIE=0 inside user trap.
                if unsafe {
                    crate::process::try_in_trap_exit_thread(
                        &mut frame.registers,
                        &mut frame.sepc,
                        |next_ctx| {
                            fs_changed =
                                super::user::discard_user_fp_for_exit(&mut frame.sstatus, next_ctx);
                        },
                    )
                } {
                    return if fs_changed {
                        RESUME_WITH_SSTATUS
                    } else {
                        RESUME
                    };
                }
            }
            if matches!(nr, 129 | 130 | 131 | 139 | 226) {
                if let Some(res) = try_in_trap_signal_syscall(frame, nr) {
                    return res;
                }
            }
        }
        // Environment call from user mode: a0..a5 carry the arguments and a7
        // carries the call number.
        let request = SyscallRequest {
            number: frame.registers[17],
            args: [
                frame.registers[10],
                frame.registers[11],
                frame.registers[12],
                frame.registers[13],
                frame.registers[14],
                frame.registers[15],
            ],
        };
        // SAFETY: one CPU runs the kernel, interrupts are disabled, the call
        // is not reentered while the borrow is live, and the runner keeps the
        // user address space alive until the program stops.
        let Some(outcome) = (unsafe { crate::user::dispatch_user_syscall(&request) }) else {
            crate::println!("Gensokyo: user system call without a user address space");
            crate::arch::shutdown(true);
        };
        // Hardware STIE preempts U-mode immediately on `sret` if the watchdog
        // expired during a fast syscall, so normal `Return(v != -4)` skips the
        // costly `csrr time` (QEMU TCG helper) except on a 256-call safety
        // stride. Slow syscalls and internal `-4` budget interruptions always
        // check synchronously after releasing the user-space borrow.
        #[cfg(feature = "disk-suite")]
        {
            static FAST_WATCHDOG_STRIDE: gensokyo::boot::CpuLocal<core::sync::atomic::AtomicU8> =
                gensokyo::cpu_local!(core::sync::atomic::AtomicU8::new(0));
            let check_watchdog = match outcome {
                SyscallOutcome::Return(value) if value != -4 => {
                    let tick = FAST_WATCHDOG_STRIDE.load(core::sync::atomic::Ordering::Relaxed);
                    FAST_WATCHDOG_STRIDE
                        .store(tick.wrapping_add(1), core::sync::atomic::Ordering::Relaxed);
                    tick == 0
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
                frame.registers[10] = value as usize;
                // Skip the `ecall` instruction so the program continues after it.
                frame.sepc += 4;
                #[cfg(feature = "disk-suite")]
                if super::watchdog::current_fatal_alarm_due() {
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
                frame.registers[10] = 0;
                frame.sepc += 4;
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
                frame.sepc += 4;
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
    // On-demand lazy FPU activation: an illegal-instruction trap while
    // sstatus.FS == Off restores saved FP state (or zeroes fresh state), sets
    // FS=Clean/Initial, and retries once. A genuine illegal instruction traps
    // again with FS != Off.
    if !interrupt && code == 2 && (frame.sstatus & super::user::SSTATUS_FS_MASK == 0) {
        // SAFETY: sole hart with SIE=0 while handling a U-mode trap.
        let fs_bits = unsafe { super::user::activate_user_fp() };
        frame.sstatus = (frame.sstatus & !super::user::SSTATUS_FS_MASK) | fs_bits;
        return RESUME_WITH_SSTATUS;
    }
    // Any other exception ends the user program, not the kernel.
    let fault = UserFault {
        cause: code,
        fault_address: frame.stval,
        program_counter: frame.sepc,
    };
    if !interrupt && matches!(code, 12 | 13 | 15) {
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
extern "C" fn riscv64_trap_handler(frame: &mut TrapFrame) -> usize {
    // sstatus.SPP records the privilege level the trap came from.
    if frame.sstatus & (1 << 8) == 0 {
        let result = handle_user_trap(frame);
        if result == TERMINATE {
            crate::cpu::kernel();
        }
        return result;
    }
    #[cfg(feature = "trap-nested")]
    nested_probe(frame);
    let interrupt = frame.scause >> (usize::BITS - 1) != 0;
    let code = frame.scause & !(1usize << (usize::BITS - 1));
    let reason = if interrupt {
        "interrupt"
    } else {
        match code {
            0 => "instruction-address-misaligned",
            1 => "instruction-access-fault",
            2 => "illegal-instruction",
            3 => "breakpoint",
            4 => "load-address-misaligned",
            5 => "load-access-fault",
            6 => "store-address-misaligned",
            7 => "store-access-fault",
            8 => "user-ecall",
            9 => "supervisor-ecall",
            12 => "instruction-page-fault",
            13 => "load-page-fault",
            15 => "store-page-fault",
            _ => "unknown-exception",
        }
    };
    crate::trap::begin_report(reason, frame.sepc);
    crate::println!(
        "  scause={:#x} sepc={:#x} stval={:#x} sstatus={:#x}",
        frame.scause,
        frame.sepc,
        frame.stval,
        frame.sstatus
    );
    if !interrupt && matches!(code, 0 | 1 | 4 | 5 | 6 | 7 | 12 | 13 | 15) {
        crate::println!("  fault-address={:#x}", frame.stval);
    } else {
        crate::println!("  fault-address=not-applicable");
    }
    crate::trap::dump_registers("x", &frame.registers);
    crate::trap::finish_report()
}
