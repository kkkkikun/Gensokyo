//! Single-thread process CPU time in raw platform ticks. Quantize only at
//! ABI readout, so many sub-USER_HZ slices do not disappear. No wall/blocked
//! interval is added implicitly. One successful wait owns each child transfer.
pub const USER_HZ: u64 = 100;
/// Linux LP64 rusage: two 16-byte timevals and fourteen signed longs.
pub const RUSAGE_SIZE: usize = 144;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cpu {
    pub user: u64,
    pub system: u64,
}
impl Cpu {
    pub fn add(&mut self, other: Self) {
        self.user = self.user.saturating_add(other.user);
        self.system = self.system.saturating_add(other.system);
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub own: Cpu,
    pub children: Cpu,
    peak_pages: usize,
    waited_peak_pages: usize,
}
impl Usage {
    pub fn observe_resident_peak(&mut self, pages: usize) {
        self.peak_pages = self.peak_pages.max(pages);
    }

    fn family_peak_pages(self) -> usize {
        self.peak_pages.max(self.waited_peak_pages)
    }

    pub fn waited(&mut self, child: Self) {
        self.children.add(child.own);
        self.children.add(child.children);
        self.waited_peak_pages = self.waited_peak_pages.max(child.family_peak_pages());
    }

    /// RUSAGE_BOTH for a reaped child, including already waited descendants.
    /// CPU time and RSS high-water are measured, other counters currently zero.
    pub fn wait4_rusage(self, frequency: u64) -> Result<[u8; RUSAGE_SIZE], i64> {
        let mut combined = self.own;
        combined.add(self.children);
        Self::rusage_bytes(combined, self.family_peak_pages(), frequency)
    }

    /// Snapshot the current single-thread task or its already reaped tree.
    /// The caller supplies the active CPU interval and current image peak,
    /// neither of which has necessarily been folded into the stored ledger.
    pub fn getrusage(
        self,
        who: i32,
        live: Cpu,
        current_peak_pages: usize,
        frequency: u64,
    ) -> Result<[u8; RUSAGE_SIZE], i64> {
        match who {
            -1 => Self::rusage_bytes(self.children, self.waited_peak_pages, frequency),
            0 | 1 => {
                let mut own = self.own;
                own.add(live);
                Self::rusage_bytes(own, self.peak_pages.max(current_peak_pages), frequency)
            }
            _ => Err(-22),
        }
    }

