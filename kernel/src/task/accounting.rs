//! Single-thread process CPU time in raw platform ticks. Quantize only at
//! ABI readout, so many sub-USER_HZ slices do not disappear. No wall/blocked
//! interval is added implicitly. One successful wait owns each child transfer.
pub const USER_HZ: u64 = 100;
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
}
impl Usage {
    pub fn waited(&mut self, child: Self) {
        self.children.add(child.own);
        self.children.add(child.children);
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
        };
        let mut parent = Usage {
            own: Cpu { user: 5, system: 6 },
            children: Cpu::default(),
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
