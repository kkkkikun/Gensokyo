//! Kernel event-notification file descriptions: `eventfd2`, `timerfd`, and `epoll`.
//!
//! All state is owned by bounded `Rc<RefCell<...>>` objects inside open file
//! descriptions (`file::Target`), so `dup`, `fork`, and `close` share and
//! reclaim them with zero leaks and no unsafe code.

use alloc::vec::Vec;

use crate::poll::{IN, OUT, RDNORM, WRNORM};

/// `eventfd2(2)` flags.
pub const EFD_SEMAPHORE: u32 = 1;
pub const EFD_NONBLOCK: u32 = 0x800;
pub const EFD_CLOEXEC: u32 = 0x80000;

/// `timerfd_create(2)` / `timerfd_settime(2)` flags.
pub const TFD_NONBLOCK: u32 = 0x800;
pub const TFD_CLOEXEC: u32 = 0x80000;
pub const TFD_TIMER_ABSTIME: u32 = 1;
pub const TFD_TIMER_CANCEL_ON_SET: u32 = 2;

/// `epoll_create1(2)` / `epoll_ctl(2)` constants.
pub const EPOLL_CLOEXEC: u32 = 0x80000;
pub const EPOLL_CTL_ADD: i32 = 1;
pub const EPOLL_CTL_DEL: i32 = 2;
pub const EPOLL_CTL_MOD: i32 = 3;

const MAX_EPOLL_ENTRIES: usize = 256;

/// `eventfd2(2)` counter state.
pub struct EventFd {
    counter: u64,
    semaphore: bool,
}

impl EventFd {
    pub fn new(initval: u32, semaphore: bool) -> Self {
        Self {
            counter: u64::from(initval),
            semaphore,
        }
    }

    pub fn try_read(&mut self) -> Option<u64> {
        if self.counter == 0 {
            return None;
        }
        if self.semaphore {
            self.counter -= 1;
            Some(1)
        } else {
            let val = self.counter;
            self.counter = 0;
            Some(val)
        }
    }

    /// Returns `Ok(true)` if written, `Ok(false)` if would block, `Err(-22)` on `u64::MAX`.
    pub fn try_write(&mut self, add: u64) -> Result<bool, i64> {
        if add == u64::MAX {
            return Err(-22);
        }
        let max = u64::MAX - 1;
        if add > max - self.counter {
            return Ok(false);
        }
        self.counter += add;
        Ok(true)
    }

    pub fn poll_events(&self) -> u16 {
        let mut ev = 0u16;
        if self.counter > 0 {
            ev |= IN | RDNORM;
        }
        if self.counter < u64::MAX - 1 {
            ev |= OUT | WRNORM;
        }
        ev
    }
}

/// `timerfd_create(2)` timer state backed by the monotonic/realtime clock ticks.
pub struct TimerFd {
    pub clockid: i32,
    deadline_ticks: Option<u64>,
    interval_ticks: u64,
}

impl TimerFd {
    pub fn new(clockid: i32) -> Self {
        Self {
            clockid,
            deadline_ticks: None,
            interval_ticks: 0,
        }
    }

    fn current_ticks(&self) -> Result<(u64, u64), i64> {
        let (freq, mono) = crate::arch::time::CLOCK
            .accounting_time()
            .map_err(|_| -5i64)?;
        Ok((mono, freq))
    }

