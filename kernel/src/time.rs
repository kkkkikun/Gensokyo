//! Architecture-independent time64 conversion for hardware counters.
//! Monotonic time is elapsed since boot. A realtime clock may instead
//! pair the same counter with a separately sampled Unix timestamp.

/// The size of the `timeval` structure of the raw call.
///
/// The upstream basic test declares the structure itself
/// (`basic/user/include/stddef.h`): `TimeVal { uint64 sec; uint64 usec; }`,
/// so the layout of the raw call is fixed by that declaration and not by this
/// kernel.
pub const TIMEVAL_SIZE: usize = 16;

/// The size of the `timezone` structure of the raw call.
///
/// The upstream test passes a null pointer for the time zone, so the kernel
/// only needs the size for the rule that a non null pointer is written.
pub const TIMEZONE_SIZE: usize = 8;

/// The size of the `timespec` structure of the raw sleep call.
///
/// The structure holds two 64 bit values, so it is sixteen bytes on every
/// machine this kernel supports.
pub const TIMESPEC_SIZE: usize = 16;

/// The number of nanoseconds in a second.
const NANOSECONDS_PER_SECOND: u128 = 1_000_000_000;

/// The number of microseconds in a second.
const MICROSECONDS_PER_SECOND: u128 = 1_000_000;

/// A duration of the raw sleep call.
///
/// The fields are the fields of the `timespec` structure of the raw call: the
/// seconds and the nanoseconds that belong to the second. Both are signed,
/// because the raw convention refuses a negative duration instead of reading
/// it as a very large one.
///
/// The fields are private, so a duration can only be built through
/// [`Timespec::new`], which refuses a duration that is not a length of time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timespec {
    /// The whole seconds of the duration.
    seconds: i64,
    /// The nanoseconds that belong to the second.
    nanoseconds: i64,
}

/// Why a sleep request cannot be served.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SleepError {
    /// The counter has no known frequency, so no duration can be measured.
    NoTimebase,
    /// The request does not describe a valid duration.
    Invalid,
    /// The duration does not fit into the counter of the machine.
    Overflow,
}

impl Timespec {
    /// A duration that the raw call accepts.
    ///
    /// A negative number of seconds or nanoseconds and a number of
    /// nanoseconds that is not below a billion are refused: they do not
    /// describe a length of time.
    pub fn new(seconds: i64, nanoseconds: i64) -> Result<Self, SleepError> {
        if seconds < 0 || nanoseconds < 0 || nanoseconds >= NANOSECONDS_PER_SECOND as i64 {
            return Err(SleepError::Invalid);
        }
        Ok(Self {
            seconds,
            nanoseconds,
        })
    }

    /// The whole seconds of the duration.
    pub fn seconds(&self) -> i64 {
        self.seconds
    }

    /// The nanoseconds that belong to the second.
    pub fn nanoseconds(&self) -> i64 {
        self.nanoseconds
    }

    /// Whether the duration is a length of time.
    ///
    /// The conversion checks this again, so a duration that was built in any
    /// other way cannot reach the arithmetic of the conversion as a negative
    /// number that turns into a very large one.
    pub fn is_valid(&self) -> bool {
        self.seconds >= 0
            && self.nanoseconds >= 0
            && self.nanoseconds < NANOSECONDS_PER_SECOND as i64
    }

    /// The whole duration in nanoseconds.
    ///
    /// The wide integer holds the largest duration that the raw call accepts
    /// without any risk of an overflow.
    pub fn total_nanoseconds(&self) -> u128 {
        u128::from(self.seconds as u64) * NANOSECONDS_PER_SECOND
            + u128::from(self.nanoseconds as u64)
    }
}

/// The number of ticks of a counter with the given frequency that cover the
/// duration.
///
/// The result is rounded up, so a wait for the duration never ends before the
/// duration is over. A duration that does not fit into the counter is refused
/// instead of being shortened.
///
/// The duration is checked again here, so a duration that was not built
/// through [`Timespec::new`] cannot reach the arithmetic as a negative number
/// that would turn into a very large one.
pub fn ticks_for_duration(frequency: u64, duration: &Timespec) -> Result<u64, SleepError> {
    if !duration.is_valid() {
        return Err(SleepError::Invalid);
    }
    ticks_for_nanoseconds(frequency, duration.total_nanoseconds())
}

