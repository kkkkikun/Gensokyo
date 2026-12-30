//! Single-owner wall-clock budget for a user run, not a scheduler.
//!
//! S-mode remains globally non-interruptible: Rust locks/borrows are never
//! unwound by an IRQ. STIE is enabled only while one timed user run is owned;
//! supervisor timer interrupts can arrive from U even with SIE=0. Syscalls
//! check expiry after releasing their mutable user-space borrow. Polling
//! kernel waits cooperate, because a timer cannot preempt S with SIE=0.
//!
//! Wire definitions checked against the existing sbi-rt time.rs and riscv
//! register/sie.rs sources; no library implementation is imported. SBI TIME
//! EID=0x54494d45/FID=0 takes absolute 64-bit ticks and clears pending STIP.

use core::arch::asm;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gensokyo::time::Timespec;

use crate::user::UserEnd;

const STIE: usize = 1 << 5;
const SIE: usize = 1 << 1;
static OWNED: gensokyo::boot::CpuLocal<AtomicBool> = gensokyo::cpu_local!(AtomicBool::new(false));
static DEADLINE: gensokyo::boot::CpuLocal<AtomicU64> = gensokyo::cpu_local!(AtomicU64::new(0));
static ALARM_DEADLINE: gensokyo::boot::CpuLocal<AtomicU64> =
    gensokyo::cpu_local!(AtomicU64::new(0));
static CURRENT_FATAL_ALARM: gensokyo::boot::CpuLocal<AtomicU64> =
    gensokyo::cpu_local!(AtomicU64::new(0));

static SSTC_READY: AtomicBool = AtomicBool::new(false);

/// Enable direct S-mode `stimecmp` (`CSR 0x14d`, RISC-V `Sstc`) timer
/// programming when consistently advertised across CPU nodes in the DTB.
pub fn init_sstc(dtb_has_sstc: bool) -> bool {
    SSTC_READY.store(dtb_has_sstc, Ordering::Release);
    dtb_has_sstc
}

/// Not Send/Sync: this guard owns the timer of the calling hart.
pub struct Budget {
    prior_sie: usize,
    _hart: PhantomData<*mut ()>,
}

fn interrupt_state() -> (usize, usize) {
    let status;
    let enabled;
    // SAFETY: reading these supervisor CSRs has no side effect. This module
    // only runs in S-mode; assembly initializes SIE and sie to zero at boot.
    unsafe {
        asm!("csrr {0}, sstatus", "csrr {1}, sie", out(reg) status, out(reg) enabled, options(nomem, nostack));
    }
    (status, enabled)
}

fn set_timer(deadline: u64) -> Result<(), isize> {
    if SSTC_READY.load(Ordering::Relaxed) {
        // SAFETY: DTB consistently advertised `sstc` on every hart and OpenSBI
        // enables `menvcfg.STCE = 1` before booting S-mode. Writing `stimecmp`
        // (`CSR 0x14d`) directly updates the supervisor timer comparator and
        // clears pending `STIP` when `deadline > time` without an M-mode trap.
        unsafe {
            asm!(
                "csrw 0x14d, {0}",
                in(reg) deadline as usize,
                options(nomem, nostack),
            );
        }
        return Ok(());
    }
    let error: isize;
    // SAFETY: RV64 SBI TIME/FID0 uses a0=absolute ticks; a0/a1 are returned
    // error/value, a6/a7 select the call. No pointer or Rust borrow crosses
    // firmware. All changed registers and the memory side effect are declared.
    unsafe {
        asm!("ecall", inlateout("a0") deadline as usize => error,
            lateout("a1") _, in("a6") 0usize, in("a7") 0x5449_4d45usize,
            options(nostack));
    }
    if error == 0 {
        Ok(())
    } else {
        Err(error)
    }
}

/// Arm the caller's user-run budget. Refuse to steal an active interrupt
/// source or guess a timebase. The caller must retain the guard until the
/// user runner has restored the kernel root; all callers run with SIE=0.
pub fn arm(duration: &Timespec) -> Result<Budget, &'static str> {
    let (status, prior_sie) = interrupt_state();
    if status & SIE != 0 || prior_sie != 0 {
        return Err("watchdog requires exclusive timer and S-mode IRQs disabled");
    }
    let deadline = super::time::CLOCK
        .deadline(duration)
        .map_err(|_| "watchdog has no valid deadline")?;
    if deadline == 0 {
        return Err("watchdog deadline cannot use the inactive sentinel");
    }
    if OWNED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("watchdog is already owned");
    }
    DEADLINE.store(deadline, Ordering::Release);
    ALARM_DEADLINE.store(0, Ordering::Relaxed);
    CURRENT_FATAL_ALARM.store(0, Ordering::Relaxed);
    if let Err(error) = set_timer(deadline) {
        DEADLINE.store(0, Ordering::Release);
        OWNED.store(false, Ordering::Release);
        crate::println!("Gensokyo: watchdog SBI TIME refused: {error}");
        return Err("SBI TIME is unavailable");
    }
    // SAFETY: SIE=0 prevents S-mode delivery throughout setup; deadline and
    // ownership are published before U is entered. Only STIE is enabled.
    unsafe {
        asm!("csrs sie, {0}", in(reg) STIE, options(nostack));
    }
    crate::println!(
        "Gensokyo: watchdog armed: deadline={deadline} sie-before={prior_sie} sstatus-sie={}",
        status & SIE
    );
    Ok(Budget {
        prior_sie,
        _hart: PhantomData,
    })
}

