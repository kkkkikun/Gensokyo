//! RTC-backed realtime view of the existing monotonic counter. A platform
//! without a usable boot RTC sample keeps the historical boot-relative view.

use core::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use gensokyo::time::{ClockError, RealtimeAnchor, Timespec};
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
use gensokyo::time::{SleepError, Timebase};

static SECONDS: AtomicI64 = AtomicI64::new(-1);
static NANOS: AtomicI64 = AtomicI64::new(0);
static TICK: AtomicU64 = AtomicU64::new(0);

/// Publish at most once, on the sole boot hart before any user program.
/// A nonnegative second is the release marker for both other fields.
#[cfg(feature = "disk-elf")]
pub fn initialize(tick: u64, timestamp: Timespec) {
    NANOS.store(timestamp.nanoseconds(), Ordering::Relaxed);
    TICK.store(tick, Ordering::Relaxed);
    SECONDS.store(timestamp.seconds(), Ordering::Release);
    crate::user::publish_clock_asm_realtime(tick, timestamp.seconds(), timestamp.nanoseconds());
}

fn anchor() -> Option<RealtimeAnchor> {
    // Sole hart with interrupts disabled in kernel mode: Relaxed loads avoid
    // a fence/dbar barrier on every `clock_gettime(CLOCK_REALTIME)` call.
    let seconds = SECONDS.load(Ordering::Relaxed);
    let timestamp = Timespec::new(seconds, NANOS.load(Ordering::Relaxed)).ok()?;
    Some(RealtimeAnchor::new(TICK.load(Ordering::Relaxed), timestamp))
}

pub fn now() -> Result<(i64, i64), ClockError> {
    let clock = crate::arch::time::CLOCK.timebase()?;
    let ticks = crate::arch::time::ticks();
    match anchor() {
        Some(anchor) => anchor.now(clock, ticks),
        None => clock.now_timespec_signed(ticks),
    }
}

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn set_realtime(timestamp: Timespec) {
    let tick = crate::arch::time::ticks();
    NANOS.store(timestamp.nanoseconds(), Ordering::Relaxed);
    TICK.store(tick, Ordering::Relaxed);
    SECONDS.store(timestamp.seconds(), Ordering::Release);
    crate::user::publish_clock_asm_realtime(tick, timestamp.seconds(), timestamp.nanoseconds());
}

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn absolute_deadline(clock: Timebase, time: &Timespec) -> Result<u64, SleepError> {
    match anchor() {
        Some(anchor) => anchor.absolute_deadline(clock, time),
        None => clock.absolute_deadline(time),
    }
}
