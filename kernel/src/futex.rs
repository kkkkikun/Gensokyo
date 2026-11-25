//! Bounded Linux futex decoding and shared/private waiter keys.
//!
//! UAPI constants follow `<linux/futex.h>`. Only `FUTEX_WAIT`, `FUTEX_WAKE`,
//! `FUTEX_WAIT_BITSET` and `FUTEX_WAKE_BITSET` (with optional `FUTEX_PRIVATE_FLAG`
//! and bitset `FUTEX_CLOCK_REALTIME`) are decoded here; PI/requeue/wake_op
//! operations return `-ENOSYS`.

use crate::mm::PhysAddr;
use crate::task::ProcessId;

/// Wait on `uaddr` until woken or relative timeout expires (`<linux/futex.h>`).
pub const FUTEX_WAIT: i32 = 0;
/// Wake up to `val` waiters queued on `uaddr` (`<linux/futex.h>`).
pub const FUTEX_WAKE: i32 = 1;
/// Wait on `uaddr` with bitmask and optional absolute timeout (`<linux/futex.h>`).
pub const FUTEX_WAIT_BITSET: i32 = 9;
/// Wake up to `val` waiters matching `val3` bitmask (`<linux/futex.h>`).
pub const FUTEX_WAKE_BITSET: i32 = 10;
/// Scope futex identity to the caller's private address space (`<linux/futex.h>`).
pub const FUTEX_PRIVATE_FLAG: i32 = 128;
/// Select `CLOCK_REALTIME` for bitset absolute wait timeouts (`<linux/futex.h>`).
pub const FUTEX_CLOCK_REALTIME: i32 = 256;

/// Process-local (`FUTEX_PRIVATE_FLAG`) or canonical physical word key.
///
/// Cross-process `MAP_SHARED` mappings lease identical [`PhysAddr`] frames, so
/// `Shared(mapping.physical)` matches across `fork()` while copied private pages
/// have distinct physical addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Shared(PhysAddr),
    Private {
        pid: ProcessId,
        incarnation: usize,
        address: usize,
    },
}

/// Validated futex wait or wake command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Wait {
        private: bool,
        bitset: u32,
        absolute_timeout: bool,
    },
    Wake {
        private: bool,
        count: usize,
        bitset: u32,
    },
}

/// Decode `futex(2)` operation bits and count/bitset preconditions.
///
/// Matches Linux v6.12 `do_futex`: `FUTEX_CLOCK_REALTIME` is only accepted on
/// `FUTEX_WAIT_BITSET` (otherwise `-ENOSYS`), zero bitsets fail `-EINVAL`, and
/// negative `FUTEX_WAKE` counts wake zero waiters cleanly (`Ok(Wake { count: 0 })`).
pub fn decode(op: i32, nr_wake: i32, val3: u32) -> Result<Command, i64> {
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
                absolute_timeout: false,
            })
        }
        FUTEX_WAIT_BITSET => {
            if val3 == 0 {
                return Err(-22);
            }
            Ok(Command::Wait {
                private,
                bitset: val3,
                absolute_timeout: true,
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
            decode(FUTEX_WAIT, 0, 0),
            Ok(Command::Wait {
                private: false,
                bitset: u32::MAX,
                absolute_timeout: false,
            })
        );
        assert_eq!(
            decode(FUTEX_WAIT | FUTEX_PRIVATE_FLAG, 0, 0),
            Ok(Command::Wait {
                private: true,
                bitset: u32::MAX,
                absolute_timeout: false,
            })
        );
        assert_eq!(decode(FUTEX_WAIT | FUTEX_CLOCK_REALTIME, 0, 0), Err(-38));
        assert_eq!(decode(FUTEX_WAKE | FUTEX_CLOCK_REALTIME, 1, 0), Err(-38));
        assert_eq!(
            decode(FUTEX_WAIT_BITSET | FUTEX_CLOCK_REALTIME, 0, 0x2),
            Ok(Command::Wait {
                private: false,
                bitset: 0x2,
                absolute_timeout: true,
            })
        );
        assert_eq!(decode(FUTEX_WAIT_BITSET, 0, 0), Err(-22));
        assert_eq!(decode(FUTEX_WAKE_BITSET, 1, 0), Err(-22));
        assert_eq!(
            decode(FUTEX_WAKE, -1, 0),
            Ok(Command::Wake {
                private: false,
                count: 0,
                bitset: u32::MAX,
            })
        );
        assert_eq!(
            decode(FUTEX_WAKE | FUTEX_PRIVATE_FLAG, i32::MAX, 0),
            Ok(Command::Wake {
                private: true,
                count: i32::MAX as usize,
                bitset: u32::MAX,
            })
        );
        assert_eq!(decode(5, 1, 1), Err(-38));
    }

    #[test]
    fn futex_keys_isolate_shared_and_private_scopes() {
        let p1 = ProcessId::try_from(2).unwrap();
        let p2 = ProcessId::try_from(3).unwrap();
        let shared = Key::Shared(PhysAddr(0x8030_0004));
        let priv_a = Key::Private {
            pid: p1,
            incarnation: 0,
            address: 0x2000_0004,
        };
        let priv_b = Key::Private {
            pid: p2,
            incarnation: 0,
            address: 0x2000_0004,
        };
        assert_ne!(shared, priv_a);
        assert_ne!(priv_a, priv_b);
        assert_ne!(
            priv_a,
            Key::Private {
                pid: p1,
                incarnation: 1,
                address: 0x2000_0004,
            }
        );
    }
}
