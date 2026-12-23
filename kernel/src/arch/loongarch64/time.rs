//! Monotonic stable-counter clock for LoongArch64.
//!
//! Reads the 64-bit constant-frequency counter via `rdtime.d` and resolves its
//! frequency from architectural CPUCFG words `0x4` (`CCFREQ`) and `0x5`
//! (`CCMUL`/`CCDIV`), falling back to DTB `timebase-frequency` only if CPUCFG
//! does not report a non-zero frequency.

use core::sync::atomic::{AtomicU64, Ordering};

use gensokyo::time::{ClockError, SleepError, Timebase, Timespec};

/// Read the 64-bit constant-frequency stable counter.
pub fn ticks() -> u64 {
    let value: u64;
    // SAFETY: `rdtime.d` has no memory side effects; one CPU executes with
    // interrupts disabled.
    unsafe {
        core::arch::asm!("rdtime.d {val}, $zero", val = out(reg) value, options(nomem, nostack))
    };
    value
}

fn cpucfg(index: u32) -> u32 {
    let value: u32;
    // SAFETY: `cpucfg` reads read-only processor configuration words without
    // memory or stack side effects.
    unsafe {
        core::arch::asm!(
            "cpucfg {out}, {idx}",
            idx = in(reg) index,
            out = lateout(reg) value,
            options(nomem, nostack),
        )
    };
    value
}

/// Discover the constant-counter frequency from CPUCFG `0x4`/`0x5`, falling
/// back to the DTB `timebase-frequency` if present.
pub fn frequency(boot_info: &gensokyo::boot::BootInfo) -> Option<u64> {
    gensokyo::time::loongarch_const_frequency(cpucfg(4), cpucfg(5)).or(boot_info.timebase)
}

/// The monotonic clock of the kernel, anchored at boot.
pub struct Clock {
    frequency: AtomicU64,
    origin_ticks: AtomicU64,
}

impl Clock {
    pub const fn new() -> Self {
        Self {
            frequency: AtomicU64::new(0),
            origin_ticks: AtomicU64::new(0),
        }
    }

    /// Start the clock once at boot with the discovered counter frequency.
    pub fn start(&self, frequency: u64, origin_ticks: u64) -> Result<(), ClockError> {
        let timebase = Timebase::new(frequency, origin_ticks)?;
        self.origin_ticks
            .store(timebase.origin_ticks(), Ordering::Relaxed);
        self.frequency
            .store(timebase.frequency(), Ordering::Release);
        crate::user::publish_clock_asm_monotonic(timebase.frequency(), timebase.origin_ticks());
        Ok(())
    }

    pub fn now_timespec_signed(&self) -> Result<(i64, i64), ClockError> {
        let timebase = self.timebase()?;
        timebase.now_timespec_signed(ticks())
    }

    pub fn deadline(&self, duration: &Timespec) -> Result<u64, SleepError> {
        let frequency = self.frequency.load(Ordering::Relaxed);
        if frequency == 0 {
            return Err(SleepError::NoTimebase);
        }
        let duration_ticks = gensokyo::time::ticks_for_duration(frequency, duration)?;
        ticks()
            .checked_add(duration_ticks)
            .ok_or(SleepError::Overflow)
    }

    #[cfg(any(feature = "user-elf", feature = "disk-elf"))]
    pub fn accounting_time(&self) -> Result<(u64, u64), ClockError> {
        let t = self.timebase()?;
        let elapsed = ticks()
            .checked_sub(t.origin_ticks())
            .ok_or(ClockError::CounterWentBackwards)?;
        Ok((t.frequency(), elapsed))
    }

    pub(crate) fn timebase(&self) -> Result<Timebase, ClockError> {
        // Sole hart, started once during boot with Release before user mode.
        let frequency = self.frequency.load(Ordering::Relaxed);
        let origin = self.origin_ticks.load(Ordering::Relaxed);
        Timebase::new(frequency, origin)
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

/// The global kernel clock instance.
pub static CLOCK: Clock = Clock::new();

/// Spin-wait until the stable counter reaches `deadline`, cooperating with the
/// optional single-owner `watchdog` when `disk-suite` is enabled.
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
