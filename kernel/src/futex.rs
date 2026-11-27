//! Bounded Linux futex decoding and shared/private waiter keys.
//!
//! Supports plain wait, wake, bitset wait/wake, and requeue. Compare
//! requeue, PI, and wake-op remain unsupported.

use crate::mm::PhysAddr;
use crate::task::ProcessId;

/// Wait on `uaddr` until woken or relative timeout expires (`<linux/futex.h>`).
pub const FUTEX_WAIT: i32 = 0;
/// Wake up to `val` waiters queued on `uaddr` (`<linux/futex.h>`).
pub const FUTEX_WAKE: i32 = 1;
/// Wake up to `val` waiters, then move up to `val2` to a second key.
pub const FUTEX_REQUEUE: i32 = 3;
/// Wait on `uaddr` with bitmask and optional absolute timeout (`<linux/futex.h>`).
pub const FUTEX_WAIT_BITSET: i32 = 9;
/// Wake up to `val` waiters matching `val3` bitmask (`<linux/futex.h>`).
pub const FUTEX_WAKE_BITSET: i32 = 10;
/// Scope futex identity to the caller's private address space (`<linux/futex.h>`).
pub const FUTEX_PRIVATE_FLAG: i32 = 128;
/// Select `CLOCK_REALTIME` for bitset absolute wait timeouts (`<linux/futex.h>`).
pub const FUTEX_CLOCK_REALTIME: i32 = 256;

/// Address-space identity or a leased canonical physical word.
///
/// Without the private flag, private-backed mappings still use the address
/// space and VA, in a namespace distinct from explicit private operations.
/// Truly shared mappings identify the same leased physical word across mms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Shared(PhysAddr),
    Private {
        pid: ProcessId,
        incarnation: usize,
        image: usize,
        address: usize,
        private_flag: bool,
    },
}

/// Meaning of the optional futex wait timespec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitTimeout {
    Relative,
    Monotonic,
    Realtime,
}

/// Validated futex wait or wake command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Wait {
        private: bool,
        bitset: u32,
        timeout: WaitTimeout,
    },
    Wake {
        private: bool,
        count: usize,
        bitset: u32,
    },
    Requeue {
        private: bool,
        wake_count: usize,
        move_count: usize,
    },
}

