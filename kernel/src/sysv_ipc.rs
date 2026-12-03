//! Family-scoped System V message queues (`msgget`, `msgsnd`, `msgrcv`, `msgctl`)
//! and semaphores (`semget`, `semop`, `semtimedop`, `semctl`).
//!
//! ABI constants and 64-bit LP64 `msqid64_ds` / `semid64_ds` layouts follow
//! Linux v6.12 `uapi/asm-generic/{ipcbuf,msgbuf,sembuf}.h` (shared by RV64 and
//! LA64). All storage is bounded and owned by the process `Family`, so every
//! queue and semaphore set is reclaimed cleanly on `Family::drop`.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use crate::mm::user::UserAddressSpace;

pub const IPC_PRIVATE: i32 = 0;
pub const IPC_CREAT: i32 = 0o1000;
pub const IPC_EXCL: i32 = 0o2000;
pub const IPC_NOWAIT: i32 = 0o4000;
pub const MSG_NOERROR: i32 = 0o10000;
pub const MSG_EXCEPT: i32 = 0o20000;

pub const IPC_RMID: i32 = 0;
pub const IPC_SET: i32 = 1;
pub const IPC_STAT: i32 = 2;
pub const IPC_INFO: i32 = 3;
const IPC_64: i32 = 0x100;

pub const MSG_STAT: i32 = 11;
pub const MSG_INFO: i32 = 12;

pub const GETPID: i32 = 11;
pub const GETVAL: i32 = 12;
pub const GETALL: i32 = 13;
pub const GETNCNT: i32 = 14;
pub const GETZCNT: i32 = 15;
pub const SETVAL: i32 = 16;
pub const SETALL: i32 = 17;
pub const SEM_STAT: i32 = 18;
pub const SEM_INFO: i32 = 19;

const MAX_MSG_QUEUES: usize = 64;
const DEFAULT_MSG_QBYTES: usize = 16384;
const MAX_MSG_SIZE: usize = 8192;
const MSQID64_DS_SIZE: usize = 120;

const MAX_SEM_SETS: usize = 64;
const MAX_SEMS_PER_SET: usize = 256;
const SEMVMX: i32 = 32767;
const SEMID64_DS_SIZE: usize = 88;

const EPERM: i64 = -1;
const ENOENT: i64 = -2;
const E2BIG: i64 = -7;
const EAGAIN: i64 = -11;
const ENOMEM: i64 = -12;
const EACCES: i64 = -13;
const EFAULT: i64 = -14;
const EEXIST: i64 = -17;
const EINVAL: i64 = -22;
const ENOSPC: i64 = -28;
const ERANGE: i64 = -34;
const ENOMSG: i64 = -42;
const EIDRM: i64 = -43;
const EFBIG: i64 = -27;

struct MsgItem {
    mtype: i64,
    data: Vec<u8>,
}

struct MsgQueue {
    id: i32,
    key: Option<i32>,
    uid: u32,
    gid: u32,
    cuid: u32,
    cgid: u32,
    mode: u32,
    qbytes: usize,
    cbytes: usize,
    stime: i64,
    rtime: i64,
    ctime: i64,
    lspid: i32,
    lrpid: i32,
    messages: VecDeque<MsgItem>,
}

impl MsgQueue {
    fn to_msqid64_ds(&self) -> [u8; MSQID64_DS_SIZE] {
        let mut out = [0u8; MSQID64_DS_SIZE];
        let key = self.key.unwrap_or(IPC_PRIVATE);
        out[0..4].copy_from_slice(&key.to_le_bytes());
        out[4..8].copy_from_slice(&self.uid.to_le_bytes());
        out[8..12].copy_from_slice(&self.gid.to_le_bytes());
        out[12..16].copy_from_slice(&self.cuid.to_le_bytes());
        out[16..20].copy_from_slice(&self.cgid.to_le_bytes());
        out[20..24].copy_from_slice(&(self.mode & 0o777).to_le_bytes());
        out[24..26].copy_from_slice(&(self.id as u16).to_le_bytes());
        out[48..56].copy_from_slice(&self.stime.to_le_bytes());
        out[56..64].copy_from_slice(&self.rtime.to_le_bytes());
        out[64..72].copy_from_slice(&self.ctime.to_le_bytes());
        out[72..80].copy_from_slice(&(self.cbytes as u64).to_le_bytes());
        out[80..88].copy_from_slice(&(self.messages.len() as u64).to_le_bytes());
        out[88..96].copy_from_slice(&(self.qbytes as u64).to_le_bytes());
        out[96..100].copy_from_slice(&self.lspid.to_le_bytes());
        out[100..104].copy_from_slice(&self.lrpid.to_le_bytes());
        out
    }
}

