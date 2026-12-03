//! Single-shot `ITIMER_REAL` in the `disk-suite` process family (`riscv64` and
//! `loongarch64`). This state owns a logical deadline only; the process family
//! multiplexes the hardware timer.

use crate::syscall::ThreadRequest;
use gensokyo::{
    mm::user::UserAddressSpace,
    time::{ticks_for_duration, Timespec},
};

#[derive(Clone, Copy, Default)]
struct TimerSlot {
    deadline: Option<u64>,
    interval_ticks: u64,
}

#[derive(Default)]
pub struct RealTimer {
    slots: [TimerSlot; 3],
}

impl RealTimer {
    pub const fn deadline(&self) -> Option<u64> {
        self.slots[0].deadline
    }

    pub fn take_due(&mut self, now: u64) -> bool {
        if self.slots[0]
            .deadline
            .is_some_and(|deadline| now >= deadline)
        {
            if self.slots[0].interval_ticks != 0 {
                self.slots[0].deadline = now.checked_add(self.slots[0].interval_ticks);
            } else {
                self.slots[0].deadline = None;
            }
            return true;
        }
        false
    }

    fn format_slot(slot: TimerSlot, now: u64, frequency: u64) -> [u8; 32] {
        let mut bytes = [0; 32];
        let to_pair = |ticks: u64| -> (i64, i64) {
            let micros = (u128::from(ticks) * 1_000_000)
                .div_ceil(u128::from(frequency))
                .min(i64::MAX as u128 * 1_000_000 + 999_999);
            ((micros / 1_000_000) as i64, (micros % 1_000_000) as i64)
        };
        let (isec, iusec) = to_pair(slot.interval_ticks);
        bytes[0..8].copy_from_slice(&isec.to_le_bytes());
        bytes[8..16].copy_from_slice(&iusec.to_le_bytes());
        let ticks = slot
            .deadline
            .map_or(0, |deadline| deadline.saturating_sub(now));
        let (vsec, vusec) = to_pair(ticks);
        bytes[16..24].copy_from_slice(&vsec.to_le_bytes());
        bytes[24..32].copy_from_slice(&vusec.to_le_bytes());
        bytes
    }

    /// Raw Linux 64-bit itimerval: two signed (sec,usec) pairs, interval
    /// first. The inactive kernel root owns both this state and the user copy.
    pub fn dispatch(
        &mut self,
        request: ThreadRequest,
        user: &mut UserAddressSpace<'_, '_>,
    ) -> Result<(), i64> {
        let args = request.args;
        let which = match args[0] as i32 {
            0 => 0usize,
            1 => 1usize,
            2 => 2usize,
            _ => return Err(-22),
        };
        let (frequency, _) = crate::arch::time::CLOCK
            .accounting_time()
            .map_err(|_| -95i64)?;
        let now = crate::arch::time::ticks();
        let old = Self::format_slot(self.slots[which], now, frequency);
        if request.number == 102 {
            return user.copy_to_user(args[1], &old).map_err(|_| -14);
        }
        let mut input = [0; 32];
        if args[1] != 0 {
            user.copy_from_user(args[1], &mut input)
                .map_err(|_| -14i64)?;
        }
        let duration_at = |offset| {
            let sec = i64::from_le_bytes(input[offset..offset + 8].try_into().unwrap());
            let usec = i64::from_le_bytes(input[offset + 8..offset + 16].try_into().unwrap());
            if !(0..1_000_000).contains(&usec) {
                return Err(-22);
            }
            Timespec::new(sec, usec * 1_000).map_err(|_| -22)
        };
        let interval = duration_at(0)?;
        let value = duration_at(16)?;
        let (deadline, interval_ticks) = if value.total_nanoseconds() == 0 {
            (None, 0)
        } else {
            if which == 0 && !crate::arch::watchdog::can_schedule_alarm() {
                return Err(-95);
            }
            let ticks = ticks_for_duration(frequency, &value).map_err(|_| -75i64)?;
            let iticks = if interval.total_nanoseconds() == 0 {
                0
            } else {
                ticks_for_duration(frequency, &interval).map_err(|_| -75i64)?
            };
            (Some(now.checked_add(ticks).ok_or(-75i64)?), iticks)
        };
        self.slots[which] = TimerSlot {
            deadline,
            interval_ticks,
        };
        // Linux commits do_setitimer before copying out the optional old
        // value. Copy-in already finished, so aliasing new and old is safe.
        if args[2] != 0 {
            user.copy_to_user(args[2], &old).map_err(|_| -14i64)?;
        }
        Ok(())
    }
}
