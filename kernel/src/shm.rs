//! Family-scoped System V shared memory (`shmget`, `shmat`, `shmdt`, `shmctl`).
//!
//! Segments own `Vec<Rc<OwnedFrames>>` allocated from the boot `FramePool`.
//! Attaching maps the same `Rc` frames into a process's inactive
//! `UserAddressSpace` via `map_shared_frames`; `fork` inherits the mappings and
//! attachment records, and `shmdt`, `execve`, process exit, or `Family::drop`
//! detaches and reclaims every frame.
//!
//! ABI constants and the 112-byte `shmid64_ds` layout follow Linux v6.12
//! `uapi/asm-generic/{ipcbuf,shmbuf}.h` (64-bit LP64, shared by RV64 and LA64).
//! Scope is limited to one `Family` on a single hart (`SIE=0`, inactive user
//! root); cross-family persistence, `SHM_HUGETLB`, `SHM_LOCK`, and `IPC_INFO`
//! are not implemented.

use crate::mm::owned::{FramePool, OwnedFrames};
use crate::mm::paging::{Permissions, PAGE_SIZE};
use crate::mm::phys::{self, IdentityRam};
use crate::mm::user::{UserAddressSpace, UserError};
use alloc::rc::Rc;
use alloc::vec::Vec;

pub const IPC_PRIVATE: i32 = 0;
pub const IPC_CREAT: i32 = 0o1000;
pub const IPC_EXCL: i32 = 0o2000;
pub const IPC_RMID: i32 = 0;
pub const IPC_SET: i32 = 1;
pub const IPC_STAT: i32 = 2;
pub const SHM_LOCK: i32 = 11;
pub const SHM_UNLOCK: i32 = 12;
const IPC_64: i32 = 0x100;
const SHM_LOCKED: u32 = 0o2000;

pub const SHM_RDONLY: i32 = 0o10000;
pub const SHM_RND: i32 = 0o20000;
pub const SHM_REMAP: i32 = 0o40000;
pub const SHM_EXEC: i32 = 0o100000;

/// 112-byte 64-bit `struct shmid64_ds` from `uapi/asm-generic/shmbuf.h`.
pub const SHMID64_DS_SIZE: usize = 112;
const MAX_SHM_SEGMENTS: usize = 64;
const MAX_SHM_BYTES: usize = 16 * 1024 * 1024;

const EPERM: i64 = -1;
const ENOENT: i64 = -2;
const ENOMEM: i64 = -12;
const EACCES: i64 = -13;
const EFAULT: i64 = -14;
const EEXIST: i64 = -17;
const EINVAL: i64 = -22;
const ENOSPC: i64 = -28;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShmAttach {
    pub shmid: i32,
    pub addr: usize,
    pub size_bytes: usize,
}

struct Segment<'pool, 'storage> {
    id: i32,
    key: Option<i32>,
    requested_size: usize,
    uid: u32,
    gid: u32,
    cuid: u32,
    cgid: u32,
    mode: u32,
    cpid: i32,
    lpid: i32,
    atime: i64,
    dtime: i64,
    ctime: i64,
    nattch: usize,
    removed: bool,
    pages: Vec<Rc<OwnedFrames<'pool, 'storage>>>,
}

impl Segment<'_, '_> {
    fn rounded_bytes(&self) -> usize {
        self.pages.len() * PAGE_SIZE
    }

    fn dac_allows(&self, euid: u32, egid: u32, want: u32) -> bool {
        let want = want & 0o666;
        if want == 0 || euid == 0 {
            return true;
        }
        let granted = if euid == self.uid || euid == self.cuid {
            (self.mode >> 6) & 7
        } else if egid == self.gid || egid == self.cgid {
            (self.mode >> 3) & 7
        } else {
            self.mode & 7
        };
        let need_r = (want & 0o444) != 0;
        let need_w = (want & 0o222) != 0;
        (!need_r || (granted & 4) != 0) && (!need_w || (granted & 2) != 0)
    }

