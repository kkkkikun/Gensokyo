//! Bounded CPU discovery before paging or allocation. Hardware IDs can
//! be sparse. Logical zero is always the CPU actually running the loader.
use super::BootError;

pub const LIMIT: usize = 8;

#[derive(Debug, Default)]
pub struct Cpus {
    ids: [usize; LIMIT],
    count: usize,
    pub(super) invalid: bool,
}

impl Cpus {
    pub(super) fn insert(&mut self, id: usize) -> Result<(), BootError> {
        if self.count == LIMIT {
            return Err(BootError::Unsupported("too many CPUs"));
        }
        if self.ids[..self.count].contains(&id) {
            return Err(BootError::Malformed("duplicate CPU ID"));
        }
        self.ids[self.count] = id;
        self.count += 1;
        Ok(())
    }

    /// Freeze the boot-first map once, before publishing any stack.
    pub fn order(&mut self, boot: usize) -> Result<&[usize], BootError> {
        if self.invalid {
            return Err(BootError::Malformed("invalid CPU topology"));
        }
        let ids = &mut self.ids[..self.count];
        let pos = ids
            .iter()
            .position(|id| *id == boot)
            .ok_or(BootError::Malformed("boot CPU missing or disabled"))?;
        ids.swap(0, pos);
        ids[1..].sort_unstable();
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_and_nonzero_boot() {
        let mut cpus = Cpus::default();
        assert!(cpus.order(0).is_err());
        for id in [31, 9, 4, 0] {
            cpus.insert(id).unwrap();
        }
        assert!(cpus.insert(4).is_err());
        assert!(cpus.order(2).is_err());
        assert_eq!(cpus.order(9).unwrap(), &[9, 0, 4, 31]);
    }

    #[test]
    fn capacity_is_checked_before_writing() {
        let mut cpus = Cpus::default();
        for id in 0..LIMIT {
            cpus.insert(id).unwrap();
        }
        assert!(cpus.insert(LIMIT).is_err());
        assert_eq!(cpus.order(0).unwrap().len(), LIMIT);
    }
}

/// Return the logical CPU owning the current kernel execution. Read only
/// after the privileged entry has established tp. Host tests have no CSR ABI.
#[inline(always)]
pub fn current() -> usize {
    #[cfg(target_os = "none")]
    {
        let id: usize;
        // SAFETY: assembly sets tp to the aligned permanent header, whose
        // immutable first word is the checked index. User TLS is restored
        // only after the last Rust call on a return to userspace.
        unsafe {
            #[cfg(target_arch = "riscv64")]
            core::arch::asm!("ld {}, 0(tp)",out(reg) id,options(readonly,nostack));
            #[cfg(target_arch = "loongarch64")]
            core::arch::asm!("ld.d {}, $tp, 0",out(reg) id,options(readonly,nostack));
        }
        id
    }
    #[cfg(not(target_os = "none"))]
    {
        0
    }
}

/// Per-CPU atomics used only inside non-migrating kernel paths. Never
/// retain a dereferenced slot across a handoff or infer a coherent snapshot
/// across multiple fields from the atomicity of one of them.
#[repr(align(64))]
pub struct Line<T>(pub T);
pub struct Local<T>(pub [Line<T>; LIMIT]);
impl<T> core::ops::Deref for Local<T> {
    type Target = T;
    #[inline(always)]
    fn deref(&self) -> &T {
        &self.0[current()].0
    }
}
