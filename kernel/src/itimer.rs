//! One-shot and periodic `ITIMER_REAL` in the `disk-suite` process family (`riscv64` and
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

const MAX_POSIX_TIMERS: usize = 32;
const SIGEV_SIGNAL: i32 = 0;
const SIGEV_NONE: i32 = 1;
const SIGEV_THREAD_ID: i32 = 4;
const TIMER_ABSTIME: i32 = 1;

#[derive(Clone, Copy)]
struct PosixTimer {
    clock_id: i32,
    notify: i32,
    signo: u8,
    target_tid: i32,
    deadline: Option<u64>,
    interval_ticks: u64,
    overrun: i32,
}

/// Per-process POSIX interval timers (`timer_create`..`timer_delete`).
/// Lazily boxed on first `timer_create` so processes without POSIX timers pay
/// only a single pointer in `Process`. Cleared on `execve` and not inherited
/// across `fork` per POSIX.1-2017.
#[derive(Default)]
pub struct PosixTimers {
    slots: Option<alloc::boxed::Box<[Option<PosixTimer>; MAX_POSIX_TIMERS]>>,
}

impl PosixTimers {
    pub fn clear(&mut self) {
        self.slots = None;
    }

    pub fn next_deadline(&self) -> Option<u64> {
        self.slots
            .as_deref()?
            .iter()
            .flatten()
            .filter_map(|t| t.deadline)
            .min()
    }

    /// Consume one due POSIX timer and return `(signo, target_tid)` if a
    /// signal should be queued (`target_tid == 0` means process-wide).
    pub fn take_due(&mut self, now: u64) -> Option<(u8, i32)> {
        let slots = self.slots.as_deref_mut()?;
        for slot in slots.iter_mut().flatten() {
            let Some(deadline) = slot.deadline else {
                continue;
            };
            if now < deadline {
                continue;
            }
            if slot.interval_ticks != 0 {
                let elapsed = now.saturating_sub(deadline);
                let extra = elapsed / slot.interval_ticks;
                slot.overrun = extra.min(i32::MAX as u64) as i32;
                let step = (extra + 1).saturating_mul(slot.interval_ticks);
                slot.deadline = deadline.checked_add(step);
            } else {
                slot.overrun = 0;
                slot.deadline = None;
            }
            if slot.notify == SIGEV_NONE || slot.signo == 0 {
                continue;
            }
            return Some((slot.signo, slot.target_tid));
        }
        None
    }

    fn format_itimerspec(timer: &PosixTimer, now: u64, frequency: u64) -> [u8; 32] {
        let mut bytes = [0u8; 32];
        let to_ts = |ticks: u64| -> (i64, i64) {
            let nanos = (u128::from(ticks) * 1_000_000_000)
                .div_ceil(u128::from(frequency))
                .min(i64::MAX as u128 * 1_000_000_000 + 999_999_999);
            (
                (nanos / 1_000_000_000) as i64,
                (nanos % 1_000_000_000) as i64,
            )
        };
        let (isec, insec) = to_ts(timer.interval_ticks);
        bytes[0..8].copy_from_slice(&isec.to_le_bytes());
        bytes[8..16].copy_from_slice(&insec.to_le_bytes());
        let rem = timer.deadline.map_or(0, |d| d.saturating_sub(now));
        let (vsec, vnsec) = to_ts(rem);
        bytes[16..24].copy_from_slice(&vsec.to_le_bytes());
        bytes[24..32].copy_from_slice(&vnsec.to_le_bytes());
        bytes
    }

    pub fn create(
        &mut self,
        clock_id: i32,
        sevp: usize,
        timerid_ptr: usize,
        user: &mut UserAddressSpace<'_, '_>,
    ) -> Result<(), i64> {
        if !matches!(clock_id, 0 | 1 | 2 | 3 | 7 | 8 | 9) {
            return Err(-22);
        }
        if timerid_ptr == 0 {
            return Err(-14);
        }
        let (notify, signo, target_tid) = if sevp == 0 {
            (SIGEV_SIGNAL, gensokyo::task::signal::SIGALRM, 0)
        } else {
            // Linux LP64 struct sigevent: sival (8), sigev_signo (4), sigev_notify (4), _tid (4)
            let mut raw = [0u8; 24];
            user.copy_from_user(sevp, &mut raw).map_err(|_| -14i64)?;
            let sig = i32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
            let notify = i32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
            let tid = i32::from_le_bytes([raw[16], raw[17], raw[18], raw[19]]);
            match notify {
                SIGEV_NONE => (SIGEV_NONE, 0, 0),
                SIGEV_SIGNAL => {
                    if !(1..=64).contains(&sig) {
                        return Err(-22);
                    }
                    (SIGEV_SIGNAL, sig as u8, 0)
                }
                SIGEV_THREAD_ID => {
                    if !(1..=64).contains(&sig) || tid <= 0 {
                        return Err(-22);
                    }
                    (SIGEV_THREAD_ID, sig as u8, tid)
                }
                _ => return Err(-22),
            }
        };
        if self.slots.is_none() {
            let boxed = alloc::boxed::Box::try_new([None; MAX_POSIX_TIMERS]).map_err(|_| -12i64)?;
            self.slots = Some(boxed);
        }
        let slots = self.slots.as_deref_mut().expect("allocated timer slots");
        let slot_idx = slots.iter().position(|s| s.is_none()).ok_or(-11i64)?;
        let id = slot_idx as i32;
        user.copy_to_user(timerid_ptr, &id.to_le_bytes())
            .map_err(|_| -14i64)?;
        slots[slot_idx] = Some(PosixTimer {
            clock_id,
            notify,
            signo,
            target_tid,
            deadline: None,
            interval_ticks: 0,
            overrun: 0,
        });
        Ok(())
    }

