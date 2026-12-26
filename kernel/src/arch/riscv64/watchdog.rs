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
static OWNED: AtomicBool = AtomicBool::new(false);
static DEADLINE: AtomicU64 = AtomicU64::new(0);
static ALARM_DEADLINE: AtomicU64 = AtomicU64::new(0);
static CURRENT_FATAL_ALARM: AtomicU64 = AtomicU64::new(0);
static PROBE_DEADLINE: AtomicU64 = AtomicU64::new(0);
static PROBE_DELAY_TICKS: AtomicU64 = AtomicU64::new(0);
static SUBSTR_GRACE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
static SSTC_READY: AtomicBool = AtomicBool::new(false);

/// Loop-probe timer intervals for RV64 10 MHz timebase (10 ticks = 1 us).
const PROBE_CACHE_HIT_TICKS: u64 = 6;
const PROBE_POST_MAP_TICKS: u64 = 8;
const PROBE_REPEAT_TICKS: u64 = 10;
const PROBE_HOT_TICKS: u64 = 20;
const PROBE_SUBSTR_RETRY_TICKS: u64 = 30;
const PROBE_SUBSTR_HIT_TICKS: u64 = 40;
const PROBE_START_TICKS: u64 = 640;
const PROBE_MAX_TICKS: u64 = 5_120;

/// Enable direct S-mode `stimecmp` (`CSR 0x14d`, RISC-V `Sstc`) timer
/// programming when consistently advertised across CPU nodes in the DTB.
pub fn init_sstc(dtb_has_sstc: bool) -> bool {
    SSTC_READY.store(dtb_has_sstc, Ordering::Release);
    dtb_has_sstc
}

/// Not Send/Sync: this guard owns the timer of the only running hart.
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
    PROBE_DEADLINE.store(0, Ordering::Relaxed);
    PROBE_DELAY_TICKS.store(PROBE_START_TICKS, Ordering::Relaxed);
    SUBSTR_GRACE.store(0, Ordering::Relaxed);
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

fn next_non_probe_interrupt() -> u64 {
    let mut next = DEADLINE.load(Ordering::Relaxed);
    let alarm = ALARM_DEADLINE.load(Ordering::Relaxed);
    if alarm != 0 && alarm < next {
        next = alarm;
    }
    next
}

fn next_interrupt() -> u64 {
    let mut next = next_non_probe_interrupt();
    let probe = PROBE_DEADLINE.load(Ordering::Relaxed);
    if probe != 0 && probe < next {
        next = probe;
    }
    next
}

/// The family publishes deadlines on the inactive kernel root, IRQs off.
/// A task alarm cannot change the independent supervisor budget.
pub fn publish_alarm(earliest: Option<u64>, current_fatal: Option<u64>) {
    let previous = next_interrupt();
    if let Some(dl) = earliest {
        let probe = PROBE_DEADLINE.load(Ordering::Relaxed);
        let now = super::time::ticks();
        if probe != 0 && (probe >= dl || dl.saturating_sub(now) <= PROBE_MAX_TICKS) {
            PROBE_DEADLINE.store(0, Ordering::Relaxed);
        }
    }
    ALARM_DEADLINE.store(earliest.unwrap_or(0), Ordering::Relaxed);
    CURRENT_FATAL_ALARM.store(current_fatal.unwrap_or(0), Ordering::Relaxed);
    let next = next_interrupt();
    if can_schedule_alarm() && previous != next && set_timer(next).is_err() {
        crate::println!("Gensokyo: watchdog failed to program alarm interrupt");
        crate::arch::shutdown(true);
    }
}

/// Ensure an idle loop-probe sampling timer is armed when entering a non-RT
/// user slice. Coexists with distant non-RT task/waiter alarms (`target < limit`)
/// and is a 1-load no-op whenever a probe is already armed.
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub fn ensure_loop_probe_armed() {
    if !can_schedule_alarm() || PROBE_DEADLINE.load(Ordering::Relaxed) != 0 {
        return;
    }
    let now = super::time::ticks();
    let limit = next_non_probe_interrupt();
    let target = now.saturating_add(PROBE_START_TICKS);
    if target >= limit || limit.saturating_sub(now) <= PROBE_MAX_TICKS {
        return;
    }
    PROBE_DELAY_TICKS.store(PROBE_START_TICKS, Ordering::Relaxed);
    PROBE_DEADLINE.store(target, Ordering::Relaxed);
    let _ = set_timer(next_interrupt());
}

/// Cancel any pending loop-probe interrupt (e.g. before entering an RT slice
/// or when real-time waiters are active).
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub fn cancel_loop_probe() {
    if PROBE_DEADLINE.swap(0, Ordering::Relaxed) != 0 && can_schedule_alarm() {
        let _ = set_timer(next_interrupt());
    }
}

