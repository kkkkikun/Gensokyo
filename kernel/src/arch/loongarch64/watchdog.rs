//! Single-owner wall-clock budget for a LoongArch64 timed user run.
//!
//! PLV0 remains non-interruptible (`CRMD.IE == 0`) throughout kernel execution
//! so Rust locks/borrows are never preempted by an IRQ. Only the architectural
//! core timer (`CSR_TCFG 0x41` / `CSR_TICLR 0x44` / `ECFG.LIE[11]`) is enabled
//! while one `Budget` guard is alive, and `LOONGARCH64_USER_PRMD` temporarily
//! carries `PRMD.PIE = 1` so the timer can preempt CPU-bound PLV3 loops. Syscalls
//! and `wait_until` still poll `expired()` cooperatively while in PLV0.

use core::arch::asm;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gensokyo::time::{loongarch_oneshot_tcfg, Timespec};

use crate::user::UserEnd;

const CRMD_IE: usize = 1 << 2;
const ECFG_TI: usize = 1 << 11;
static OWNED: AtomicBool = AtomicBool::new(false);
static DEADLINE: AtomicU64 = AtomicU64::new(0);
static ALARM_DEADLINE: AtomicU64 = AtomicU64::new(0);
static CURRENT_FATAL_ALARM: AtomicU64 = AtomicU64::new(0);
static PROBE_DEADLINE: AtomicU64 = AtomicU64::new(0);
static PROBE_DELAY_TICKS: AtomicU64 = AtomicU64::new(0);
static SUBSTR_GRACE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// Loop-probe timer intervals for LA64 100 MHz timebase (100 ticks = 1 us).
const PROBE_CACHE_HIT_TICKS: u64 = 60;
const PROBE_POST_MAP_TICKS: u64 = 80;
const PROBE_REPEAT_TICKS: u64 = 100;
const PROBE_HOT_TICKS: u64 = 200;
const PROBE_SUBSTR_RETRY_TICKS: u64 = 300;
const PROBE_SUBSTR_HIT_TICKS: u64 = 400;
const PROBE_START_TICKS: u64 = 6_400;
const PROBE_MAX_TICKS: u64 = 51_200;

/// Not `Send`/`Sync`: this guard owns the single hart's core timer.
pub struct Budget {
    prior_ecfg: usize,
    _hart: PhantomData<*mut ()>,
}

fn interrupt_state() -> (usize, usize) {
    let crmd: usize;
    let ecfg: usize;
    // SAFETY: reading `CSR_CRMD (0x0)` and `CSR_ECFG (0x4)` in PLV0 has no
    // side effects; boot initializes interrupts disabled and `ECFG = 0`.
    unsafe {
        asm!(
            "csrrd {crmd}, 0x0",
            "csrrd {ecfg}, 0x4",
            crmd = out(reg) crmd,
            ecfg = out(reg) ecfg,
            options(nomem, nostack),
        );
    }
    (crmd, ecfg)
}

fn clear_pending_timer() {
    let one: usize = 1;
    // SAFETY: `CSR_TICLR (0x44)` bit 0 is write-1-to-clear for local timer IRQ.
    // `csrwr` overwrites its GPR operand with the prior CSR value (`0`), so it
    // must be `inout(reg)` rather than `in(reg)`.
    unsafe {
        asm!("csrwr {val}, 0x44", val = inout(reg) one => _, options(nomem, nostack));
    }
}

fn program_oneshot(deadline: u64) {
    let remaining = deadline.saturating_sub(super::time::ticks());
    let tcfg = loongarch_oneshot_tcfg(remaining) as usize;
    clear_pending_timer();
    // SAFETY: `CSR_TCFG (0x41)` configures single-shot architectural core timer
    // (`En = 1, Periodic = 0`). `csrwr` swaps old CSR into `tcfg`, so `inout` is required.
    unsafe {
        asm!("csrwr {tcfg}, 0x41", tcfg = inout(reg) tcfg => _, options(nomem, nostack));
    }
}

fn disable_timer() {
    // SAFETY: writing 0 to `CSR_TCFG (0x41)` disables the core timer counter;
    // `clear_pending_timer()` clears any latched `ESTAT.IS[11]`.
    unsafe {
        asm!("csrwr $zero, 0x41", options(nomem, nostack));
    }
    clear_pending_timer();
}

