//! Process resource metadata outlives user VM/FD teardown until PID reap.
//! Current mutable resource is NOFILE. All tasks have immutable root credentials;
//! bounded resource-management authority permits raising hard up to MAX_FDS,
//! analogous to a fixed nr_open ceiling, not a full capability/userns model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    pub soft: u64,
    pub hard: u64,
}
impl Limit {
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self {
            soft: u64::from_le_bytes(bytes[..8].try_into().expect("rlimit soft")),
            hard: u64::from_le_bytes(bytes[8..].try_into().expect("rlimit hard")),
        }
    }
    pub fn bytes(self) -> [u8; 16] {
        let mut b = [0; 16];
        b[..8].copy_from_slice(&self.soft.to_le_bytes());
        b[8..].copy_from_slice(&self.hard.to_le_bytes());
        b
    }
    pub fn validate(self) -> Result<(), i64> {
        if self.soft > self.hard {
            Err(-22)
        } else {
            Ok(())
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoFile(Limit);
impl Default for NoFile {
    fn default() -> Self {
        Self(Limit {
            soft: crate::fd::MAX_FDS as u64,
            hard: crate::fd::MAX_FDS as u64,
        })
    }
}
impl NoFile {
    pub fn get(self) -> Limit {
        self.0
    }
    pub fn soft(self) -> usize {
        self.0.soft as usize
    }
    /// Validate before changing either field. Existing high FDs are not closed.
    /// Raising hard is permitted only within the real fixed storage ceiling.
    pub fn set(&mut self, next: Limit) -> Result<(), i64> {
        next.validate()?;
        if next.hard > crate::fd::MAX_FDS as u64 {
            return Err(-1);
        }
        self.0 = next;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_updates_preserve_both_fields_and_root_can_restore_hard() {
        let mut n = NoFile::default();
        let before = n;
        assert_eq!(n.set(Limit { soft: 5, hard: 4 }), Err(-22));
        assert_eq!(n, before);
        let max_fds = crate::fd::MAX_FDS as u64;
        assert_eq!(
            n.set(Limit {
                soft: max_fds + 1,
                hard: max_fds + 1,
            }),
            Err(-1)
        );
        assert_eq!(n, before);
        n.set(Limit { soft: 0, hard: 0 }).unwrap();
        let mut child = n;
        n.set(before.get()).unwrap();
        assert_eq!(child.soft(), 0);
        assert_eq!(n, before);
        child
            .set(Limit {
                soft: 3,
                hard: max_fds,
            })
            .unwrap();
        assert_eq!(n, before);
        assert_eq!(Limit::from_bytes(child.get().bytes()), child.get());
    }
}