fn ticks_for_nanoseconds(frequency: u64, nanos: u128) -> Result<u64, SleepError> {
    if frequency == 0 {
        return Err(SleepError::NoTimebase);
    }
    let scaled = nanos
        .checked_mul(u128::from(frequency))
        .ok_or(SleepError::Overflow)?;
    // The addition rounds the division up, so the last tick of the duration
    // is not cut off.
    let ticks = scaled
        .checked_add(NANOSECONDS_PER_SECOND - 1)
        .ok_or(SleepError::Overflow)?
        / NANOSECONDS_PER_SECOND;
    u64::try_from(ticks).map_err(|_| SleepError::Overflow)
}

/// Why the clock cannot report a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockError {
    /// The frequency of the counter is not known or is not usable.
    NoTimebase,
    /// The counter is behind the value that started the clock.
    CounterWentBackwards,
    /// The conversion does not fit into the reported values.
    Overflow,
}

/// A counter frequency and its monotonic origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timebase {
    /// The frequency of the counter in ticks per second.
    frequency: u64,
    /// The value of the counter when the clock was started.
    origin_ticks: u64,
}

impl Timebase {
    /// A clock that counts the ticks of a counter with the given frequency.
    ///
    /// The frequency must not be zero, because a counter without a frequency
    /// cannot be converted into a time.
    pub const fn new(frequency: u64, origin_ticks: u64) -> Result<Self, ClockError> {
        if frequency == 0 {
            return Err(ClockError::NoTimebase);
        }
        Ok(Self {
            frequency,
            origin_ticks,
        })
    }

    /// The frequency of the counter in ticks per second.
    pub const fn frequency(&self) -> u64 {
        self.frequency
    }

    /// One hardware tick rounded up to the observable time64 ABI granularity.
    /// Frequencies below 1 GHz may be fractional in ns and must not report
    /// a resolution finer than the counter. At or above 1 GHz the ABI
    /// cannot report fractions of a nanosecond.
    pub fn resolution_timespec(&self) -> (i64, i64) {
        let units = NANOSECONDS_PER_SECOND as u64;
        let nanoseconds = units.div_ceil(self.frequency);
        ((nanoseconds / units) as i64, (nanoseconds % units) as i64)
    }

    /// The value of the counter when the clock was started.
    pub const fn origin_ticks(&self) -> u64 {
        self.origin_ticks
    }

    /// Convert counter ticks to `(seconds, subsecond_units)` using `unit_per_second`
    /// (`MICROSECONDS_PER_SECOND` or `NANOSECONDS_PER_SECOND`).
    #[inline]
    fn elapsed(&self, ticks: u64, unit_per_second: u64) -> Result<(u64, u64), ClockError> {
        let elapsed = ticks
            .checked_sub(self.origin_ticks)
            .ok_or(ClockError::CounterWentBackwards)?;
        let freq = self.frequency;
        let seconds = elapsed / freq;
        let rest = elapsed % freq;
        // Fast 64-bit conversion for standard QEMU timebases (10 MHz RV64,
        // 100 MHz LA64) and any frequency where `rest * unit_per_second` fits
        // in `u64` (true whenever `freq <= 1_000_000_000`, since `rest < freq`).
        // Avoids 128-bit `__udivti3` / `__umodti3` software division calls.
        let subsecond = if freq == 100_000_000 && unit_per_second == 1_000_000_000 {
            rest * 10
        } else if freq == 10_000_000 && unit_per_second == 1_000_000_000 {
            rest * 100
        } else if freq == 100_000_000 && unit_per_second == 1_000_000 {
            rest / 100
        } else if freq == 10_000_000 && unit_per_second == 1_000_000 {
            rest / 10
        } else if let Some(scaled) = rest.checked_mul(unit_per_second) {
            scaled / freq
        } else {
            ((u128::from(rest) * u128::from(unit_per_second)) / u128::from(freq)) as u64
        };
        Ok((seconds, subsecond))
    }

