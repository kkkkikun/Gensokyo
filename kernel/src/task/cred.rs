//! Per-process POSIX/Linux credentials (`uid`/`gid` sets and supplementary groups).
//!
//! Inherited across `fork`/`clone` and preserved across `execve` (no setuid-bit
//! file execution yet). Capability checks follow `euid == 0` for root.

use alloc::vec::Vec;

/// Sentinel value (`(uid_t)-1`) meaning "leave field unchanged" in `setre*`/`setres*`.
pub const UNCHANGED: u32 = u32::MAX;

/// Bounded supplementary group limit per process.
pub const NGROUPS_MAX: usize = 64;

/// Maximum `size` accepted by `setgroups(2)` before returning `EINVAL`.
pub const MAX_SETGROUPS_ARG: usize = 65536;

/// Linux `CAP_LAST_CAP` = 40; full capability bitmask for root.
pub const CAP_FULL_SET: u64 = (1u64 << 41) - 1;
/// `CAP_SETPCAP` (bit 8) allows adding bits from bounding set to inheritable.
const CAP_SETPCAP: u64 = 1u64 << 8;

/// Per-process Linux credential state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credentials {
    pub ruid: u32,
    pub euid: u32,
    pub suid: u32,
    pub fsuid: u32,
    pub rgid: u32,
    pub egid: u32,
    pub sgid: u32,
    pub fsgid: u32,
    pub cap_effective: u64,
    pub cap_permitted: u64,
    pub cap_inheritable: u64,
    pub keepcaps: bool,
    groups: Vec<u32>,
}

impl Default for Credentials {
    fn default() -> Self {
        Self::root()
    }
}

impl Credentials {
    pub const fn root() -> Self {
        Self {
            ruid: 0,
            euid: 0,
            suid: 0,
            fsuid: 0,
            rgid: 0,
            egid: 0,
            sgid: 0,
            fsgid: 0,
            cap_effective: CAP_FULL_SET,
            cap_permitted: CAP_FULL_SET,
            cap_inheritable: 0,
            keepcaps: false,
            groups: Vec::new(),
        }
    }

    pub fn is_root(&self) -> bool {
        self.euid == 0
    }

    pub fn clone_fallible(&self) -> Result<Self, i64> {
        let mut groups = Vec::new();
        groups
            .try_reserve_exact(self.groups.len())
            .map_err(|_| -12)?;
        groups.extend_from_slice(&self.groups);
        Ok(Self {
            ruid: self.ruid,
            euid: self.euid,
            suid: self.suid,
            fsuid: self.fsuid,
            rgid: self.rgid,
            egid: self.egid,
            sgid: self.sgid,
            fsgid: self.fsgid,
            cap_effective: self.cap_effective,
            cap_permitted: self.cap_permitted,
            cap_inheritable: self.cap_inheritable,
            keepcaps: self.keepcaps,
            groups,
        })
    }

    /// Update capability sets after a UID transition per `capabilities(7)`.
    fn sync_caps_after_uid_change(&mut self, old_ruid: u32, old_euid: u32, old_suid: u32) {
        let had_zero = old_ruid == 0 || old_euid == 0 || old_suid == 0;
        let has_zero = self.ruid == 0 || self.euid == 0 || self.suid == 0;
        if had_zero && !has_zero && !self.keepcaps {
            self.cap_permitted = 0;
            self.cap_effective = 0;
        }
        if old_euid == 0 && self.euid != 0 {
            self.cap_effective = 0;
        } else if old_euid != 0 && self.euid == 0 {
            self.cap_effective = self.cap_permitted;
        }
    }

    /// Validate and apply a `capset(2)` update per Linux `kernel/capability.c`.
    pub fn cap_set(&mut self, effective: u64, permitted: u64, inheritable: u64) -> Result<(), i64> {
        // Cannot raise permitted bits not already in old permitted set.
        if (permitted & !self.cap_permitted) != 0 {
            return Err(-1);
        }
        // New effective set must be a subset of new permitted set.
        if (effective & !permitted) != 0 {
            return Err(-1);
        }
        // Without CAP_SETPCAP, new inheritable bits cannot exceed old (inheritable | permitted).
        if (self.cap_effective & CAP_SETPCAP) == 0
            && (inheritable & !(self.cap_inheritable | self.cap_permitted)) != 0
        {
            return Err(-1);
        }
        self.cap_effective = effective & CAP_FULL_SET;
        self.cap_permitted = permitted & CAP_FULL_SET;
        self.cap_inheritable = inheritable & CAP_FULL_SET;
        Ok(())
    }

