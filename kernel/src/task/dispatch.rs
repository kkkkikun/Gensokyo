//! Pure selection and accounting policy. A slot is only a choice within
//! the owner's current scan, never a claim on a runnable thread.

/// Both inputs are below the nonzero live slot bound, so one subtraction
/// suffices. This avoids a variable division for each slot in the full scan.
#[inline(always)]
pub fn circular_slot(start: usize, offset: usize, bound: usize) -> usize {
    debug_assert!(start < bound && offset < bound && bound <= usize::MAX / 2);
    let slot = start + offset;
    if slot >= bound {
        slot - bound
    } else {
        slot
    }
}

/// Prefer real-time workers over their helpers, then other runnable tasks.
/// The scan visits slots starting at the round-robin cursor. A strict
/// comparison in `consider` preserves the first candidate on ties.
#[inline(always)]
pub fn priority(rt: i32, helper: bool, started: bool, startup_turns: usize) -> i32 {
    if rt > 0 {
        rt + 1
    } else if helper || (!started && startup_turns < 4) {
        1
    } else {
        0
    }
}

/// Result of one circular scan, including a file wakeup selected without
/// scanning. A direct wakeup has no competing background candidate.
pub struct Choice {
    pub index: Option<usize>,
    pub priority: i32,
}

impl Choice {
    #[inline(always)]
    pub fn new(woken: Option<usize>) -> Self {
        Self {
            index: woken,
            priority: i32::MIN,
        }
    }

    #[inline(always)]
    pub fn consider(&mut self, slot: usize, priority: i32, runnable: bool) {
        if runnable && priority > self.priority {
            self.priority = priority;
            self.index = Some(slot);
        }
    }
}

/// Consecutive calls allowed before rotating, and cost of a heavy syscall.
/// For three to eight contenders heavier operations get 64 calls per turn.
#[inline(always)]
pub fn quantum(ready: usize, rt: bool, waiters: bool) -> (usize, usize) {
    match ready {
        9.. => (16, 1),
        3..=8 if rt => (896, 14),
        3..=8 => (3072, 48),
        2 => (896, 1),
        _ if waiters => (2048, 1),
        _ => (4096, 1),
    }
}

/// Keep an unexpired preemption deadline unless another worker would
/// inherit less than half a slice. No hardware alarm is needed for a
/// sole runnable thread (other timer classes remain independently armed).
#[inline(always)]
pub fn slice(
    ready: usize,
    index: usize,
    now: u64,
    quantum: Option<u64>,
    deadline: Option<u64>,
    last: Option<usize>,
) -> (Option<u64>, Option<usize>) {
    if ready <= 1 {
        (None, None)
    } else if deadline.is_none_or(|d| {
        now >= d || (last != Some(index) && d.saturating_sub(now) < quantum.map_or(0, |q| q / 2))
    }) {
        (quantum.map(|q| now.saturating_add(q)), Some(index))
    } else {
        (deadline, last)
    }
}

/// Which state must be retired before the next selection? Only immediate
/// self-resume can retain the current identity and open CPU interval.
#[inline(always)]
pub fn retire(index: usize, next: Option<usize>, retained: bool, active: bool) -> (bool, bool) {
    let leaving = next != Some(index);
    (leaving && retained, leaving && active)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circular_scan_matches_modulo_and_returns_to_the_start() {
        for bound in (1..=64).chain([127, 256, 400, 512]) {
            for start in 0..bound {
                for offset in 0..bound {
                    assert_eq!(
                        circular_slot(start, offset, bound),
                        (start + offset) % bound
                    );
                }
            }
        }
    }

    #[test]
    fn scan_keeps_first_equal_priority_and_rejects_stopped_processes() {
        let mut choice = Choice::new(None);
        choice.consider(4, 100, false);
        assert_eq!(choice.index, None);
        for slot in [5, 6, 0, 1] {
            choice.consider(slot, 0, true);
        }
        assert_eq!(choice.index, Some(5));
        choice.consider(2, priority(0, true, true, 4), true);
        choice.consider(3, priority(1, false, true, 4), true);
        assert_eq!(choice.index, Some(3));
        let direct = Choice::new(Some(0));
        assert_eq!((direct.index, direct.priority), (Some(0), i32::MIN));
    }

    #[test]
    fn startup_boost_ends_after_four_turns_below_realtime() {
        assert_eq!(priority(0, false, false, 3), 1);
        assert_eq!(priority(0, false, false, 4), 0);
        assert_eq!(priority(0, false, true, 0), 0);
        assert_eq!(priority(0, true, true, 4), 1);
        assert_eq!(priority(1, true, false, 0), 2);
    }

    #[test]
    fn quantum_preserves_fairness_at_all_thresholds() {
        for n in 0..=400 {
            for rt in [false, true] {
                for waits in [false, true] {
                    let (limit, cost) = quantum(n, rt, waits);
                    if (3..=8).contains(&n) {
                        assert_eq!(limit / cost, 64);
                        assert_eq!(cost, if rt { 14 } else { 48 });
                    } else {
                        let expected = if n > 8 {
                            16
                        } else if n == 2 {
                            896
                        } else if waits {
                            2048
                        } else {
                            4096
                        };
                        assert_eq!((limit, cost), (expected, 1));
                    }
                }
            }
        }
    }

    #[test]
    fn slice_handles_expiry_half_quantum_and_timer_overflow() {
        let next = |now, idx| slice(2, idx, now, Some(10), Some(20), Some(1));
        assert_eq!(next(15, 2), (Some(20), Some(1)));
        assert_eq!(next(16, 2), (Some(26), Some(2)));
        assert_eq!(next(19, 1), (Some(20), Some(1)));
        assert_eq!(next(20, 1), (Some(30), Some(1)));
        assert_eq!(next(u64::MAX - 1, 2), (Some(u64::MAX), Some(2)));
        assert_eq!(slice(1, 0, 1, Some(10), Some(5), Some(0)), (None, None));
        assert_eq!(slice(2, 0, 1, None, None, None), (None, Some(0)));
    }

    #[test]
    fn retire_closes_only_outstanding_state_on_deschedule() {
        for active in [false, true] {
            for retained in [false, true] {
                assert_eq!(retire(0, Some(0), retained, active), (false, false));
                for next in [None, Some(1)] {
                    assert_eq!(retire(0, next, retained, active), (retained, active));
                }
            }
        }
    }
}