    /// The seconds and microseconds elapsed since the counter origin.
    ///
    /// The whole computation uses a wide integer, so a counter that runs fast
    /// and a long time cannot overflow the multiplication.
    pub fn now(&self, ticks: u64) -> Result<(u64, u64), ClockError> {
        self.elapsed(ticks, MICROSECONDS_PER_SECOND as u64)
    }

    /// The seconds and microseconds since the counter origin, in the signed
    /// form that the raw call writes into the user structure.
    ///
    /// The raw call writes a signed time, so a number of seconds that does not
    /// fit into a signed 64 bit value is refused instead of being written as
    /// a positive number that is far in the future.
    pub fn now_signed(&self, ticks: u64) -> Result<(i64, u64), ClockError> {
        let (seconds, microseconds) = self.now(ticks)?;
        let seconds = i64::try_from(seconds).map_err(|_| ClockError::Overflow)?;
        Ok((seconds, microseconds))
    }

    /// The seconds and the nanoseconds since boot, in signed `timespec` form.
    pub fn now_timespec_signed(&self, ticks: u64) -> Result<(i64, i64), ClockError> {
        let (seconds, nanoseconds) = self.elapsed(ticks, NANOSECONDS_PER_SECOND as u64)?;
        let seconds = i64::try_from(seconds).map_err(|_| ClockError::Overflow)?;
        let nanoseconds = i64::try_from(nanoseconds).map_err(|_| ClockError::Overflow)?;
        Ok((seconds, nanoseconds))
    }

    /// Convert a monotonic absolute timestamp to its first eligible tick.
    pub fn absolute_deadline(&self, time: &Timespec) -> Result<u64, SleepError> {
        self.origin_ticks
            .checked_add(ticks_for_duration(self.frequency, time)?)
            .ok_or(SleepError::Overflow)
    }
}

/// A fixed pairing of a Unix timestamp and a tick of the monotonic counter.
/// One sample can drive realtime queries and translate realtime deadlines,
/// without applying an epoch offset to monotonic accounting or timers.
#[derive(Clone, Copy)]
pub struct RealtimeAnchor {
    tick: u64,
    timestamp: Timespec,
}

impl RealtimeAnchor {
    pub const fn new(tick: u64, timestamp: Timespec) -> Self {
        Self { tick, timestamp }
    }

    pub fn now(&self, clock: Timebase, ticks: u64) -> Result<(i64, i64), ClockError> {
        let anchored = Timebase {
            origin_ticks: self.tick,
            ..clock
        };
        let (seconds, nanos) = anchored.elapsed(ticks, NANOSECONDS_PER_SECOND as u64)?;
        let base_secs = self.timestamp.seconds() as u64;
        let base_nanos = self.timestamp.nanoseconds() as u64;
        let ns_sum = base_nanos + nanos;
        let (carry, out_nanos) = if ns_sum >= NANOSECONDS_PER_SECOND as u64 {
            (1u64, ns_sum - NANOSECONDS_PER_SECOND as u64)
        } else {
            (0u64, ns_sum)
        };
        let total_secs = base_secs
            .checked_add(seconds)
            .and_then(|s| s.checked_add(carry))
            .ok_or(ClockError::Overflow)?;
        let out_secs = i64::try_from(total_secs).map_err(|_| ClockError::Overflow)?;
        Ok((out_secs, out_nanos as i64))
    }

    /// A deadline at or before the RTC sample has already expired. For a
    /// later one, round the elapsed interval up to the first eligible tick.
    pub fn absolute_deadline(&self, clock: Timebase, time: &Timespec) -> Result<u64, SleepError> {
        let elapsed = time
            .total_nanoseconds()
            .saturating_sub(self.timestamp.total_nanoseconds());
        self.tick
            .checked_add(ticks_for_nanoseconds(clock.frequency, elapsed)?)
            .ok_or(SleepError::Overflow)
    }
}