pub fn expired() -> Option<UserEnd> {
    let deadline = DEADLINE.load(Ordering::Acquire);
    if deadline == 0 {
        return None;
    }
    let observed = super::time::ticks();
    if observed >= deadline {
        Some(UserEnd::TimedOut { deadline, observed })
    } else {
        None
    }
}

pub fn can_schedule_alarm() -> bool {
    OWNED.load(Ordering::Acquire)
}

fn next_interrupt() -> u64 {
    let budget = DEADLINE.load(Ordering::Relaxed);
    let alarm = ALARM_DEADLINE.load(Ordering::Relaxed);
    if alarm == 0 {
        budget
    } else {
        budget.min(alarm)
    }
}

/// The family publishes deadlines on the inactive kernel root, IRQs off.
/// A task alarm cannot change the independent supervisor budget.
pub fn publish_alarm(earliest: Option<u64>, current_fatal: Option<u64>) {
    let previous = next_interrupt();
    ALARM_DEADLINE.store(earliest.unwrap_or(0), Ordering::Relaxed);
    CURRENT_FATAL_ALARM.store(current_fatal.unwrap_or(0), Ordering::Relaxed);
    let next = next_interrupt();
    if can_schedule_alarm() && previous != next && set_timer(next).is_err() {
        crate::println!("Gensokyo: watchdog failed to program alarm interrupt");
        crate::arch::shutdown(true);
    }
}

pub fn current_fatal_alarm_due() -> bool {
    let alarm = CURRENT_FATAL_ALARM.load(Ordering::Relaxed);
    alarm != 0 && super::time::ticks() >= alarm
}

/// Fast non-timer check for whether a fatal `SIGALRM` deadline is armed.
#[inline(always)]
pub fn has_fatal_alarm() -> bool {
    CURRENT_FATAL_ALARM.load(Ordering::Relaxed) != 0
}

pub enum TimerInterrupt {
    BudgetExpired(UserEnd),
    PollAlarms,
    Continue,
}

/// Handle scause.Interrupt=1/code=5 on the trusted user trap stack. An early
/// pending delivery is rearmed and resumes at the same sepc, not skipped.
pub fn timer_interrupt() -> TimerInterrupt {
    if !OWNED.load(Ordering::Acquire) {
        crate::println!("Gensokyo: watchdog invariant failed: unowned timer interrupt");
        crate::arch::shutdown(true);
    }
    if let Some(outcome) = expired() {
        crate::println!("Gensokyo: watchdog interrupt: code=5 {:?}", outcome);
        return TimerInterrupt::BudgetExpired(outcome);
    }
    let alarm = ALARM_DEADLINE.load(Ordering::Relaxed);
    if alarm != 0 && super::time::ticks() >= alarm {
        // The kernel polls the affected tasks and republishes the next
        // deadline before resuming any slice.
        ALARM_DEADLINE.store(0, Ordering::Relaxed);
        if set_timer(DEADLINE.load(Ordering::Acquire)).is_err() {
            crate::println!("Gensokyo: watchdog failed to rearm after alarm interrupt");
            crate::arch::shutdown(true);
        }
        return TimerInterrupt::PollAlarms;
    }
    if set_timer(next_interrupt()).is_err() {
        crate::println!("Gensokyo: watchdog failed to rearm an early interrupt");
        crate::arch::shutdown(true);
    }
    TimerInterrupt::Continue
}

impl Drop for Budget {
    fn drop(&mut self) {
        let (status, _) = interrupt_state();
        assert_eq!(
            status & SIE,
            0,
            "watchdog cleanup needs non-interruptible S-mode"
        );
        // SAFETY: the sole owner masks STIE before cancelling pending STIP;
        // no handler can run in S-mode. Restore the exact prior enable mask
        // only after firmware acknowledgement and removal of the deadline.
        unsafe {
            asm!("csrc sie, {0}", in(reg) STIE, options(nostack));
        }
        if set_timer(u64::MAX).is_err() {
            crate::println!("Gensokyo: watchdog failed to cancel timer");
            crate::arch::shutdown(true);
        }
        DEADLINE.store(0, Ordering::Release);
        ALARM_DEADLINE.store(0, Ordering::Relaxed);
        CURRENT_FATAL_ALARM.store(0, Ordering::Relaxed);
        unsafe {
            asm!("csrw sie, {0}", in(reg) self.prior_sie, options(nostack));
        }
        OWNED.store(false, Ordering::Release);
        let (_, after) = interrupt_state();
        crate::println!("Gensokyo: watchdog disarmed: sie-after={after}");
    }
}
