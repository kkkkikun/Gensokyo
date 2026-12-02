//! Linux membarrier private expedited commands for the single-hart scheduler.
//!
//! Registration belongs to one address space. The caller runs on the kernel
//! root, and no sibling can execute in parallel with the full hardware fence.

use core::sync::atomic::{fence, Ordering};

// Linux v6.12 include/uapi/linux/membarrier.h.
const QUERY: i32 = 0;
const GLOBAL: i32 = 1 << 0;
const PRIVATE_EXPEDITED: i32 = 1 << 3;
const REGISTER_PRIVATE_EXPEDITED: i32 = 1 << 4;

#[derive(Clone, Copy, Default)]
pub struct Membarrier {
    private_expedited: bool,
}

impl Membarrier {
    /// Only commands that can honor their full contract on one hart are
    /// advertised. cpu_id is irrelevant for this subset.
    pub fn dispatch(&mut self, command: i32, flags: u32) -> i64 {
        if flags != 0 {
            return -22;
        }
        match command {
            QUERY => i64::from(GLOBAL | PRIVATE_EXPEDITED | REGISTER_PRIVATE_EXPEDITED),
            GLOBAL => {
                fence(Ordering::SeqCst);
                0
            }
            REGISTER_PRIVATE_EXPEDITED => {
                self.private_expedited = true;
                fence(Ordering::SeqCst);
                0
            }
            PRIVATE_EXPEDITED => {
                if !self.private_expedited {
                    return -1;
                }
                // User execution is serial on the sole hart. This orders
                // earlier user accesses before the next U-mode slice.
                fence(Ordering::SeqCst);
                0
            }
            _ => -22,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_expedited_checks_registration_and_advertises_supported_commands() {
        let mut mm = Membarrier::default();
        assert_eq!(mm.dispatch(QUERY, 0), 25);
        assert_eq!(mm.dispatch(GLOBAL, 0), 0);
        assert_eq!(mm.dispatch(PRIVATE_EXPEDITED, 0), -1);
        assert_eq!(mm.dispatch(REGISTER_PRIVATE_EXPEDITED, 1), -22);
        assert_eq!(mm.dispatch(PRIVATE_EXPEDITED, 0), -1);
        assert_eq!(mm.dispatch(REGISTER_PRIVATE_EXPEDITED, 0), 0);
        assert_eq!(mm.dispatch(REGISTER_PRIVATE_EXPEDITED, 0), 0);
        assert_eq!(mm.dispatch(PRIVATE_EXPEDITED, 0), 0);
        assert_eq!(mm.dispatch(1 << 5, 0), -22);
        assert_eq!(mm.dispatch(QUERY, 1), -22);
    }
}