    pub fn settime(
        &mut self,
        timerid: i32,
        flags: i32,
        new_ptr: usize,
        old_ptr: usize,
        user: &mut UserAddressSpace<'_, '_>,
    ) -> Result<(), i64> {
        if flags & !TIMER_ABSTIME != 0 {
            return Err(-22);
        }
        let slot_idx = usize::try_from(timerid).map_err(|_| -22i64)?;
        let timer = self
            .slots
            .as_deref_mut()
            .and_then(|s| s.get_mut(slot_idx))
            .and_then(|s| s.as_mut())
            .ok_or(-22i64)?;
        if new_ptr == 0 {
            return Err(-22);
        }
        let mut raw = [0u8; 32];
        user.copy_from_user(new_ptr, &mut raw).map_err(|_| -14i64)?;
        let isec = i64::from_le_bytes(raw[0..8].try_into().unwrap());
        let insec = i64::from_le_bytes(raw[8..16].try_into().unwrap());
        let vsec = i64::from_le_bytes(raw[16..24].try_into().unwrap());
        let vnsec = i64::from_le_bytes(raw[24..32].try_into().unwrap());
        let interval = Timespec::new(isec, insec).map_err(|_| -22i64)?;
        let value = Timespec::new(vsec, vnsec).map_err(|_| -22i64)?;
        let clock = crate::arch::time::CLOCK.timebase().map_err(|_| -95i64)?;
        let frequency = clock.frequency();
        let now = crate::arch::time::ticks();
        let old = Self::format_itimerspec(timer, now, frequency);
        if value.total_nanoseconds() == 0 {
            timer.deadline = None;
            timer.interval_ticks = 0;
            timer.overrun = 0;
        } else {
            let interval_ticks = if interval.total_nanoseconds() == 0 {
                0
            } else {
                ticks_for_duration(frequency, &interval)
                    .map_err(|_| -22i64)?
                    .max(1)
            };
            let deadline = if flags & TIMER_ABSTIME != 0 {
                if matches!(timer.clock_id, 0 | 8) {
                    crate::wall_clock::absolute_deadline(clock, &value).map_err(|_| -22i64)?
                } else {
                    clock.absolute_deadline(&value).map_err(|_| -22i64)?
                }
            } else {
                let delta = ticks_for_duration(frequency, &value)
                    .map_err(|_| -22i64)?
                    .max(1);
                now.checked_add(delta).ok_or(-22i64)?
            };
            timer.deadline = Some(deadline);
            timer.interval_ticks = interval_ticks;
            timer.overrun = 0;
        }
        if old_ptr != 0 {
            user.copy_to_user(old_ptr, &old).map_err(|_| -14i64)?;
        }
        Ok(())
    }

    pub fn gettime(
        &self,
        timerid: i32,
        curr_ptr: usize,
        user: &mut UserAddressSpace<'_, '_>,
    ) -> Result<(), i64> {
        let slot_idx = usize::try_from(timerid).map_err(|_| -22i64)?;
        let timer = self
            .slots
            .as_deref()
            .and_then(|s| s.get(slot_idx))
            .and_then(|s| s.as_ref())
            .ok_or(-22i64)?;
        if curr_ptr == 0 {
            return Err(-14);
        }
        let clock = crate::arch::time::CLOCK.timebase().map_err(|_| -95i64)?;
        let now = crate::arch::time::ticks();
        let cur = Self::format_itimerspec(timer, now, clock.frequency());
        user.copy_to_user(curr_ptr, &cur).map_err(|_| -14i64)?;
        Ok(())
    }

    pub fn getoverrun(&self, timerid: i32) -> Result<i64, i64> {
        let slot_idx = usize::try_from(timerid).map_err(|_| -22i64)?;
        let timer = self
            .slots
            .as_deref()
            .and_then(|s| s.get(slot_idx))
            .and_then(|s| s.as_ref())
            .ok_or(-22i64)?;
        Ok(i64::from(timer.overrun))
    }

    pub fn delete(&mut self, timerid: i32) -> Result<(), i64> {
        let slot_idx = usize::try_from(timerid).map_err(|_| -22i64)?;
        let slot = self
            .slots
            .as_deref_mut()
            .and_then(|s| s.get_mut(slot_idx))
            .ok_or(-22i64)?;
        if slot.is_none() {
            return Err(-22);
        }
        *slot = None;
        Ok(())
    }
}