    pub fn groups(&self) -> &[u32] {
        &self.groups
    }

    pub fn setuid(&mut self, uid: u32) -> Result<(), i64> {
        if uid == UNCHANGED {
            return Err(-22);
        }
        let (old_ruid, old_euid, old_suid) = (self.ruid, self.euid, self.suid);
        if self.is_root() {
            self.ruid = uid;
            self.euid = uid;
            self.suid = uid;
            self.fsuid = uid;
            self.sync_caps_after_uid_change(old_ruid, old_euid, old_suid);
            Ok(())
        } else if uid == self.ruid || uid == self.suid {
            self.euid = uid;
            self.fsuid = uid;
            self.sync_caps_after_uid_change(old_ruid, old_euid, old_suid);
            Ok(())
        } else {
            Err(-1)
        }
    }

    pub fn setgid(&mut self, gid: u32) -> Result<(), i64> {
        if gid == UNCHANGED {
            return Err(-22);
        }
        if self.is_root() {
            self.rgid = gid;
            self.egid = gid;
            self.sgid = gid;
            self.fsgid = gid;
            Ok(())
        } else if gid == self.rgid || gid == self.sgid {
            self.egid = gid;
            self.fsgid = gid;
            Ok(())
        } else {
            Err(-1)
        }
    }

    pub fn setreuid(&mut self, ruid: u32, euid: u32) -> Result<(), i64> {
        let old_ruid = self.ruid;
        let old_euid = self.euid;
        let old_suid = self.suid;
        if !self.is_root() {
            if ruid != UNCHANGED && ruid != old_ruid && ruid != old_euid {
                return Err(-1);
            }
            if euid != UNCHANGED && euid != old_ruid && euid != old_euid && euid != old_suid {
                return Err(-1);
            }
        }
        let new_ruid = if ruid != UNCHANGED { ruid } else { old_ruid };
        let new_euid = if euid != UNCHANGED { euid } else { old_euid };
        if ruid != UNCHANGED || (euid != UNCHANGED && euid != old_ruid) {
            self.suid = new_euid;
        }
        self.ruid = new_ruid;
        self.euid = new_euid;
        self.fsuid = new_euid;
        self.sync_caps_after_uid_change(old_ruid, old_euid, old_suid);
        Ok(())
    }

    pub fn setregid(&mut self, rgid: u32, egid: u32) -> Result<(), i64> {
        let old_rgid = self.rgid;
        let old_egid = self.egid;
        let old_sgid = self.sgid;
        if !self.is_root() {
            if rgid != UNCHANGED && rgid != old_rgid && rgid != old_egid {
                return Err(-1);
            }
            if egid != UNCHANGED && egid != old_rgid && egid != old_egid && egid != old_sgid {
                return Err(-1);
            }
        }
        let new_rgid = if rgid != UNCHANGED { rgid } else { old_rgid };
        let new_egid = if egid != UNCHANGED { egid } else { old_egid };
        if rgid != UNCHANGED || (egid != UNCHANGED && egid != old_rgid) {
            self.sgid = new_egid;
        }
        self.rgid = new_rgid;
        self.egid = new_egid;
        self.fsgid = new_egid;
        Ok(())
    }

    pub fn setresuid(&mut self, ruid: u32, euid: u32, suid: u32) -> Result<(), i64> {
        if !self.is_root() {
            for id in [ruid, euid, suid] {
                if id != UNCHANGED && id != self.ruid && id != self.euid && id != self.suid {
                    return Err(-1);
                }
            }
        }
        let (old_ruid, old_euid, old_suid) = (self.ruid, self.euid, self.suid);
        if ruid != UNCHANGED {
            self.ruid = ruid;
        }
        if euid != UNCHANGED {
            self.euid = euid;
        }
        if suid != UNCHANGED {
            self.suid = suid;
        }
        self.fsuid = self.euid;
        self.sync_caps_after_uid_change(old_ruid, old_euid, old_suid);
        Ok(())
    }