    fn timespec_to_ticks(sec: i64, nsec: i64, freq: u64) -> Result<u64, i64> {
        if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
            return Err(-22);
        }
        let sec_ticks = (sec as u128) * (freq as u128);
        let nsec_ticks = ((nsec as u128) * (freq as u128)).div_ceil(1_000_000_000);
        let total = sec_ticks + nsec_ticks;
        u64::try_from(total).map_err(|_| -22)
    }

    fn ticks_to_timespec(ticks: u64, freq: u64) -> [u8; 16] {
        let mut out = [0u8; 16];
        if ticks == 0 || freq == 0 {
            return out;
        }
        let sec = (ticks / freq) as i64;
        let rem = ticks % freq;
        let nsec = ((u128::from(rem) * 1_000_000_000) / u128::from(freq)) as i64;
        out[0..8].copy_from_slice(&sec.to_le_bytes());
        out[8..16].copy_from_slice(&nsec.to_le_bytes());
        out
    }

    pub fn gettime(&self) -> Result<[u8; 32], i64> {
        let (now, freq) = self.current_ticks()?;
        let mut out = [0u8; 32];
        out[0..16].copy_from_slice(&Self::ticks_to_timespec(self.interval_ticks, freq));
        let rem = match self.deadline_ticks {
            Some(dl) if dl > now => dl - now,
            Some(_) => 1, // armed & expired but not yet read: non-zero remaining
            None => 0,
        };
        out[16..32].copy_from_slice(&Self::ticks_to_timespec(rem, freq));
        Ok(out)
    }

    pub fn settime(&mut self, flags: u32, raw: &[u8; 32]) -> Result<[u8; 32], i64> {
        if flags & !(TFD_TIMER_ABSTIME | TFD_TIMER_CANCEL_ON_SET) != 0 {
            return Err(-22);
        }
        let int_sec = i64::from_le_bytes(raw[0..8].try_into().unwrap());
        let int_nsec = i64::from_le_bytes(raw[8..16].try_into().unwrap());
        let val_sec = i64::from_le_bytes(raw[16..24].try_into().unwrap());
        let val_nsec = i64::from_le_bytes(raw[24..32].try_into().unwrap());
        let (now, freq) = self.current_ticks()?;
        let interval = Self::timespec_to_ticks(int_sec, int_nsec, freq)?;
        let value = Self::timespec_to_ticks(val_sec, val_nsec, freq)?;
        let old = self.gettime()?;
        if val_sec == 0 && val_nsec == 0 {
            self.deadline_ticks = None;
            self.interval_ticks = 0;
        } else {
            let deadline = if flags & TFD_TIMER_ABSTIME != 0 {
                let ts = gensokyo::time::Timespec::new(val_sec, val_nsec).map_err(|_| -22i64)?;
                crate::syscall::absolute_deadline(&ts, self.clockid == 0)?
            } else {
                now.saturating_add(value)
            };
            self.deadline_ticks = Some(deadline);
            self.interval_ticks = interval;
        }
        Ok(old)
    }

    pub fn try_read(&mut self) -> Result<Option<u64>, i64> {
        let Some(dl) = self.deadline_ticks else {
            return Ok(None);
        };
        let (now, _) = self.current_ticks()?;
        if now < dl {
            return Ok(None);
        }
        if self.interval_ticks == 0 {
            self.deadline_ticks = None;
            Ok(Some(1))
        } else {
            let elapsed = now - dl;
            let count = 1 + elapsed / self.interval_ticks;
            self.deadline_ticks =
                Some(dl.saturating_add(count.saturating_mul(self.interval_ticks)));
            Ok(Some(count))
        }
    }

    pub fn poll_events(&self) -> u16 {
        if let Some(dl) = self.deadline_ticks {
            if crate::arch::time::ticks() >= dl {
                return IN | RDNORM;
            }
        }
        0
    }

    pub fn deadline(&self) -> Option<u64> {
        self.deadline_ticks
    }
}

/// One registered descriptor inside an `epoll` instance.
#[derive(Clone, Copy)]
pub struct EpollEntry {
    pub fd: i32,
    pub events: u32,
    pub data: u64,
    pub last_edge: u32,
    pub oneshot_disabled: bool,
}

/// `epoll_create1(2)` instance state.
pub struct EpollInstance {
    entries: Vec<EpollEntry>,
}

impl EpollInstance {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn entries(&self) -> &[EpollEntry] {
        &self.entries
    }

    pub fn entries_mut(&mut self) -> &mut [EpollEntry] {
        &mut self.entries
    }

    pub fn ctl(&mut self, op: i32, fd: i32, events: u32, data: u64) -> Result<(), i64> {
        let pos = self.entries.iter().position(|e| e.fd == fd);
        match op {
            EPOLL_CTL_ADD => {
                if pos.is_some() {
                    return Err(-17); // EEXIST
                }
                if self.entries.len() >= MAX_EPOLL_ENTRIES {
                    return Err(-28); // ENOSPC
                }
                self.entries.try_reserve(1).map_err(|_| -12i64)?;
                self.entries.push(EpollEntry {
                    fd,
                    events,
                    data,
                    last_edge: 0,
                    oneshot_disabled: false,
                });
                Ok(())
            }
            EPOLL_CTL_DEL => {
                let idx = pos.ok_or(-2i64)?; // ENOENT
                self.entries.swap_remove(idx);
                Ok(())
            }
            EPOLL_CTL_MOD => {
                let idx = pos.ok_or(-2i64)?; // ENOENT
                self.entries[idx].events = events;
                self.entries[idx].data = data;
                self.entries[idx].last_edge = 0;
                self.entries[idx].oneshot_disabled = false;
                Ok(())
            }
            _ => Err(-22), // EINVAL
        }
    }
}