/// Decode `futex(2)` operation bits and count/bitset preconditions.
///
/// Matches Linux v6.12 `do_futex`: `FUTEX_CLOCK_REALTIME` is only accepted on
/// `FUTEX_WAIT_BITSET` (otherwise `-ENOSYS`), zero bitsets fail `-EINVAL`, and
/// negative `FUTEX_WAKE` counts wake zero waiters cleanly (`Ok(Wake { count: 0 })`).
pub fn decode(op: i32, nr_wake: i32, val2: i32, val3: u32) -> Result<Command, i64> {
    let private = (op & FUTEX_PRIVATE_FLAG) != 0;
    let clock_realtime = (op & FUTEX_CLOCK_REALTIME) != 0;
    let cmd = op & !(FUTEX_PRIVATE_FLAG | FUTEX_CLOCK_REALTIME);
    match cmd {
        FUTEX_WAIT => {
            if clock_realtime {
                return Err(-38);
            }
            Ok(Command::Wait {
                private,
                bitset: u32::MAX,
                timeout: WaitTimeout::Relative,
            })
        }
        FUTEX_WAIT_BITSET => {
            if val3 == 0 {
                return Err(-22);
            }
            Ok(Command::Wait {
                private,
                bitset: val3,
                timeout: if clock_realtime {
                    WaitTimeout::Realtime
                } else {
                    WaitTimeout::Monotonic
                },
            })
        }
        FUTEX_WAKE => {
            if clock_realtime {
                return Err(-38);
            }
            Ok(Command::Wake {
                private,
                count: nr_wake.max(0) as usize,
                bitset: u32::MAX,
            })
        }
        FUTEX_REQUEUE => {
            if clock_realtime {
                return Err(-38);
            }
            if nr_wake < 0 || val2 < 0 {
                return Err(-22);
            }
            Ok(Command::Requeue {
                private,
                wake_count: nr_wake as usize,
                move_count: val2 as usize,
            })
        }
        FUTEX_WAKE_BITSET => {
            if clock_realtime {
                return Err(-38);
            }
            if val3 == 0 {
                return Err(-22);
            }
            Ok(Command::Wake {
                private,
                count: nr_wake.max(0) as usize,
                bitset: val3,
            })
        }
        _ => Err(-38),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_enforces_linux_clock_bitset_and_wake_count_rules() {
        assert_eq!(
            decode(FUTEX_WAIT, 0, 0, 0),
            Ok(Command::Wait {
                private: false,
                bitset: u32::MAX,
                timeout: WaitTimeout::Relative,
            })
        );
        assert_eq!(
            decode(FUTEX_WAIT | FUTEX_PRIVATE_FLAG, 0, 0, 0),
            Ok(Command::Wait {
                private: true,
                bitset: u32::MAX,
                timeout: WaitTimeout::Relative,
            })
        );
        assert_eq!(decode(FUTEX_WAIT | FUTEX_CLOCK_REALTIME, 0, 0, 0), Err(-38));
        assert_eq!(decode(FUTEX_WAKE | FUTEX_CLOCK_REALTIME, 1, 0, 0), Err(-38));
        assert_eq!(
            decode(FUTEX_WAIT_BITSET | FUTEX_CLOCK_REALTIME, 0, 0, 0x2),
            Ok(Command::Wait {
                private: false,
                bitset: 0x2,
                timeout: WaitTimeout::Realtime,
            })
        );
        assert_eq!(
            decode(FUTEX_WAIT_BITSET, 0, 0, 0x2),
            Ok(Command::Wait {
                private: false,
                bitset: 0x2,
                timeout: WaitTimeout::Monotonic,
            })
        );
        assert_eq!(decode(FUTEX_WAIT_BITSET, 0, 0, 0), Err(-22));
        assert_eq!(decode(FUTEX_WAKE_BITSET, 1, 0, 0), Err(-22));
        assert_eq!(
            decode(FUTEX_WAKE, -1, 0, 0),
            Ok(Command::Wake {
                private: false,
                count: 0,
                bitset: u32::MAX,
            })
        );
        assert_eq!(
            decode(FUTEX_WAKE | FUTEX_PRIVATE_FLAG, i32::MAX, 0, 0),
            Ok(Command::Wake {
                private: true,
                count: i32::MAX as usize,
                bitset: u32::MAX,
            })
        );
        assert_eq!(decode(5, 1, 0, 1), Err(-38));
    }

    #[test]
    fn requeue_decodes_signed_counts_and_rejects_realtime() {
        assert_eq!(
            decode(FUTEX_REQUEUE | FUTEX_PRIVATE_FLAG, 2, i32::MAX, u32::MAX),
            Ok(Command::Requeue {
                private: true,
                wake_count: 2,
                move_count: i32::MAX as usize,
            })
        );
        assert_eq!(decode(FUTEX_REQUEUE, -1, 0, 0), Err(-22));
        assert_eq!(decode(FUTEX_REQUEUE, 0, -1, 0), Err(-22));
        assert_eq!(
            decode(FUTEX_REQUEUE | FUTEX_CLOCK_REALTIME, 0, 0, 0),
            Err(-38)
        );
    }

    #[test]
    fn futex_keys_isolate_shared_and_private_scopes() {
        let p1 = ProcessId::try_from(2).unwrap();
        let p2 = ProcessId::try_from(3).unwrap();
        let shared = Key::Shared(PhysAddr(0x8030_0004));
        let priv_a = Key::Private {
            pid: p1,
            incarnation: 0,
            image: 0,
            address: 0x2000_0004,
            private_flag: true,
        };
        let priv_b = Key::Private {
            pid: p2,
            incarnation: 0,
            image: 0,
            address: 0x2000_0004,
            private_flag: true,
        };
        assert_ne!(shared, priv_a);
        assert_ne!(priv_a, priv_b);
        assert_ne!(
            priv_a,
            Key::Private {
                pid: p1,
                incarnation: 0,
                image: 1,
                address: 0x2000_0004,
                private_flag: true,
            }
        );
        assert_ne!(
            priv_a,
            Key::Private {
                pid: p1,
                incarnation: 1,
                image: 0,
                address: 0x2000_0004,
                private_flag: true,
            }
        );
    }
}