/// Outcome of a potentially blocking IPC operation (`msgsnd`/`msgrcv`/`semop`).
pub enum IpcOutcome {
    Done(i64),
    Block,
}

fn ipc_access(
    is_root: bool,
    euid: u32,
    egid: u32,
    uid: u32,
    gid: u32,
    mode: u32,
    need: u32,
) -> bool {
    if is_root {
        return true;
    }
    let shift = if euid == uid {
        6
    } else if egid == gid {
        3
    } else {
        0
    };
    let perm = (mode >> shift) & 7;
    (perm & need) == need
}

#[derive(Default)]
pub struct MsgTable {
    queues: Vec<MsgQueue>,
    next_id: i32,
}

impl MsgTable {
    pub fn new() -> Self {
        Self {
            queues: Vec::new(),
            next_id: 1,
        }
    }

    pub fn msgget(&mut self, key: i32, msgflg: i32, uid: u32, gid: u32, now: i64) -> i64 {
        let mode = (msgflg as u32) & 0o777;
        if key != IPC_PRIVATE {
            if let Some(q) = self.queues.iter().find(|q| q.key == Some(key)) {
                if (msgflg & IPC_CREAT != 0) && (msgflg & IPC_EXCL != 0) {
                    return EEXIST;
                }
                let need = ((mode & 0o400) >> 6) | ((mode & 0o200) >> 6);
                if !ipc_access(uid == 0, uid, gid, q.uid, q.gid, q.mode, need) {
                    return EACCES;
                }
                return i64::from(q.id);
            }
            if msgflg & IPC_CREAT == 0 {
                return ENOENT;
            }
        }
        if self.queues.len() >= MAX_MSG_QUEUES {
            return ENOSPC;
        }
        if self.queues.try_reserve(1).is_err() {
            return ENOMEM;
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.queues.push(MsgQueue {
            id,
            key: (key != IPC_PRIVATE).then_some(key),
            uid,
            gid,
            cuid: uid,
            cgid: gid,
            mode,
            qbytes: DEFAULT_MSG_QBYTES,
            cbytes: 0,
            stime: 0,
            rtime: 0,
            ctime: now,
            lspid: 0,
            lrpid: 0,
            messages: VecDeque::new(),
        });
        i64::from(id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn msgsnd(
        &mut self,
        msqid: i32,
        msgp: usize,
        msgsz: usize,
        msgflg: i32,
        pid: i32,
        uid: u32,
        gid: u32,
        now: i64,
        space: &mut UserAddressSpace<'_, '_>,
    ) -> IpcOutcome {
        if (msgsz as isize) < 0 || msgsz > MAX_MSG_SIZE {
            return IpcOutcome::Done(EINVAL);
        }
        if msqid < 0 {
            return IpcOutcome::Done(EINVAL);
        }
        let Some(idx) = self.queues.iter().position(|q| q.id == msqid) else {
            return IpcOutcome::Done(EINVAL);
        };
        if !ipc_access(
            uid == 0,
            uid,
            gid,
            self.queues[idx].uid,
            self.queues[idx].gid,
            self.queues[idx].mode,
            2,
        ) {
            return IpcOutcome::Done(EACCES);
        }
        let mut mtype_raw = [0u8; 8];
        if space.check_readable(msgp, 8 + msgsz).is_err()
            || space.copy_from_user(msgp, &mut mtype_raw).is_err()
        {
            return IpcOutcome::Done(EFAULT);
        }
        let mtype = i64::from_le_bytes(mtype_raw);
        if mtype < 1 {
            return IpcOutcome::Done(EINVAL);
        }
        let q = &mut self.queues[idx];
        if q.cbytes.saturating_add(msgsz) > q.qbytes {
            if msgflg & IPC_NOWAIT != 0 {
                return IpcOutcome::Done(EAGAIN);
            }
            return IpcOutcome::Block;
        }
        let mut data = Vec::new();
        if data.try_reserve_exact(msgsz).is_err() {
            return IpcOutcome::Done(ENOMEM);
        }
        data.resize(msgsz, 0);
        if msgsz > 0 && space.copy_from_user(msgp + 8, &mut data).is_err() {
            return IpcOutcome::Done(EFAULT);
        }
        if q.messages.try_reserve(1).is_err() {
            return IpcOutcome::Done(ENOMEM);
        }
        q.cbytes += msgsz;
        q.stime = now;
        q.lspid = pid;
        q.messages.push_back(MsgItem { mtype, data });
        IpcOutcome::Done(0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn msgrcv(
        &mut self,
        msqid: i32,
        msgp: usize,
        msgsz: usize,
        msgtyp: i64,
        msgflg: i32,
        pid: i32,
        uid: u32,
        gid: u32,
        now: i64,
        space: &mut UserAddressSpace<'_, '_>,
    ) -> IpcOutcome {
        if (msgsz as isize) < 0 {
            return IpcOutcome::Done(EINVAL);
        }
        if msqid < 0 {
            return IpcOutcome::Done(EINVAL);
        }
        let Some(idx) = self.queues.iter().position(|q| q.id == msqid) else {
            return IpcOutcome::Done(EINVAL);
        };
        if !ipc_access(
            uid == 0,
            uid,
            gid,
            self.queues[idx].uid,
            self.queues[idx].gid,
            self.queues[idx].mode,
            4,
        ) {
            return IpcOutcome::Done(EACCES);
        }
        const MSG_COPY: i32 = 0o40000;
        let is_copy = msgflg & MSG_COPY != 0;
        if is_copy && (msgflg & IPC_NOWAIT == 0 || msgflg & MSG_EXCEPT != 0 || msgtyp < 0) {
            return IpcOutcome::Done(EINVAL);
        }
        let q = &mut self.queues[idx];
        let found = if is_copy {
            let pos = msgtyp as usize;
            (pos < q.messages.len()).then_some(pos)
        } else if msgtyp == 0 {
            if q.messages.is_empty() {
                None
            } else {
                Some(0)
            }
        } else if msgtyp > 0 {
            if msgflg & MSG_EXCEPT != 0 {
                q.messages.iter().position(|m| m.mtype != msgtyp)
            } else {
                q.messages.iter().position(|m| m.mtype == msgtyp)
            }
        } else {
            let bound = msgtyp.saturating_neg();
            q.messages
                .iter()
                .enumerate()
                .filter(|(_, m)| m.mtype <= bound)
                .min_by_key(|(_, m)| m.mtype)
                .map(|(i, _)| i)
        };
        let Some(pos) = found else {
            if msgflg & IPC_NOWAIT != 0 {
                return IpcOutcome::Done(ENOMSG);
            }
            return IpcOutcome::Block;
        };
        let msg_len = q.messages[pos].data.len();
        if msg_len > msgsz && (msgflg & MSG_NOERROR == 0) {
            return IpcOutcome::Done(E2BIG);
        }
        let copy_len = msg_len.min(msgsz);
        if space.check_writable(msgp, 8 + copy_len).is_err() {
            return IpcOutcome::Done(EFAULT);
        }
        if is_copy {
            let item = &q.messages[pos];
            if space.copy_to_user(msgp, &item.mtype.to_le_bytes()).is_err()
                || space
                    .copy_to_user(msgp + 8, &item.data[..copy_len])
                    .is_err()
            {
                return IpcOutcome::Done(EFAULT);
            }
            return IpcOutcome::Done(copy_len as i64);
        }
        let item = q.messages.remove(pos).unwrap();
        q.cbytes = q.cbytes.saturating_sub(item.data.len());
        q.rtime = now;
        q.lrpid = pid;
        if space.copy_to_user(msgp, &item.mtype.to_le_bytes()).is_err()
            || (copy_len > 0
                && space
                    .copy_to_user(msgp + 8, &item.data[..copy_len])
                    .is_err())
        {
            return IpcOutcome::Done(EFAULT);
        }
        IpcOutcome::Done(copy_len as i64)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn msgctl(
        &mut self,
        msqid: i32,
        cmd: i32,
        buf: usize,
        is_root: bool,
        euid: u32,
        now: i64,
        space: &mut UserAddressSpace<'_, '_>,
    ) -> i64 {
        let base_cmd = cmd & !IPC_64;
        if base_cmd == IPC_INFO || base_cmd == MSG_INFO {
            if buf == 0 || space.check_writable(buf, 32).is_err() {
                return EFAULT;
            }
            let info: [i32; 8] = [
                16,
                2048,
                MAX_MSG_SIZE as i32,
                DEFAULT_MSG_QBYTES as i32,
                MAX_MSG_QUEUES as i32,
                16,
                2048,
                16384,
            ];
            let mut raw = [0u8; 32];
            for (i, v) in info.iter().enumerate() {
                raw[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
            }
            if space.copy_to_user(buf, &raw).is_err() {
                return EFAULT;
            }
            return self.queues.len().saturating_sub(1) as i64;
        }
        if msqid < 0 {
            return EINVAL;
        }
        let pos = if base_cmd == MSG_STAT {
            let idx = msqid as usize;
            if idx < self.queues.len() {
                Some(idx)
            } else {
                None
            }
        } else {
            self.queues.iter().position(|q| q.id == msqid)
        };
        let Some(idx) = pos else {
            return EINVAL;
        };
        match base_cmd {
            IPC_STAT | MSG_STAT => {
                if !ipc_access(
                    is_root,
                    euid,
                    0,
                    self.queues[idx].uid,
                    self.queues[idx].gid,
                    self.queues[idx].mode,
                    4,
                ) {
                    return EACCES;
                }
                if buf == 0 {
                    return EFAULT;
                }
                let raw = self.queues[idx].to_msqid64_ds();
                let ret = if base_cmd == MSG_STAT {
                    i64::from(self.queues[idx].id)
                } else {
                    0
                };
                if space.check_writable(buf, MSQID64_DS_SIZE).is_err()
                    || space.copy_to_user(buf, &raw).is_err()
                {
                    return EFAULT;
                }
                ret
            }
            IPC_SET => {
                let q = &mut self.queues[idx];
                if !is_root && euid != q.uid && euid != q.cuid {
                    return EPERM;
                }
                if buf == 0 {
                    return EFAULT;
                }
                let mut raw = [0u8; MSQID64_DS_SIZE];
                if space.check_readable(buf, MSQID64_DS_SIZE).is_err()
                    || space.copy_from_user(buf, &mut raw).is_err()
                {
                    return EFAULT;
                }
                let new_uid = u32::from_le_bytes(raw[4..8].try_into().unwrap());
                let new_gid = u32::from_le_bytes(raw[8..12].try_into().unwrap());
                let new_mode = u32::from_le_bytes(raw[20..24].try_into().unwrap()) & 0o777;
                let new_qbytes = u64::from_le_bytes(raw[88..96].try_into().unwrap()) as usize;
                if new_qbytes > DEFAULT_MSG_QBYTES && !is_root {
                    return EPERM;
                }
                q.uid = new_uid;
                q.gid = new_gid;
                q.mode = new_mode;
                q.qbytes = new_qbytes.min(1024 * 1024);
                q.ctime = now;
                0
            }
            IPC_RMID => {
                let q = &self.queues[idx];
                if !is_root && euid != q.uid && euid != q.cuid {
                    return EPERM;
                }
                self.queues.remove(idx);
                0
            }
            _ => EINVAL,
        }
    }
}

struct SemEntry {
    val: i32,
    pid: i32,
}

struct SemSet {
    id: i32,
    key: Option<i32>,
    uid: u32,
    gid: u32,
    cuid: u32,
    cgid: u32,
    mode: u32,
    otime: i64,
    ctime: i64,
    sems: Vec<SemEntry>,
}

impl SemSet {
    fn to_semid64_ds(&self) -> [u8; SEMID64_DS_SIZE] {
        let mut out = [0u8; SEMID64_DS_SIZE];
        let key = self.key.unwrap_or(IPC_PRIVATE);
        out[0..4].copy_from_slice(&key.to_le_bytes());
        out[4..8].copy_from_slice(&self.uid.to_le_bytes());
        out[8..12].copy_from_slice(&self.gid.to_le_bytes());
        out[12..16].copy_from_slice(&self.cuid.to_le_bytes());
        out[16..20].copy_from_slice(&self.cgid.to_le_bytes());
        out[20..24].copy_from_slice(&(self.mode & 0o777).to_le_bytes());
        out[24..26].copy_from_slice(&(self.id as u16).to_le_bytes());
        out[48..56].copy_from_slice(&self.otime.to_le_bytes());
        out[56..64].copy_from_slice(&self.ctime.to_le_bytes());
        out[64..72].copy_from_slice(&(self.sems.len() as u64).to_le_bytes());
        out
    }
}

#[derive(Default)]
pub struct SemTable {
    sets: Vec<SemSet>,
    next_id: i32,
}

impl SemTable {
    pub fn new() -> Self {
        Self {
            sets: Vec::new(),
            next_id: 1,
        }
    }

    pub fn semget(
        &mut self,
        key: i32,
        nsems: i32,
        semflg: i32,
        uid: u32,
        gid: u32,
        now: i64,
    ) -> i64 {
        if nsems < 0 || (nsems as usize) > MAX_SEMS_PER_SET {
            return EINVAL;
        }
        let mode = (semflg as u32) & 0o777;
        if key != IPC_PRIVATE {
            if let Some(s) = self.sets.iter().find(|s| s.key == Some(key)) {
                if (semflg & IPC_CREAT != 0) && (semflg & IPC_EXCL != 0) {
                    return EEXIST;
                }
                if (nsems as usize) > s.sems.len() {
                    return EINVAL;
                }
                let need = ((mode & 0o400) >> 6) | ((mode & 0o200) >> 6);
                if !ipc_access(uid == 0, uid, gid, s.uid, s.gid, s.mode, need) {
                    return EACCES;
                }
                return i64::from(s.id);
            }
            if semflg & IPC_CREAT == 0 {
                return ENOENT;
            }
        }
        if nsems == 0 {
            return EINVAL;
        }
        if self.sets.len() >= MAX_SEM_SETS {
            return ENOSPC;
        }
        let mut sems = Vec::new();
        if sems.try_reserve_exact(nsems as usize).is_err() || self.sets.try_reserve(1).is_err() {
            return ENOMEM;
        }
        for _ in 0..nsems {
            sems.push(SemEntry { val: 0, pid: 0 });
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.sets.push(SemSet {
            id,
            key: (key != IPC_PRIVATE).then_some(key),
            uid,
            gid,
            cuid: uid,
            cgid: gid,
            mode,
            otime: 0,
            ctime: now,
            sems,
        });
        i64::from(id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn semop(
        &mut self,
        semid: i32,
        sops_ptr: usize,
        nsops: usize,
        pid: i32,
        uid: u32,
        gid: u32,
        now: i64,
        space: &mut UserAddressSpace<'_, '_>,
    ) -> IpcOutcome {
        if nsops == 0 {
            return IpcOutcome::Done(EINVAL);
        }
        if nsops > 500 {
            return IpcOutcome::Done(E2BIG);
        }
        if semid < 0 {
            return IpcOutcome::Done(EINVAL);
        }
        let Some(idx) = self.sets.iter().position(|s| s.id == semid) else {
            return IpcOutcome::Done(EINVAL);
        };
        let bytes = nsops * 6;
        if space.check_readable(sops_ptr, bytes).is_err() {
            return IpcOutcome::Done(EFAULT);
        }
        let mut ops = Vec::new();
        if ops.try_reserve_exact(nsops).is_err() {
            return IpcOutcome::Done(ENOMEM);
        }
        for i in 0..nsops {
            let mut raw = [0u8; 6];
            if space.copy_from_user(sops_ptr + i * 6, &mut raw).is_err() {
                return IpcOutcome::Done(EFAULT);
            }
            let num = u16::from_le_bytes(raw[0..2].try_into().unwrap()) as usize;
            let op = i16::from_le_bytes(raw[2..4].try_into().unwrap()) as i32;
            let flg = i16::from_le_bytes(raw[4..6].try_into().unwrap()) as i32;
            ops.push((num, op, flg));
        }
        let need_perm = if ops.iter().any(|&(_, op, _)| op != 0) {
            2
        } else {
            4
        };
        if !ipc_access(
            uid == 0,
            uid,
            gid,
            self.sets[idx].uid,
            self.sets[idx].gid,
            self.sets[idx].mode,
            need_perm,
        ) {
            return IpcOutcome::Done(EACCES);
        }
        let set = &mut self.sets[idx];
        let mut trial = Vec::new();
        if trial.try_reserve_exact(set.sems.len()).is_err() {
            return IpcOutcome::Done(ENOMEM);
        }
        for s in &set.sems {
            trial.push(s.val);
        }
        for &(num, op, flg) in &ops {
            if num >= trial.len() {
                return IpcOutcome::Done(EFBIG);
            }
            if op == 0 {
                if trial[num] != 0 {
                    return if flg & IPC_NOWAIT != 0 {
                        IpcOutcome::Done(EAGAIN)
                    } else {
                        IpcOutcome::Block
                    };
                }
            } else if op > 0 {
                let next = trial[num] + op;
                if next > SEMVMX {
                    return IpcOutcome::Done(ERANGE);
                }
                trial[num] = next;
            } else {
                let next = trial[num] + op;
                if next < 0 {
                    return if flg & IPC_NOWAIT != 0 {
                        IpcOutcome::Done(EAGAIN)
                    } else {
                        IpcOutcome::Block
                    };
                }
                trial[num] = next;
            }
        }
        for (s, val) in set.sems.iter_mut().zip(trial.into_iter()) {
            if s.val != val {
                s.val = val;
                s.pid = pid;
            }
        }
        set.otime = now;
        IpcOutcome::Done(0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn semctl(
        &mut self,
        semid: i32,
        semnum: i32,
        cmd: i32,
        arg: usize,
        is_root: bool,
        euid: u32,
        pid: i32,
        now: i64,
        space: &mut UserAddressSpace<'_, '_>,
    ) -> i64 {
        let base_cmd = cmd & !IPC_64;
        if base_cmd == IPC_INFO || base_cmd == SEM_INFO {
            if arg == 0 || space.check_writable(arg, 40).is_err() {
                return EFAULT;
            }
            let info: [i32; 10] = [
                MAX_SEM_SETS as i32,
                MAX_SEM_SETS as i32,
                (MAX_SEM_SETS * MAX_SEMS_PER_SET) as i32,
                MAX_SEMS_PER_SET as i32,
                MAX_SEMS_PER_SET as i32,
                500,
                500,
                32,
                SEMVMX,
                SEMVMX,
            ];
            let mut raw = [0u8; 40];
            for (i, v) in info.iter().enumerate() {
                raw[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
            }
            if space.copy_to_user(arg, &raw).is_err() {
                return EFAULT;
            }
            return self.sets.len().saturating_sub(1) as i64;
        }
        if semid < 0 {
            return EINVAL;
        }
        let pos = if base_cmd == SEM_STAT {
            let idx = semid as usize;
            if idx < self.sets.len() {
                Some(idx)
            } else {
                None
            }
        } else {
            self.sets.iter().position(|s| s.id == semid)
        };
        let Some(idx) = pos else {
            return EINVAL;
        };
        match base_cmd {
            IPC_STAT | SEM_STAT => {
                if !ipc_access(
                    is_root,
                    euid,
                    0,
                    self.sets[idx].uid,
                    self.sets[idx].gid,
                    self.sets[idx].mode,
                    4,
                ) {
                    return EACCES;
                }
                if arg == 0 {
                    return EFAULT;
                }
                let raw = self.sets[idx].to_semid64_ds();
                let ret = if base_cmd == SEM_STAT {
                    i64::from(self.sets[idx].id)
                } else {
                    0
                };
                if space.check_writable(arg, SEMID64_DS_SIZE).is_err()
                    || space.copy_to_user(arg, &raw).is_err()
                {
                    return EFAULT;
                }
                ret
            }
            IPC_SET => {
                let s = &mut self.sets[idx];
                if !is_root && euid != s.uid && euid != s.cuid {
                    return EPERM;
                }
                if arg == 0 {
                    return EFAULT;
                }
                let mut raw = [0u8; SEMID64_DS_SIZE];
                if space.check_readable(arg, SEMID64_DS_SIZE).is_err()
                    || space.copy_from_user(arg, &mut raw).is_err()
                {
                    return EFAULT;
                }
                s.uid = u32::from_le_bytes(raw[4..8].try_into().unwrap());
                s.gid = u32::from_le_bytes(raw[8..12].try_into().unwrap());
                s.mode = u32::from_le_bytes(raw[20..24].try_into().unwrap()) & 0o777;
                s.ctime = now;
                0
            }
            IPC_RMID => {
                let s = &self.sets[idx];
                if !is_root && euid != s.uid && euid != s.cuid {
                    return EPERM;
                }
                self.sets.remove(idx);
                0
            }
            GETVAL | GETPID | GETNCNT | GETZCNT => {
                let s = &self.sets[idx];
                if semnum < 0 || (semnum as usize) >= s.sems.len() {
                    return EINVAL;
                }
                let entry = &s.sems[semnum as usize];
                match base_cmd {
                    GETVAL => i64::from(entry.val),
                    GETPID => i64::from(entry.pid),
                    _ => 0,
                }
            }
            SETVAL => {
                let s = &mut self.sets[idx];
                if !is_root && euid != s.uid && euid != s.cuid && (s.mode & 0o222 == 0) {
                    return EACCES;
                }
                if semnum < 0 || (semnum as usize) >= s.sems.len() {
                    return EINVAL;
                }
                let val = arg as u32 as i32;
                if !(0..=SEMVMX).contains(&val) {
                    return ERANGE;
                }
                s.sems[semnum as usize].val = val;
                s.sems[semnum as usize].pid = pid;
                s.ctime = now;
                0
            }
            GETALL => {
                let s = &self.sets[idx];
                let bytes = s.sems.len() * 2;
                if arg == 0 || space.check_writable(arg, bytes).is_err() {
                    return EFAULT;
                }
                for (i, entry) in s.sems.iter().enumerate() {
                    let v = entry.val as u16;
                    if space.copy_to_user(arg + i * 2, &v.to_le_bytes()).is_err() {
                        return EFAULT;
                    }
                }
                0
            }
            SETALL => {
                let s = &mut self.sets[idx];
                if !is_root && euid != s.uid && euid != s.cuid && (s.mode & 0o222 == 0) {
                    return EACCES;
                }
                let bytes = s.sems.len() * 2;
                if arg == 0 || space.check_readable(arg, bytes).is_err() {
                    return EFAULT;
                }
                let mut vals = Vec::new();
                if vals.try_reserve_exact(s.sems.len()).is_err() {
                    return ENOMEM;
                }
                for i in 0..s.sems.len() {
                    let mut raw = [0u8; 2];
                    if space.copy_from_user(arg + i * 2, &mut raw).is_err() {
                        return EFAULT;
                    }
                    let v = i32::from(u16::from_le_bytes(raw));
                    if v > SEMVMX {
                        return ERANGE;
                    }
                    vals.push(v);
                }
                for (entry, v) in s.sems.iter_mut().zip(vals.into_iter()) {
                    entry.val = v;
                    entry.pid = pid;
                }
                s.ctime = now;
                0
            }
            _ => EINVAL,
        }
    }

    pub fn has_id(&self, semid: i32) -> bool {
        self.sets.iter().any(|s| s.id == semid)
    }
}

impl MsgTable {
    pub fn has_id(&self, msqid: i32) -> bool {
        self.queues.iter().any(|q| q.id == msqid)
    }
}

pub fn removed_errno() -> i64 {
    EIDRM
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msgget_and_semget_keys_and_excl() {
        let mut mt = MsgTable::new();
        let q1 = mt.msgget(0x1234, IPC_CREAT | 0o600, 0, 0, 10);
        assert!(q1 > 0);
        assert_eq!(
            mt.msgget(0x1234, IPC_CREAT | IPC_EXCL | 0o600, 0, 0, 10),
            EEXIST
        );
        assert_eq!(mt.msgget(0x1234, 0, 0, 0, 10), q1);
        assert_eq!(mt.msgget(0x9999, 0, 0, 0, 10), ENOENT);

        let mut st = SemTable::new();
        let s1 = st.semget(0x5678, 4, IPC_CREAT | 0o600, 0, 0, 10);
        assert!(s1 > 0);
        assert_eq!(
            st.semget(0x5678, 4, IPC_CREAT | IPC_EXCL | 0o600, 0, 0, 10),
            EEXIST
        );
        assert_eq!(st.semget(0x5678, 5, 0, 0, 0, 10), EINVAL);
        assert_eq!(
            st.semget(IPC_PRIVATE, 0, IPC_CREAT | 0o600, 0, 0, 10),
            EINVAL
        );
    }
}