    fn rusage_bytes(cpu: Cpu, peak_pages: usize, frequency: u64) -> Result<[u8; RUSAGE_SIZE], i64> {
        if frequency == 0 {
            return Err(-5);
        }
        let mut out = [0; RUSAGE_SIZE];
        for (index, ticks) in [cpu.user, cpu.system].into_iter().enumerate() {
            let seconds = i64::try_from(ticks / frequency).map_err(|_| -75i64)?;
            let micros = (u128::from(ticks % frequency) * 1_000_000 / u128::from(frequency)) as i64;
            let offset = index * 16;
            out[offset..offset + 8].copy_from_slice(&seconds.to_le_bytes());
            out[offset + 8..offset + 16].copy_from_slice(&micros.to_le_bytes());
        }
        let resident_kib =
            i64::try_from(peak_pages as u128 * (crate::mm::paging::PAGE_SIZE / 1024) as u128)
                .map_err(|_| -75i64)?;
        out[32..40].copy_from_slice(&resident_kib.to_le_bytes());
        Ok(out)
    }
    pub fn tms(self, live: Cpu, frequency: u64) -> Result<[u8; 32], i64> {
        let mut own = self.own;
        own.add(live);
        let mut out = [0; 32];
        for (i, v) in [
            own.user,
            own.system,
            self.children.user,
            self.children.system,
        ]
        .into_iter()
        .enumerate()
        {
            out[i * 8..i * 8 + 8].copy_from_slice(&abi_ticks(v, frequency)?.to_le_bytes());
        }
        Ok(out)
    }
}
pub fn abi_ticks(raw: u64, frequency: u64) -> Result<i64, i64> {
    if frequency == 0 {
        return Err(-5);
    }
    i64::try_from(u128::from(raw) * u128::from(USER_HZ) / u128::from(frequency)).map_err(|_| -75)
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Off,
    User,
    Kernel,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Session {
    pub phase: Phase,
    pub stamp: u64,
    pub used: Cpu,
}
impl Session {
    pub fn transition(&mut self, next: Phase, now: u64) {
        let elapsed = now.saturating_sub(self.stamp);
        match self.phase {
            Phase::User => self.used.user = self.used.user.saturating_add(elapsed),
            Phase::Kernel => self.used.system = self.used.system.saturating_add(elapsed),
            Phase::Off => {}
        }
        self.phase = next;
        self.stamp = self.stamp.max(now);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switches_separate_user_kernel_and_do_not_charge_off_gaps() {
        let mut s = Session::default();
        s.transition(Phase::Kernel, 1000);
        s.transition(Phase::User, 1003);
        s.transition(Phase::Kernel, 1033);
        s.transition(Phase::User, 1043);
        s.transition(Phase::Kernel, 1053);
        s.transition(Phase::Off, 1055);
        assert_eq!(
            s.used,
            Cpu {
                user: 40,
                system: 15
            }
        );
        s.transition(Phase::Kernel, 99999);
        s.transition(Phase::Off, 100000);
        assert_eq!(
            s.used,
            Cpu {
                user: 40,
                system: 16
            }
        );
        s.transition(Phase::User, 100001);
        s.transition(Phase::Kernel, 10);
        s.transition(Phase::Off, 100002);
        assert_eq!(
            s.used,
            Cpu {
                user: 40,
                system: 17
            }
        );
    }
    #[test]
    fn children_transfer_only_when_waited_and_include_waited_descendants() {
        let child = Usage {
            own: Cpu {
                user: 10,
                system: 20,
            },
            children: Cpu {
                user: 30,
                system: 40,
            },
            ..Usage::default()
        };
        let mut parent = Usage {
            own: Cpu { user: 5, system: 6 },
            children: Cpu::default(),
            ..Usage::default()
        };
        let before = parent;
        assert_eq!(before.children, Cpu::default());
        parent.waited(child);
        assert_eq!(
            parent.children,
            Cpu {
                user: 40,
                system: 60
            }
        );
        assert_eq!(parent.own, before.own);
        let fork_child = Usage::default();
        assert_eq!(fork_child.own, Cpu::default());
    }

    #[test]
    fn wait4_encodes_raw_timevals_and_maxes_waited_rss() {
        let mut grandchild = Usage::default();
        grandchild.own.user = 7;
        grandchild.observe_resident_peak(42);
        let mut child = Usage::default();
        child.own = Cpu {
            user: 16,
            system: 4,
        };
        child.observe_resident_peak(12);
        child.waited(grandchild);
        let bytes = child.wait4_rusage(10).unwrap();
        let word = |offset| i64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap());
        assert_eq!(
            [word(0), word(8), word(16), word(24)],
            [2, 300_000, 0, 400_000]
        );
        assert_eq!(word(32), 168);
        assert!(bytes[40..].iter().all(|&byte| byte == 0));
        assert_eq!(child.wait4_rusage(0), Err(-5));
    }
    #[test]
    fn getrusage_keeps_live_self_and_waited_children_separate() {
        let stored = Usage {
            own: Cpu {
                user: 11,
                system: 2,
            },
            children: Cpu {
                user: 90,
                system: 70,
            },
            peak_pages: 12,
            waited_peak_pages: 42,
        };
        let live = Cpu { user: 2, system: 1 };
        let fields = |bytes: [u8; RUSAGE_SIZE]| {
            core::array::from_fn::<_, 5, _>(|i| {
                i64::from_le_bytes(bytes[i * 8..(i + 1) * 8].try_into().unwrap())
            })
        };
        let own = stored.getrusage(0, live, 19, 10).unwrap();
        assert_eq!(fields(own), [1, 300_000, 0, 300_000, 76]);
        assert_eq!(stored.getrusage(1, live, 19, 10), Ok(own));
        assert_eq!(
            fields(stored.getrusage(-1, live, 19, 10).unwrap()),
            [9, 0, 7, 0, 168]
        );
        assert_eq!(stored.getrusage(-2, live, 19, 10), Err(-22));
        assert!(own[40..].iter().all(|&b| b == 0));
    }

    #[test]
    fn raw_subticks_accumulate_and_signed_abi_overflow_is_checked() {
        let mut u = Usage::default();
        for _ in 0..100 {
            u.own.add(Cpu { user: 1, system: 1 });
        }
        let b = u
            .tms(
                Cpu {
                    user: 50,
                    system: 0,
                },
                10000,
            )
            .unwrap();
        assert_eq!(i64::from_le_bytes(b[..8].try_into().unwrap()), 1);
        assert_eq!(i64::from_le_bytes(b[8..16].try_into().unwrap()), 1);
        assert_eq!(abi_ticks(1, 0), Err(-5));
        assert_eq!(abi_ticks(u64::MAX, 1), Err(-75));
        assert_eq!(abi_ticks(9999, 10000), Ok(99));
    }
}
