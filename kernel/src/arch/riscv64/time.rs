//! The clock of the kernel: the time counter of the machine.
//!
//! The counter itself belongs to the architecture, so the reading of the
//! counter and the state of the clock stay here. The conversion of the ticks
//! into a time lives in the library, because it does not depend on the
//! architecture.
//!
//! The kernel has no driver for a real time clock and no external source of
//! time, so the clock of the kernel counts from the Unix epoch at the moment
//! the boot starts it. That epoch is a software choice of this kernel, not a
//! statement about the hardware of the machine.

use core::sync::atomic::{AtomicU64, Ordering};

use gensokyo::time::{ClockError, SleepError, Timebase, Timespec};

/// The ticks of the time counter of the machine.
///
/// The counter starts when the machine starts and counts at the frequency
/// that the device tree reports in `timebase-frequency`.
pub fn ticks() -> u64 {
    let value: u64;
    // SAFETY: reading the time counter has no side effect. One CPU reads it
    // and the interrupts are disabled.
    unsafe { core::arch::asm!("rdtime {0}", out(reg) value, options(nomem, nostack)) };
    value
}

/// Return the timebase frequency reported by the firmware DTB.
pub fn frequency(boot_info: &gensokyo::boot::BootInfo) -> Option<u64> {
    boot_info.timebase
}

/// The clock of the kernel.
///
/// The clock counts from the Unix epoch, because this project has no driver
/// for a real time clock that the kernel could read.
pub struct Clock {
    /// The frequency of the counter in ticks per second, zero while the clock
    /// is not started.
    frequency: AtomicU64,
    /// The value of the counter when the clock was started.
    origin_ticks: AtomicU64,
}

impl Clock {
    /// A clock that is not started.
    pub const fn new() -> Self {
        Self {
            frequency: AtomicU64::new(0),
            origin_ticks: AtomicU64::new(0),
        }
    }

    /// Start the clock with the frequency of the device tree.
    ///
    /// The origin is the value of the counter at this moment, so the clock
    /// counts the time that passed since the boot.
    ///
    /// The origin is stored first and the frequency last, with a release
    /// store. A reader that sees the frequency therefore also sees the origin
    /// that belongs to it. The clock is started once during the boot on the
    /// only processor of the machine; there is no guarantee for a later
    /// re-initialization while another processor reads the clock.
    pub fn start(&self, frequency: u64, origin_ticks: u64) -> Result<(), ClockError> {
        let timebase = Timebase::new(frequency, origin_ticks)?;
        self.origin_ticks
            .store(timebase.origin_ticks(), Ordering::Relaxed);
        self.frequency
            .store(timebase.frequency(), Ordering::Release);
        Ok(())
    }

    /// The seconds and the microseconds since the Unix epoch, in the signed
    /// form that the raw call writes into the user structure.
    ///
    /// A clock that is not started reports the error, and the kernel never
    /// guesses a frequency.
    pub fn now_signed(&self) -> Result<(i64, u64), ClockError> {
        let timebase = self.timebase()?;
        timebase.now_signed(ticks())
    }

    /// Seconds and nanoseconds since boot for `clock_gettime`.
    pub fn now_timespec_signed(&self) -> Result<(i64, i64), ClockError> {
        let timebase = self.timebase()?;
        timebase.now_timespec_signed(ticks())
    }

    /// The tick at which a duration ends.
    ///
    /// The deadline is the value of the counter at this moment plus the
    /// number of ticks that cover the duration. The duration is rounded up,
    /// so the deadline is never earlier than the requested end of the
    /// duration.
    ///
    /// A clock without a frequency has no deadline, and a duration that does
    /// not fit into the counter is refused.
    pub fn deadline(&self, duration: &Timespec) -> Result<u64, SleepError> {
        let frequency = self.frequency.load(Ordering::Acquire);
        if frequency == 0 {
            return Err(SleepError::NoTimebase);
        }
        let duration_ticks = gensokyo::time::ticks_for_duration(frequency, duration)?;
        ticks()
            .checked_add(duration_ticks)
            .ok_or(SleepError::Overflow)
    }

    /// Platform frequency and elapsed ticks from the chosen times(2) epoch.
    #[cfg(any(feature = "user-elf", feature = "disk-elf"))]
    pub fn accounting_time(&self) -> Result<(u64, u64), ClockError> {
        let t = self.timebase()?;
        let elapsed = ticks()
            .checked_sub(t.origin_ticks())
            .ok_or(ClockError::CounterWentBackwards)?;
        Ok((t.frequency(), elapsed))
    }

    /// The clock of the kernel with its frequency and its origin.
    pub(crate) fn timebase(&self) -> Result<Timebase, ClockError> {
        let frequency = self.frequency.load(Ordering::Acquire);
        let origin = self.origin_ticks.load(Ordering::Relaxed);
        Timebase::new(frequency, origin)
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

/// The clock of the kernel.
pub static CLOCK: Clock = Clock::new();

/// Wait until the counter reaches the deadline.
///
/// Without a scheduler, with one user program, the wait
/// occupies the processor until the deadline is reached. This is a stage of
/// the kernel that runs a single program: it is neither a blocking wait of a
/// scheduler nor a low power wait, and it does not save any power.
///
/// The comparison assumes that the counter does not run past its end during
/// the wait. A 64 bit counter at the frequency of a real machine needs
/// thousands of years for that, so the wait ends at the right moment.
///
/// Return false if the optional user-run watchdog expires; the syscall must
/// release its Rust borrow before the trap boundary terminates the program.
/// S-mode remains non-interruptible, so this cooperative check is necessary.
/// A scheduler with a timer interrupt replaces this function: it would park
/// the program and let it run again when the interrupt of the timer arrives.
pub fn wait_until(deadline: u64) -> bool {
    while ticks() < deadline {
        #[cfg(feature = "disk-suite")]
        if super::watchdog::expired().is_some() || super::watchdog::current_fatal_alarm_due() {
            return false;
        }
        core::hint::spin_loop();
    }
    true
}