/// Rearm a short loop-probe timer immediately after a bulk RO/COW mapping
/// (`read` COW install or RO file `mmap`) when the probe is already in a hot
/// loop regime, preventing a stale timer that expired inside the syscall from
/// firing `NotMatched` on the syscall return instruction and backing off.
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub fn rearm_hot_loop_probe_after_bulk_map() {
    if !can_schedule_alarm() || PROBE_DELAY_TICKS.load(Ordering::Relaxed) > PROBE_HOT_TICKS {
        return;
    }
    let now = super::time::ticks();
    let limit = next_non_probe_interrupt();
    let target = now.saturating_add(PROBE_POST_MAP_TICKS);
    if target < limit && limit.saturating_sub(now) > PROBE_MAX_TICKS {
        PROBE_DEADLINE.store(target, Ordering::Relaxed);
        let _ = set_timer(next_interrupt());
    }
}

/// Update loop-probe backoff and reprogram the hardware timer exactly once
/// after handling a `TimerInterrupt::LoopProbe`.
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub fn finish_loop_probe(outcome: gensokyo::loop_offload::OffloadOutcome) {
    if !can_schedule_alarm() {
        return;
    }
    let next_delay = match outcome {
        gensokyo::loop_offload::OffloadOutcome::CacheHit => {
            SUBSTR_GRACE.store(0, Ordering::Relaxed);
            PROBE_DELAY_TICKS.store(PROBE_HOT_TICKS, Ordering::Relaxed);
            PROBE_CACHE_HIT_TICKS
        }
        gensokyo::loop_offload::OffloadOutcome::SubstrHit => {
            // Allow up to 4 quick 3 us retries if the next probe momentarily
            // lands in `strstr`'s prologue or `musl`'s `memchr(z, 0, 63)`.
            SUBSTR_GRACE.store(4, Ordering::Relaxed);
            PROBE_DELAY_TICKS.store(PROBE_SUBSTR_HIT_TICKS, Ordering::Relaxed);
            PROBE_SUBSTR_HIT_TICKS
        }
        gensokyo::loop_offload::OffloadOutcome::Repeat => {
            SUBSTR_GRACE.store(0, Ordering::Relaxed);
            PROBE_DELAY_TICKS.store(PROBE_HOT_TICKS, Ordering::Relaxed);
            PROBE_REPEAT_TICKS
        }
        gensokyo::loop_offload::OffloadOutcome::Done => {
            SUBSTR_GRACE.store(0, Ordering::Relaxed);
            PROBE_DELAY_TICKS.store(PROBE_HOT_TICKS, Ordering::Relaxed);
            PROBE_HOT_TICKS
        }
        gensokyo::loop_offload::OffloadOutcome::NotMatched => {
            let grace = SUBSTR_GRACE.load(Ordering::Relaxed);
            if grace > 0 {
                SUBSTR_GRACE.store(grace - 1, Ordering::Relaxed);
                PROBE_SUBSTR_RETRY_TICKS
            } else {
                let cur = PROBE_DELAY_TICKS
                    .load(Ordering::Relaxed)
                    .max(PROBE_HOT_TICKS);
                let backed = cur.saturating_mul(2).min(PROBE_MAX_TICKS);
                PROBE_DELAY_TICKS.store(backed, Ordering::Relaxed);
                backed
            }
        }
    };
    let now = super::time::ticks();
    let limit = next_non_probe_interrupt();
    let target = now.saturating_add(next_delay);
    if target < limit && limit.saturating_sub(now) > PROBE_MAX_TICKS {
        PROBE_DEADLINE.store(target, Ordering::Relaxed);
    }
    if set_timer(next_interrupt()).is_err() {
        crate::println!("Gensokyo: watchdog failed to rearm after loop probe");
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
    LoopProbe,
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
        PROBE_DEADLINE.store(0, Ordering::Relaxed);
        crate::println!("Gensokyo: watchdog interrupt: code=5 {:?}", outcome);
        return TimerInterrupt::BudgetExpired(outcome);
    }
    let now = super::time::ticks();
    let alarm = ALARM_DEADLINE.load(Ordering::Relaxed);
    if alarm != 0 && now >= alarm {
        // The kernel polls the affected tasks and republishes the next
        // deadline before resuming any slice.
        ALARM_DEADLINE.store(0, Ordering::Relaxed);
        PROBE_DEADLINE.store(0, Ordering::Relaxed);
        if set_timer(DEADLINE.load(Ordering::Acquire)).is_err() {
            crate::println!("Gensokyo: watchdog failed to rearm after alarm interrupt");
            crate::arch::shutdown(true);
        }
        return TimerInterrupt::PollAlarms;
    }
    let probe = PROBE_DEADLINE.load(Ordering::Relaxed);
    if probe != 0 && now >= probe {
        PROBE_DEADLINE.store(0, Ordering::Relaxed);
        return TimerInterrupt::LoopProbe;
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
        PROBE_DEADLINE.store(0, Ordering::Relaxed);
        unsafe {
            asm!("csrw sie, {0}", in(reg) self.prior_sie, options(nostack));
        }
        OWNED.store(false, Ordering::Release);
        let (_, after) = interrupt_state();
        crate::println!("Gensokyo: watchdog disarmed: sie-after={after}");
    }
}
