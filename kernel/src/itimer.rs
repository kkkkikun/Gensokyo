//! Single-shot `ITIMER_REAL` in the `disk-suite` process family (`riscv64` and
//! `loongarch64`). This state owns a logical deadline only; the process family
//! multiplexes the hardware timer.

use crate::syscall::ThreadRequest;
use gensokyo::{
    mm::user::UserAddressSpace,
    time::{ticks_for_duration, Timespec},
};

#[derive(Default)]
pub struct RealTimer {
    deadline: Option<u64>,
}

impl RealTimer {
    pub const fn deadline(&self) -> Option<u64> {
        self.deadline
    }

    pub fn take_due(&mut self, now: u64) -> bool {
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            self.deadline = None;
            return true;
        }
        false
    }

    fn remaining(&self, now: u64, frequency: u64) -> [u8; 32] {
        let mut bytes = [0; 32];
        let ticks = self
            .deadline
            .map_or(0, |deadline| deadline.saturating_sub(now));
        let micros = (u128::from(ticks) * 1_000_000)
            .div_ceil(u128::from(frequency))
            .min(i64::MAX as u128 * 1_000_000 + 999_999);
        bytes[16..24].copy_from_slice(&((micros / 1_000_000) as i64).to_le_bytes());
        bytes[24..32].copy_from_slice(&((micros % 1_000_000) as i64).to_le_bytes());
        bytes
    }

    /// Raw Linux 64-bit itimerval: two signed (sec,usec) pairs, interval
    /// first. The inactive kernel root owns both this state and the user copy.
    pub fn dispatch(
        &mut self,
        request: ThreadRequest,
        user: &UserAddressSpace<'_, '_>,
    ) -> Result<(), i64> {
        let args = request.args;
        match args[0] as i32 {
            0 => {}
            1 | 2 => return Err(-95), // CPU timers have a different time domain.
            _ => return Err(-22),
        }
        let (frequency, _) = crate::arch::time::CLOCK
            .accounting_time()
            .map_err(|_| -95i64)?;
        let now = crate::arch::time::ticks();
        let old = self.remaining(now, frequency);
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
        let deadline = if value.total_nanoseconds() == 0 {
            None
        } else {
            if interval.total_nanoseconds() != 0 || !crate::arch::watchdog::can_schedule_alarm() {
                return Err(-95);
            }
            let ticks = ticks_for_duration(frequency, &value).map_err(|_| -75i64)?;
            Some(now.checked_add(ticks).ok_or(-75i64)?)
        };
        self.deadline = deadline;
        // Linux commits do_setitimer before copying out the optional old
        // value. Copy-in already finished, so aliasing new and old is safe.
        if args[2] != 0 {
            user.copy_to_user(args[2], &old).map_err(|_| -14i64)?;
        }
        Ok(())
    }
}
