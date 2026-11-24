//! Bounded getrandom user-copy policy, independent of architecture and global
//! seed storage. There is no file descriptor, per-process PRNG or user pointer
//! reference. Caller runs on the inactive kernel root, sole hart, SIE=0.
use crate::mm::user::{UserAddressSpace, USER_VA_END, USER_VA_START};
pub const NONBLOCK: u32 = 1;
pub const RANDOM: u32 = 2;
pub const INSECURE: u32 = 4;
/// Linux guarantees full valid small reads <=256B; larger reads may be short.
/// A bounded completion also preserves the family's existing syscall quantum.
pub const MAX_READ: usize = 256;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceError {
    Unseeded,
    Busy,
    Exhausted,
}
pub trait Source {
    /// Empty fill tests readiness. A failed nonempty fill must be atomic with
    /// respect to exhaustion, and must never wrap/reuse counter output.
    fn fill(&mut self, out: &mut [u8]) -> Result<(), SourceError>;
}
pub trait Memory {
    fn valid_range(&self, address: usize, length: usize) -> bool;
    fn writable(&self, address: usize, length: usize) -> bool;
    fn write(&mut self, address: usize, bytes: &[u8]) -> bool;
}
impl Memory for UserAddressSpace<'_, '_> {
    fn valid_range(&self, address: usize, length: usize) -> bool {
        address >= USER_VA_START
            && address
                .checked_add(length)
                .is_some_and(|e| e <= USER_VA_END)
    }
    fn writable(&self, address: usize, length: usize) -> bool {
        self.check_writable(address, length).is_ok()
    }
    fn write(&mut self, address: usize, bytes: &[u8]) -> bool {
        self.copy_to_user(address, bytes).is_ok()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Read {
    Complete(i64),
    Wait,
}
fn unavailable(error: SourceError, flags: u32) -> Read {
    match error {
        SourceError::Exhausted => Read::Complete(-5),
        SourceError::Unseeded if flags & INSECURE != 0 => Read::Complete(-95),
        _ if flags & NONBLOCK != 0 => Read::Complete(-11),
        _ => Read::Wait,
    }
}
fn scrub(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: exclusive initialized scratch, no user alias. Keep erasure
        // even on copyout/source errors; no output bytes are written to logs.
        unsafe { core::ptr::write_volatile(byte, 0) };
    }
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}
/// Flags follow Linux v6.12 random.c: RANDOM and INSECURE conflict. Once seeded,
/// all supported modes use the same trusted stream. Before seeding we refuse
/// INSECURE (no weak fallback), NONBLOCK gets EAGAIN; ordinary requests wait.
/// Every wait owns only integers/context; source/memory borrows end on return.
pub fn getrandom(
    memory: &mut impl Memory,
    source: &mut impl Source,
    address: usize,
    length: usize,
    flags: u32,
) -> Read {
    if flags & !(NONBLOCK | RANDOM | INSECURE) != 0
        || flags & (RANDOM | INSECURE) == RANDOM | INSECURE
    {
        return Read::Complete(-22);
    }
    if let Err(error) = source.fill(&mut []) {
        return unavailable(error, flags);
    }
    if length == 0 {
        return Read::Complete(0);
    }
    if !memory.valid_range(address, length) {
        return Read::Complete(-14);
    }
    let count = length.min(MAX_READ);
    let mut scratch = [0u8; MAX_READ];
    let mut done = 0;
    while done < count {
        let at = address + done;
        let n = (4096 - at % 4096).min(count - done);
        if !memory.writable(at, n) {
            scrub(&mut scratch);
            return Read::Complete(if done == 0 { -14 } else { done as i64 });
        }
        if let Err(error) = source.fill(&mut scratch[..n]) {
            scrub(&mut scratch);
            return if done == 0 {
                unavailable(error, flags)
            } else {
                Read::Complete(done as i64)
            };
        }
        let copied = memory.write(at, &scratch[..n]);
        scrub(&mut scratch);
        if !copied {
            return Read::Complete(if done == 0 { -14 } else { done as i64 });
        }
        done += n;
    }
    Read::Complete(done as i64)
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Bytes {
        data: [u8; 8192],
        stop: usize,
    }
    impl Memory for Bytes {
        fn valid_range(&self, a: usize, n: usize) -> bool {
            a.checked_add(n).is_some_and(|e| e <= self.data.len())
        }
        fn writable(&self, a: usize, n: usize) -> bool {
            a + n <= self.stop
        }
        fn write(&mut self, a: usize, b: &[u8]) -> bool {
            self.data[a..a + b.len()].copy_from_slice(b);
            true
        }
    }
    struct Rng {
        error: Option<SourceError>,
        used: usize,
    }
    impl Source for Rng {
        fn fill(&mut self, out: &mut [u8]) -> Result<(), SourceError> {
            if let Some(e) = self.error {
                return Err(e);
            }
            out.fill(0x3b);
            self.used += out.len();
            Ok(())
        }
    }
    fn memory() -> Bytes {
        Bytes {
            data: [0xa5; 8192],
            stop: 8192,
        }
    }
    fn rng() -> Rng {
        Rng {
            error: None,
            used: 0,
        }
    }
    #[test]
    fn small_cross_page_complete_large_short_and_no_overwrite() {
        let mut m = memory();
        let mut r = rng();
        assert_eq!(getrandom(&mut m, &mut r, 4090, 100, 0), Read::Complete(100));
        assert_eq!(r.used, 100);
        assert_eq!(m.data[4089], 0xa5);
        assert_eq!(m.data[4190], 0xa5);
        assert!(m.data[4090..4190].iter().all(|&b| b == 0x3b));
        assert_eq!(
            getrandom(&mut m, &mut r, 0, 8192, NONBLOCK),
            Read::Complete(256)
        );
        assert_eq!(r.used, 356);
    }
    #[test]
    fn fault_prefix_and_range_overflow_do_not_touch_unwritable_bytes() {
        let mut m = memory();
        m.stop = 4096;
        let mut r = rng();
        assert_eq!(getrandom(&mut m, &mut r, 4090, 32, 0), Read::Complete(6));
        assert_eq!(r.used, 6);
        assert_eq!(m.data[4096], 0xa5);
        assert_eq!(getrandom(&mut m, &mut r, 4096, 1, 0), Read::Complete(-14));
        assert_eq!(
            getrandom(&mut m, &mut r, usize::MAX, 20, 0),
            Read::Complete(-14)
        );
        assert_eq!(r.used, 6);
    }
    #[test]
    fn flags_zero_read_unseeded_wait_and_nonblock_are_distinct() {
        let mut m = memory();
        let mut r = rng();
        for f in [8, RANDOM | INSECURE, u32::MAX] {
            assert_eq!(getrandom(&mut m, &mut r, 0, 8, f), Read::Complete(-22));
        }
        assert_eq!(r.used, 0);
        assert_eq!(
            getrandom(&mut m, &mut r, usize::MAX, 0, 0),
            Read::Complete(0)
        );
        r.error = Some(SourceError::Unseeded);
        assert_eq!(
            getrandom(&mut m, &mut r, 0, 1, NONBLOCK),
            Read::Complete(-11)
        );
        assert_eq!(getrandom(&mut m, &mut r, 0, 1, 0), Read::Wait);
        assert_eq!(getrandom(&mut m, &mut r, 0, 0, RANDOM), Read::Wait);
        assert_eq!(
            getrandom(&mut m, &mut r, 0, 1, INSECURE),
            Read::Complete(-95)
        );
    }
    #[test]
    fn exhaustion_refuses_reuse_and_busy_is_not_a_false_success() {
        let mut m = memory();
        let mut r = rng();
        r.error = Some(SourceError::Exhausted);
        assert_eq!(getrandom(&mut m, &mut r, 0, 16, 0), Read::Complete(-5));
        assert_eq!(m.data, [0xa5; 8192]);
        r.error = Some(SourceError::Busy);
        assert_eq!(
            getrandom(&mut m, &mut r, 0, 16, NONBLOCK),
            Read::Complete(-11)
        );
        assert_eq!(getrandom(&mut m, &mut r, 0, 16, 0), Read::Wait);
    }
}