    fn to_shmid64_ds(&self) -> [u8; SHMID64_DS_SIZE] {
        let mut out = [0u8; SHMID64_DS_SIZE];
        let key = self.key.unwrap_or(IPC_PRIVATE);
        out[0..4].copy_from_slice(&key.to_le_bytes());
        out[4..8].copy_from_slice(&self.uid.to_le_bytes());
        out[8..12].copy_from_slice(&self.gid.to_le_bytes());
        out[12..16].copy_from_slice(&self.cuid.to_le_bytes());
        out[16..20].copy_from_slice(&self.cgid.to_le_bytes());
        out[20..24].copy_from_slice(&(self.mode & (0o777 | SHM_LOCKED)).to_le_bytes());
        // seq = id low 16 bits, __pad2 = 0, __unused1/2 = 0.
        out[24..26].copy_from_slice(&(self.id as u16).to_le_bytes());
        out[48..56].copy_from_slice(&(self.requested_size as u64).to_le_bytes());
        out[56..64].copy_from_slice(&self.atime.to_le_bytes());
        out[64..72].copy_from_slice(&self.dtime.to_le_bytes());
        out[72..80].copy_from_slice(&self.ctime.to_le_bytes());
        out[80..84].copy_from_slice(&self.cpid.to_le_bytes());
        out[84..88].copy_from_slice(&self.lpid.to_le_bytes());
        out[88..96].copy_from_slice(&(self.nattch as u64).to_le_bytes());
        out
    }
}

/// Owned table of SysV shared memory segments for one `Family`.
pub struct ShmTable<'pool, 'storage> {
    segments: Vec<Segment<'pool, 'storage>>,
    next_id: i32,
}