/// Compute LoongArch constant-counter frequency from CPUCFG words `0x4`
/// (`CCFREQ`) and `0x5` (`CCMUL` in bits `[15:0]`, `CCDIV` in bits `[31:16]`):
/// `CCFREQ * CCMUL / CCDIV`.
///
/// Returns `None` if any factor is zero, the multiplication overflows `u64`,
/// or integer division truncates to zero.
pub fn loongarch_const_frequency(cfg4: u32, cfg5: u32) -> Option<u64> {
    let base = u64::from(cfg4);
    let mul = u64::from(cfg5 & 0xffff);
    let div = u64::from(cfg5 >> 16);
    if base == 0 || mul == 0 || div == 0 {
        return None;
    }
    let hz = base.checked_mul(mul)? / div;
    (hz != 0).then_some(hz)
}

/// Encode a single-shot `CSR_TCFG` value (`En = 1`, `Periodic = 0`, 4-tick
/// aligned `InitVal`) bounded to the architectural minimum 32-bit timer width.
/// Longer remaining intervals fire at `0xffff_fffc` ticks and rearm cleanly.
pub fn loongarch_oneshot_tcfg(remaining_ticks: u64) -> u64 {
    const MAX_ONESHOT_TICKS: u64 = 0xffff_fffc;
    const TCFG_EN: u64 = 1;
    let aligned = (remaining_ticks.min(MAX_ONESHOT_TICKS).saturating_add(3) & !0x3).max(4);
    aligned | TCFG_EN
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realtime_anchor_crosses_seconds_and_rounds_deadlines_on_the_same_counter() {
        let clock = Timebase::new(10, 1000).unwrap();
        let base = Timespec::new(1_700_000_000, 950_000_000).unwrap();
        let anchor = RealtimeAnchor::new(1200, base);

        assert_eq!(anchor.now(clock, 1201), Ok((1_700_000_001, 50_000_000)));
        assert_eq!(clock.now_timespec_signed(1201), Ok((20, 100_000_000)));
        assert_eq!(
            anchor.now(clock, 1199),
            Err(ClockError::CounterWentBackwards)
        );
        assert_eq!(
            anchor.absolute_deadline(clock, &Timespec::new(1_700_000_000, 950_000_001).unwrap()),
            Ok(1201)
        );
        assert_eq!(
            anchor.absolute_deadline(clock, &Timespec::new(1_700_000_001, 50_000_001).unwrap()),
            Ok(1202)
        );
        assert_eq!(
            anchor.absolute_deadline(clock, &Timespec::new(0, 0).unwrap()),
            Ok(1200)
        );
        assert_eq!(
            clock.absolute_deadline(&Timespec::new(20, 1).unwrap()),
            Ok(1201)
        );
    }

    #[test]
    fn counter_resolution_is_nonzero_and_normalized() {
        for (frequency, expected) in [
            (1, (1, 0)),
            (3, (0, 333_333_334)),
            (10_000_000, (0, 100)),
            (100_000_000, (0, 10)),
            (2_000_000_000, (0, 1)),
        ] {
            assert_eq!(
                Timebase::new(frequency, 42).unwrap().resolution_timespec(),
                expected
            );
        }
    }

    #[test]
    fn a_clock_without_a_frequency_is_refused() {
        assert_eq!(Timebase::new(0, 0), Err(ClockError::NoTimebase));
    }

    #[test]
    fn the_clock_starts_at_the_epoch() {
        let clock = Timebase::new(10_000_000, 1_000).expect("a usable clock");
        assert_eq!(clock.now(1_000).expect("the origin"), (0, 0));
        assert_eq!(
            clock.now_timespec_signed(1_000 + 1_234_567).expect("ns"),
            (0, 123_456_700)
        );
    }

    #[test]
    fn a_frequency_that_does_not_divide_the_ticks_gives_the_remainder() {
        // Two megahertz: two ticks are one microsecond.
        let clock = Timebase::new(2_000_000, 0).expect("a usable clock");
        assert_eq!(clock.now(1_000_000).expect("half a second"), (0, 500_000));
        assert_eq!(clock.now(2_000_000).expect("a second"), (1, 0));
        assert_eq!(
            clock.now(3_000_000).expect("a second and a half"),
            (1, 500_000)
        );
    }

    #[test]
    fn the_seconds_carry_into_the_next_minute_and_hour() {
        let clock = Timebase::new(1_000_000, 0).expect("a usable clock");
        assert_eq!(
            clock.now(59_999_999).expect("a second short"),
            (59, 999_999)
        );
        assert_eq!(clock.now(60_000_000).expect("a minute"), (60, 0));
        assert_eq!(
            clock.now(3_599_999_999).expect("an hour minus a tick"),
            (3599, 999999)
        );
        assert_eq!(clock.now(3_600_000_000).expect("an hour"), (3600, 0));
    }

    #[test]
    fn a_counter_that_went_backwards_is_reported() {
        let clock = Timebase::new(10_000_000, 100).expect("a usable clock");
        assert_eq!(
            clock.now(99),
            Err(ClockError::CounterWentBackwards),
            "a counter behind the origin must not be reported as a time"
        );
    }

    #[test]
    fn a_long_run_does_not_overflow() {
        // The largest possible elapsed time with the smallest possible
        // frequency: the seconds still fit into the reported value.
        let clock = Timebase::new(1, 0).expect("a usable clock");
        let (seconds, microseconds) = clock.now(u64::MAX).expect("the largest elapsed time");
        assert_eq!(seconds, u64::MAX);
        assert_eq!(microseconds, 0);
    }

    #[test]
    fn a_fast_counter_does_not_overflow_the_multiplication() {
        // The largest frequency with the largest remainder: the product of
        // the remainder and a million still fits into the wide integer.
        let clock = Timebase::new(u64::MAX, 0).expect("a usable clock");
        let (seconds, microseconds) = clock.now(u64::MAX - 1).expect("the largest remainder");
        assert_eq!(seconds, 0);
        assert_eq!(microseconds, 999_999);
    }

    #[test]
    fn a_time_that_does_not_fit_into_a_signed_value_is_refused() {
        // One tick per second: the largest counter value is a number of
        // seconds that no signed 64 bit value can hold.
        let clock = Timebase::new(1, 0).expect("a usable clock");
        assert_eq!(
            clock.now_signed(u64::MAX),
            Err(ClockError::Overflow),
            "a time that does not fit into a signed value must not be reported"
        );
        let clock = Timebase::new(1_000_000, 0).expect("a usable clock");
        let (seconds, microseconds) = clock.now_signed(1_000_000).expect("one second");
        assert_eq!(seconds, 1);
        assert_eq!(microseconds, 0);
    }

    #[test]
    fn a_duration_that_is_not_a_length_of_time_is_refused() {
        assert_eq!(
            Timespec::new(-1, 0),
            Err(SleepError::Invalid),
            "a negative number of seconds is not a duration"
        );
        assert_eq!(
            Timespec::new(0, -1),
            Err(SleepError::Invalid),
            "a negative number of nanoseconds is not a duration"
        );
        assert_eq!(
            Timespec::new(0, 1_000_000_000),
            Err(SleepError::Invalid),
            "a billion nanoseconds are a whole second, not a part of one"
        );
        assert_eq!(
            Timespec::new(1, 999_999_999),
            Ok(Timespec {
                seconds: 1,
                nanoseconds: 999_999_999
            })
        );
        assert_eq!(
            Timespec::new(0, 0),
            Ok(Timespec {
                seconds: 0,
                nanoseconds: 0
            }),
            "a duration of zero is a valid duration"
        );
    }

    #[test]
    fn a_duration_is_converted_into_ticks_and_rounded_up() {
        // Ten megahertz: ten thousand ticks are a millisecond.
        assert_eq!(
            ticks_for_duration(10_000_000, &Timespec::new(0, 0).expect("a zero duration"))
                .expect("a zero duration"),
            0
        );
        assert_eq!(
            ticks_for_duration(
                10_000_000,
                &Timespec::new(0, 1_000_000).expect("a millisecond")
            )
            .expect("a millisecond"),
            10_000
        );
        assert_eq!(
            ticks_for_duration(
                10_000_000,
                &Timespec::new(1, 500_000_000).expect("a second and a half")
            )
            .expect("a second and a half"),
            15_000_000
        );
        // A single nanosecond is shorter than one tick, but the wait must not
        // end before it is over, so it still takes one tick.
        assert_eq!(
            ticks_for_duration(10_000_000, &Timespec::new(0, 1).expect("a nanosecond"))
                .expect("a nanosecond"),
            1
        );
        // A frequency that does not divide the duration carries the rest
        // into the next tick.
        assert_eq!(
            ticks_for_duration(3_000_000, &Timespec::new(0, 1).expect("a nanosecond"))
                .expect("a nanosecond"),
            1
        );
    }

    #[test]
    fn a_duration_that_does_not_fit_into_the_counter_is_refused() {
        // The largest duration and the largest frequency do not fit into the
        // wide integer of the conversion.
        let duration = Timespec::new(i64::MAX, 999_999_999).expect("the largest duration");
        assert_eq!(
            ticks_for_duration(u64::MAX, &duration),
            Err(SleepError::Overflow)
        );
        // A counter without a frequency cannot measure a duration.
        assert_eq!(
            ticks_for_duration(0, &Timespec::new(1, 0).expect("a second")),
            Err(SleepError::NoTimebase)
        );
    }

    #[test]
    fn a_duration_that_was_not_built_through_the_constructor_is_refused() {
        // The fields of the duration are private, so a caller outside this
        // module cannot build such a duration. The check of the conversion is
        // still proven here, because it does not trust its input.
        let negative_seconds = Timespec {
            seconds: -1,
            nanoseconds: 0,
        };
        assert_eq!(
            ticks_for_duration(10_000_000, &negative_seconds),
            Err(SleepError::Invalid),
            "a negative number of seconds must not become a very large duration"
        );
        let too_many_nanoseconds = Timespec {
            seconds: 0,
            nanoseconds: 1_000_000_000,
        };
        assert_eq!(
            ticks_for_duration(10_000_000, &too_many_nanoseconds),
            Err(SleepError::Invalid),
            "a billion nanoseconds must not be read as a part of a second"
        );
    }

    #[test]
    fn loongarch_const_frequency_decodes_cpucfg_and_rejects_invalid() {
        assert_eq!(
            loongarch_const_frequency(100_000_000, 0x0001_0001),
            Some(100_000_000)
        );
        assert_eq!(
            loongarch_const_frequency(25_000_000, 0x0001_0004),
            Some(100_000_000)
        );
        assert_eq!(
            loongarch_const_frequency(u32::MAX, 0x0001_ffff),
            Some(u64::from(u32::MAX) * 0xffff)
        );
        assert_eq!(loongarch_const_frequency(0, 0x0001_0001), None);
        assert_eq!(loongarch_const_frequency(100_000_000, 0x0001_0000), None);
        assert_eq!(loongarch_const_frequency(100_000_000, 0x0000_0001), None);
        assert_eq!(loongarch_const_frequency(1, 0x0002_0001), None);
    }

    #[test]
    fn loongarch_oneshot_tcfg_aligns_clamps_and_enables() {
        assert_eq!(loongarch_oneshot_tcfg(0), 5);
        assert_eq!(loongarch_oneshot_tcfg(1), 5);
        assert_eq!(loongarch_oneshot_tcfg(4), 5);
        assert_eq!(loongarch_oneshot_tcfg(5), 9);
        assert_eq!(loongarch_oneshot_tcfg(0xffff_fffc), 0xffff_fffd);
        assert_eq!(loongarch_oneshot_tcfg(u64::MAX), 0xffff_fffd);
    }
}