/// Arm the caller's user-run budget on LoongArch64. Refuses to commandeer active
/// PLV0/ECFG interrupts or guess an uninitialized timebase.
pub fn arm(duration: &Timespec) -> Result<Budget, &'static str> {
    let (crmd, prior_ecfg) = interrupt_state();
    if crmd & CRMD_IE != 0 || prior_ecfg != 0 {
        return Err("watchdog requires exclusive timer and PLV0 IRQs disabled");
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
    super::user::LOONGARCH64_USER_PRMD.store(
        super::user::USER_PRMD | super::user::PRMD_PIE,
        Ordering::Release,
    );
    program_oneshot(deadline);
    let ecfg_ti = ECFG_TI;
    // SAFETY: `CRMD.IE == 0` keeps PLV0 non-interruptible while enabling `ECFG.TI`.
    // PLV3 user slices observe `PRMD.PIE = 1` via `LOONGARCH64_USER_PRMD`.
    unsafe {
        asm!("csrwr {ecfg}, 0x4", ecfg = inout(reg) ecfg_ti => _, options(nomem, nostack));
    }
    crate::println!(
        "Gensokyo: watchdog armed: deadline={deadline} ecfg-before={prior_ecfg} crmd-ie={}",
        crmd & CRMD_IE
    );
    Ok(Budget {
        prior_ecfg,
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
    if can_schedule_alarm() && previous != next {
        program_oneshot(next);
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
    program_oneshot(next_interrupt());
}

/// Cancel any pending loop-probe interrupt before entering an RT slice or while
/// real-time waiters are active.
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub fn cancel_loop_probe() {
    if PROBE_DEADLINE.swap(0, Ordering::Relaxed) != 0 && can_schedule_alarm() {
        program_oneshot(next_interrupt());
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
        program_oneshot(next_interrupt());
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
    program_oneshot(next_interrupt());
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

/// Handle `ESTAT.Ecode = 0 / IS[11]` (TI) on the trusted user trap stack.
/// Early/capped intervals are rearmed and resume at the exact `ERA`.
pub fn timer_interrupt() -> TimerInterrupt {
    clear_pending_timer();
    if !OWNED.load(Ordering::Acquire) {
        crate::println!("Gensokyo: watchdog invariant failed: unowned timer interrupt");
        crate::arch::shutdown(true);
    }
    if let Some(outcome) = expired() {
        disable_timer();
        PROBE_DEADLINE.store(0, Ordering::Relaxed);
        crate::println!("Gensokyo: watchdog interrupt: code=0/ti {:?}", outcome);
        return TimerInterrupt::BudgetExpired(outcome);
    }
    let now = super::time::ticks();
    let alarm = ALARM_DEADLINE.load(Ordering::Relaxed);
    if alarm != 0 && now >= alarm {
        // The kernel polls the affected tasks and republishes the next
        // deadline before resuming any slice.
        ALARM_DEADLINE.store(0, Ordering::Relaxed);
        PROBE_DEADLINE.store(0, Ordering::Relaxed);
        program_oneshot(DEADLINE.load(Ordering::Acquire));
        return TimerInterrupt::PollAlarms;
    }
    let probe = PROBE_DEADLINE.load(Ordering::Relaxed);
    if probe != 0 && now >= probe {
        PROBE_DEADLINE.store(0, Ordering::Relaxed);
        return TimerInterrupt::LoopProbe;
    }
    program_oneshot(next_interrupt());
    TimerInterrupt::Continue
}

impl Drop for Budget {
    fn drop(&mut self) {
        let (crmd, _) = interrupt_state();
        assert_eq!(
            crmd & CRMD_IE,
            0,
            "watchdog cleanup needs non-interruptible PLV0"
        );
        // SAFETY: mask `CSR_ECFG` (`0`) and stop hardware timer before clearing
        // `LOONGARCH64_USER_PRMD.PIE` and restoring prior `ECFG`.
        unsafe {
            asm!("csrwr $zero, 0x4", options(nomem, nostack));
        }
        disable_timer();
        super::user::LOONGARCH64_USER_PRMD.store(super::user::USER_PRMD, Ordering::Release);
        DEADLINE.store(0, Ordering::Release);
        ALARM_DEADLINE.store(0, Ordering::Relaxed);
        CURRENT_FATAL_ALARM.store(0, Ordering::Relaxed);
        PROBE_DEADLINE.store(0, Ordering::Relaxed);
        let prior = self.prior_ecfg;
        // SAFETY: `prior_ecfg` was zero and timer IRQ was cancelled above.
        unsafe {
            asm!("csrwr {ecfg}, 0x4", ecfg = inout(reg) prior => _, options(nomem, nostack));
        }
        OWNED.store(false, Ordering::Release);
        let (_, after) = interrupt_state();
        crate::println!("Gensokyo: watchdog disarmed: ecfg-after={after}");
    }
}