    pub fn setresgid(&mut self, rgid: u32, egid: u32, sgid: u32) -> Result<(), i64> {
        if !self.is_root() {
            for id in [rgid, egid, sgid] {
                if id != UNCHANGED && id != self.rgid && id != self.egid && id != self.sgid {
                    return Err(-1);
                }
            }
        }
        if rgid != UNCHANGED {
            self.rgid = rgid;
        }
        if egid != UNCHANGED {
            self.egid = egid;
        }
        if sgid != UNCHANGED {
            self.sgid = sgid;
        }
        self.fsgid = self.egid;
        Ok(())
    }

    pub fn setfsuid(&mut self, fsuid: u32) -> u32 {
        let old = self.fsuid;
        if fsuid != UNCHANGED
            && (self.is_root()
                || fsuid == self.ruid
                || fsuid == self.euid
                || fsuid == self.suid
                || fsuid == self.fsuid)
        {
            self.fsuid = fsuid;
        }
        old
    }

    pub fn setfsgid(&mut self, fsgid: u32) -> u32 {
        let old = self.fsgid;
        if fsgid != UNCHANGED
            && (self.is_root()
                || fsgid == self.rgid
                || fsgid == self.egid
                || fsgid == self.sgid
                || fsgid == self.fsgid)
        {
            self.fsgid = fsgid;
        }
        old
    }

    pub fn setgroups(&mut self, list: &[u32]) -> Result<(), i64> {
        if !self.is_root() {
            return Err(-1);
        }
        if list.len() > NGROUPS_MAX {
            return Err(-22);
        }
        let mut next = Vec::new();
        next.try_reserve_exact(list.len()).map_err(|_| -12)?;
        next.extend_from_slice(list);
        self.groups = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_and_nonroot_uid_transitions_follow_linux_rules() {
        let mut c = Credentials::root();
        assert_eq!(c.setuid(UNCHANGED), Err(-22));
        assert_eq!(c.setresuid(1000, 1000, 2000), Ok(()));
        assert_eq!((c.ruid, c.euid, c.suid, c.fsuid), (1000, 1000, 2000, 1000));
        // Non-root can switch euid to suid (2000) and back, but not to 0 or 3000.
        assert_eq!(c.setuid(0), Err(-1));
        assert_eq!(c.setuid(3000), Err(-1));
        assert_eq!(c.setuid(2000), Ok(()));
        assert_eq!((c.ruid, c.euid, c.suid, c.fsuid), (1000, 2000, 2000, 2000));
        assert_eq!(c.setreuid(UNCHANGED, 1000), Ok(()));
        assert_eq!(c.euid, 1000);
        assert_eq!(c.setfsuid(2000), 1000);
        assert_eq!(c.setfsuid(9999), 2000); // unauthorized ignored, returns old
        assert_eq!(c.fsuid, 2000);
    }

    #[test]
    fn groups_require_root_and_preserve_order() {
        let mut c = Credentials::root();
        assert_eq!(c.setgroups(&[10, 20, 30]), Ok(()));
        assert_eq!(c.groups(), &[10, 20, 30]);
        assert_eq!(c.setuid(65534), Ok(()));
        assert_eq!(c.setgroups(&[1]), Err(-1));
    }

    #[test]
    fn capability_set_and_uid_drop_rules() {
        let mut c = Credentials::root();
        assert_eq!(c.cap_effective, CAP_FULL_SET);
        assert_eq!(c.cap_permitted, CAP_FULL_SET);
        // Drop CAP_SYS_RESOURCE (bit 24) from effective and permitted.
        let reduced = CAP_FULL_SET & !(1u64 << 24);
        assert_eq!(c.cap_set(reduced, reduced, 0), Ok(()));
        // Cannot raise permitted back or set effective outside permitted.
        assert_eq!(c.cap_set(CAP_FULL_SET, CAP_FULL_SET, 0), Err(-1));
        assert_eq!(c.cap_set(CAP_FULL_SET, reduced, 0), Err(-1));
        // Dropping all UIDs to non-zero without keepcaps clears effective and permitted.
        assert_eq!(c.setuid(1000), Ok(()));
        assert_eq!((c.cap_effective, c.cap_permitted), (0, 0));
    }
}