impl<'pool, 'storage> Default for ShmTable<'pool, 'storage> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'pool, 'storage> ShmTable<'pool, 'storage> {
    pub fn new() -> Self {
        Self {
            segments: Vec::new(),
            next_id: 1,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn shmget(
        &mut self,
        pool: &'pool FramePool<'storage>,
        ram: IdentityRam,
        key: i32,
        size: usize,
        shmflg: i32,
        cpid: i32,
        now_secs: i64,
    ) -> Result<i32, i64> {
        self.shmget_with_cred(pool, ram, key, size, shmflg, cpid, now_secs, 0, 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn shmget_with_cred(
        &mut self,
        pool: &'pool FramePool<'storage>,
        ram: IdentityRam,
        key: i32,
        size: usize,
        shmflg: i32,
        cpid: i32,
        now_secs: i64,
        euid: u32,
        egid: u32,
    ) -> Result<i32, i64> {
        if key != IPC_PRIVATE {
            if let Some(seg) = self
                .segments
                .iter()
                .find(|s| !s.removed && s.key == Some(key))
            {
                if (shmflg & (IPC_CREAT | IPC_EXCL)) == (IPC_CREAT | IPC_EXCL) {
                    return Err(EEXIST);
                }
                if size > seg.requested_size {
                    return Err(EINVAL);
                }
                if !seg.dac_allows(euid, egid, (shmflg as u32) & 0o666) {
                    return Err(EACCES);
                }
                return Ok(seg.id);
            }
            if shmflg & IPC_CREAT == 0 {
                return Err(ENOENT);
            }
        }
        if (shmflg & 0o4000) != 0 {
            // SHM_HUGETLB is unsupported.
            return Err(EINVAL);
        }
        let shmmax = crate::fs::procfs::shmmax();
        if size == 0 || size > shmmax || size > MAX_SHM_BYTES {
            return Err(EINVAL);
        }
        if self.segments.len() >= MAX_SHM_SEGMENTS {
            return Err(ENOSPC);
        }
        let page_count = size.div_ceil(PAGE_SIZE);
        let mut pages = Vec::new();
        pages.try_reserve_exact(page_count).map_err(|_| ENOMEM)?;
        for _ in 0..page_count {
            let frame = pool.allocate().ok_or(ENOMEM)?;
            // SAFETY: freshly allocated unique frame owned by `frame`, identity-mapped in `ram`.
            unsafe { phys::zero_identity(&ram, frame.address(), PAGE_SIZE) };
            let shared = Rc::try_new(frame).map_err(|_| ENOMEM)?;
            pages.push(shared);
        }
        self.segments.try_reserve(1).map_err(|_| ENOMEM)?;
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).ok_or(ENOSPC)?;
        self.segments.push(Segment {
            id,
            key: (key != IPC_PRIVATE).then_some(key),
            requested_size: size,
            uid: euid,
            gid: egid,
            cuid: euid,
            cgid: egid,
            mode: (shmflg as u32) & 0o777,
            cpid,
            lpid: 0,
            atime: 0,
            dtime: 0,
            ctime: now_secs,
            nattch: 0,
            removed: false,
            pages,
        });
        Ok(id)
    }

    /// Attach `shmid` into the inactive `space`.
    ///
    /// # Safety
    /// Caller holds the sole hart with `SIE=0`, inactive `space`, and flushed
    /// translations, matching `UserAddressSpace::map_shared_frames`.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn shmat(
        &mut self,
        space: &mut UserAddressSpace<'pool, 'storage>,
        attaches: &mut Vec<ShmAttach>,
        shmid: i32,
        shmaddr: usize,
        shmflg: i32,
        pid: i32,
        now_secs: i64,
    ) -> Result<usize, i64> {
        // SAFETY: forwarded from caller's inactive-root contract.
        unsafe {
            self.shmat_with_cred(space, attaches, shmid, shmaddr, shmflg, pid, now_secs, 0, 0)
        }
    }

    /// Attach `shmid` into the inactive `space` with DAC enforcement.
    ///
    /// # Safety
    /// Same inactive-root / sole-hart contract as `shmat`.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn shmat_with_cred(
        &mut self,
        space: &mut UserAddressSpace<'pool, 'storage>,
        attaches: &mut Vec<ShmAttach>,
        shmid: i32,
        shmaddr: usize,
        shmflg: i32,
        pid: i32,
        now_secs: i64,
        euid: u32,
        egid: u32,
    ) -> Result<usize, i64> {
        if shmflg & !(SHM_RDONLY | SHM_RND | SHM_REMAP | SHM_EXEC) != 0 {
            return Err(EINVAL);
        }
        let seg_idx = self
            .segments
            .iter()
            .position(|s| s.id == shmid)
            .ok_or(EINVAL)?;
        let want = if shmflg & SHM_RDONLY != 0 {
            0o444
        } else {
            0o666
        };
        if !self.segments[seg_idx].dac_allows(euid, egid, want) {
            return Err(EACCES);
        }
        let size_bytes = self.segments[seg_idx].rounded_bytes();
        let replace = shmflg & SHM_REMAP != 0;
        if replace && shmaddr == 0 {
            return Err(EINVAL);
        }
        let addr = if shmaddr == 0 {
            space.find_mapping(0, size_bytes).map_err(vm_errno)?
        } else if shmflg & SHM_RND != 0 {
            shmaddr & !(PAGE_SIZE - 1)
        } else if !shmaddr.is_multiple_of(PAGE_SIZE) {
            return Err(EINVAL);
        } else {
            shmaddr
        };
        let permissions = Permissions {
            read: true,
            write: shmflg & SHM_RDONLY == 0,
            execute: shmflg & SHM_EXEC != 0,
            user: true,
            device: false,
        };
        attaches.try_reserve(1).map_err(|_| ENOMEM)?;
        // SAFETY: forwarded from caller's inactive-root contract.
        unsafe {
            space
                .map_shared_frames(addr, &self.segments[seg_idx].pages, permissions, replace)
                .map_err(vm_errno)?;
        }
        attaches.push(ShmAttach {
            shmid,
            addr,
            size_bytes,
        });
        let seg = &mut self.segments[seg_idx];
        seg.nattch += 1;
        seg.atime = now_secs;
        seg.lpid = pid;
        Ok(addr)
    }

    /// Detach the SysV segment mapped at `shmaddr` from the inactive `space`.
    ///
    /// # Safety
    /// Same inactive-root / sole-hart contract as `UserAddressSpace::unmap_region`.
    pub unsafe fn shmdt(
        &mut self,
        space: &mut UserAddressSpace<'pool, 'storage>,
        attaches: &mut Vec<ShmAttach>,
        shmaddr: usize,
        pid: i32,
        now_secs: i64,
    ) -> Result<(), i64> {
        let pos = attaches
            .iter()
            .position(|a| a.addr == shmaddr)
            .ok_or(EINVAL)?;
        let attach = attaches[pos];
        // SAFETY: forwarded from caller's inactive-root contract.
        unsafe {
            space
                .unmap_region(attach.addr, attach.size_bytes)
                .map_err(vm_errno)?;
        }
        attaches.swap_remove(pos);
        self.decrement_attach(attach.shmid, pid, now_secs);
        Ok(())
    }

    pub fn shmctl(
        &mut self,
        space: &mut UserAddressSpace<'pool, 'storage>,
        shmid: i32,
        cmd: i32,
        buf: usize,
        now_secs: i64,
    ) -> Result<(), i64> {
        self.shmctl_with_cred(space, shmid, cmd, buf, now_secs, 0, 0)
            .map(|_| ())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn shmctl_with_cred(
        &mut self,
        space: &mut UserAddressSpace<'pool, 'storage>,
        shmid: i32,
        cmd: i32,
        buf: usize,
        now_secs: i64,
        euid: u32,
        egid: u32,
    ) -> Result<i64, i64> {
        let base_cmd = cmd & !IPC_64;
        if base_cmd == 3 {
            // IPC_INFO: struct shminfo (6 * u64 = 48 bytes).
            if buf == 0 {
                return Err(EFAULT);
            }
            let mut info = [0u8; 48];
            let shmmax = crate::fs::procfs::shmmax() as u64;
            info[0..8].copy_from_slice(&shmmax.to_le_bytes()); // shmmax
            info[8..16].copy_from_slice(&(1u64).to_le_bytes()); // shmmin
            info[16..24].copy_from_slice(&(MAX_SHM_SEGMENTS as u64).to_le_bytes()); // shmmni
            info[24..32].copy_from_slice(&(MAX_SHM_SEGMENTS as u64).to_le_bytes()); // shmseg
            info[32..40].copy_from_slice(&(4096u64).to_le_bytes()); // shmall
            space.copy_to_user(buf, &info).map_err(|_| EFAULT)?;
            return Ok(self.segments.len().saturating_sub(1) as i64);
        }
        if base_cmd == 14 {
            // SHM_INFO: struct shm_info (48 bytes on LP64).
            if buf == 0 {
                return Err(EFAULT);
            }
            let mut info = [0u8; 48];
            let used_ids = self.segments.len() as i32;
            let total_pages: u64 = self.segments.iter().map(|s| s.pages.len() as u64).sum();
            info[0..4].copy_from_slice(&used_ids.to_le_bytes());
            info[8..16].copy_from_slice(&total_pages.to_le_bytes()); // shm_tot
            info[16..24].copy_from_slice(&total_pages.to_le_bytes()); // shm_rss
            space.copy_to_user(buf, &info).map_err(|_| EFAULT)?;
            return Ok(self.segments.len().saturating_sub(1) as i64);
        }
        if base_cmd == 13 || base_cmd == 15 {
            // SHM_STAT (13) / SHM_STAT_ANY (15): shmid is index into segments.
            if shmid < 0 || (shmid as usize) >= self.segments.len() {
                return Err(EINVAL);
            }
            let seg = &self.segments[shmid as usize];
            if base_cmd == 13 && !seg.dac_allows(euid, egid, 0o444) {
                return Err(EACCES);
            }
            if buf == 0 {
                return Err(EFAULT);
            }
            let raw = seg.to_shmid64_ds();
            space
                .check_writable(buf, SHMID64_DS_SIZE)
                .map_err(|_| EFAULT)?;
            space.copy_to_user(buf, &raw).map_err(|_| EFAULT)?;
            return Ok(i64::from(seg.id));
        }
        let seg_idx = self
            .segments
            .iter()
            .position(|s| s.id == shmid)
            .ok_or(EINVAL)?;
        match base_cmd {
            IPC_RMID => {
                let seg = &mut self.segments[seg_idx];
                if euid != 0 && euid != seg.uid && euid != seg.cuid {
                    return Err(EPERM);
                }
                seg.removed = true;
                seg.key = None;
                if seg.nattch == 0 {
                    self.segments.swap_remove(seg_idx);
                }
                Ok(0)
            }
            IPC_STAT => {
                if !self.segments[seg_idx].dac_allows(euid, egid, 0o444) {
                    return Err(EACCES);
                }
                if buf == 0 {
                    return Err(EFAULT);
                }
                let raw = self.segments[seg_idx].to_shmid64_ds();
                space
                    .check_writable(buf, SHMID64_DS_SIZE)
                    .map_err(|_| EFAULT)?;
                space.copy_to_user(buf, &raw).map_err(|_| EFAULT)?;
                Ok(0)
            }
            IPC_SET => {
                if buf == 0 {
                    return Err(EFAULT);
                }
                let mut raw = [0u8; SHMID64_DS_SIZE];
                space
                    .check_readable(buf, SHMID64_DS_SIZE)
                    .map_err(|_| EFAULT)?;
                space.copy_from_user(buf, &mut raw).map_err(|_| EFAULT)?;
                let seg = &mut self.segments[seg_idx];
                if euid != 0 && euid != seg.uid && euid != seg.cuid {
                    return Err(EPERM);
                }
                seg.uid = u32::from_le_bytes(raw[4..8].try_into().unwrap());
                seg.gid = u32::from_le_bytes(raw[8..12].try_into().unwrap());
                let mode = u32::from_le_bytes(raw[20..24].try_into().unwrap());
                seg.mode = (seg.mode & SHM_LOCKED) | (mode & 0o777);
                seg.ctime = now_secs;
                Ok(0)
            }
            SHM_LOCK => {
                if euid != 0 {
                    return Err(EPERM);
                }
                self.segments[seg_idx].mode |= SHM_LOCKED;
                Ok(0)
            }
            SHM_UNLOCK => {
                if euid != 0 {
                    return Err(EPERM);
                }
                self.segments[seg_idx].mode &= !SHM_LOCKED;
                Ok(0)
            }
            _ => Err(EINVAL),
        }
    }

    /// Increment attachment counts for a child process after `fork` commits.
    pub fn record_fork_attaches(&mut self, child_attaches: &[ShmAttach]) {
        for attach in child_attaches {
            if let Some(seg) = self.segments.iter_mut().find(|s| s.id == attach.shmid) {
                seg.nattch += 1;
            }
        }
    }

    /// Release all SysV attachments held by an exiting or `execve`-ing process.
    pub fn detach_all(&mut self, attaches: &mut Vec<ShmAttach>, pid: i32, now_secs: i64) {
        for attach in attaches.drain(..) {
            self.decrement_attach(attach.shmid, pid, now_secs);
        }
    }

    fn decrement_attach(&mut self, shmid: i32, pid: i32, now_secs: i64) {
        if let Some(idx) = self.segments.iter().position(|s| s.id == shmid) {
            let seg = &mut self.segments[idx];
            seg.nattch = seg.nattch.saturating_sub(1);
            seg.dtime = now_secs;
            seg.lpid = pid;
            if seg.removed && seg.nattch == 0 {
                self.segments.swap_remove(idx);
            }
        }
    }
}

fn vm_errno(error: UserError) -> i64 {
    match error {
        UserError::NoFrames | UserError::OutOfMemory => ENOMEM,
        _ => EINVAL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::{Region, Regions};
    use crate::mm::FrameAllocator;
    use core::alloc::Layout;

    #[test]
    fn shmget_keys_limits_and_rmid_reclaim_frames() {
        let layout = Layout::from_size_align(64 * PAGE_SIZE, PAGE_SIZE).unwrap();
        // SAFETY: aligned host allocation released via dealloc at test end.
        let ptr = unsafe { std::alloc::alloc_zeroed(layout) };
        let base = ptr as usize;
        let mut regions = Regions::default();
        regions
            .push(Region {
                start: base,
                end: base + 64 * PAGE_SIZE,
            })
            .unwrap();
        let mut bitmap = [0u64; 1];
        let pool = FramePool::new(FrameAllocator::new(regions, &mut bitmap).unwrap());
        // SAFETY: host test memory is identity-addressed within `[base, base + 64*PAGE_SIZE)`.
        let ram = unsafe { IdentityRam::new() };
        let free_before = pool.free_frames();

        let mut table = ShmTable::new();
        assert_eq!(
            table.shmget(&pool, ram, IPC_PRIVATE, 0, IPC_CREAT | 0o600, 2, 10),
            Err(EINVAL)
        );
        assert_eq!(
            table.shmget(&pool, ram, 42, 4096, 0o600, 2, 10),
            Err(ENOENT)
        );

        let id1 = table
            .shmget(&pool, ram, 42, 5000, IPC_CREAT | 0o600, 2, 100)
            .unwrap();
        assert_eq!(pool.free_frames(), free_before - 2);
        assert_eq!(
            table.shmget(&pool, ram, 42, 5000, IPC_CREAT | IPC_EXCL | 0o600, 2, 100),
            Err(EEXIST)
        );
        assert_eq!(table.shmget(&pool, ram, 42, 5001, 0, 2, 100), Err(EINVAL));
        assert_eq!(table.shmget(&pool, ram, 42, 4096, 0, 2, 100), Ok(id1));

        let ds = table.segments[0].to_shmid64_ds();
        assert_eq!(ds.len(), 112);
        assert_eq!(i32::from_le_bytes(ds[0..4].try_into().unwrap()), 42);
        assert_eq!(u64::from_le_bytes(ds[48..56].try_into().unwrap()), 5000);
        assert_eq!(i64::from_le_bytes(ds[72..80].try_into().unwrap()), 100);
        assert_eq!(i32::from_le_bytes(ds[80..84].try_into().unwrap()), 2);

        // Simulate attach + fork + RMID + detach_all.
        let mut parent_attaches = alloc::vec![ShmAttach {
            shmid: id1,
            addr: 0x3000_0000,
            size_bytes: 2 * PAGE_SIZE,
        }];
        table.segments[0].nattch = 1;
        let mut child_attaches = parent_attaches.clone();
        table.record_fork_attaches(&child_attaches);
        assert_eq!(table.segments[0].nattch, 2);

        // Marking IPC_RMID while attached keeps frames alive and unlinks key.
        table.segments[0].removed = true;
        table.segments[0].key = None;
        assert_eq!(table.shmget(&pool, ram, 42, 4096, 0, 2, 101), Err(ENOENT));
        assert_eq!(pool.free_frames(), free_before - 2);

        table.detach_all(&mut child_attaches, 3, 102);
        assert_eq!(table.segments.len(), 1);
        assert_eq!(pool.free_frames(), free_before - 2);

        table.detach_all(&mut parent_attaches, 2, 103);
        assert!(table.segments.is_empty());
        assert_eq!(pool.free_frames(), free_before);

        drop(table);
        drop(pool);
        // SAFETY: all OwnedFrames were returned to `pool`; deallocate backing.
        unsafe { std::alloc::dealloc(ptr, layout) };
    }
}
