//! Read-only kernel namespace for `/proc` snapshots and available device nodes.
//!
//! `/proc/meminfo` and `/proc/sys/kernel/pid_max` use bounded inline text.
//! Meminfo is formatted inline from the physical frame pool at the inactive
//! root boundary. Text/node storage is
//! inline; path resolution still uses fallible temporary Vec allocations.
//! No lower ext4 or RAMFS nodes are modified, and mutations inside
//! `/proc` return `ReadOnly` (`-EROFS`).

use crate::task::{MAX_LIVE_PROCESSES, MAX_PROCESS_ID};
use alloc::vec::Vec;
use core::fmt::{self, Write};

use super::{
    ext4_ro::FsError,
    metadata::{anonymous_device, Metadata, Timestamp},
    ramfs::Kind,
    vfs::{DeviceKind, Entry, FileSystem, Mount, Node, DEVICE_FS_MINOR, PROC_DEVICE_MINOR},
};

const PROC_ROOT_INODE: u64 = 1;
const MEMINFO_BUF_LEN: usize = 256;
const CPUINFO_BUF_LEN: usize = 96;
const PROC_STAT_BUF_LEN: usize = 96;
const PROC_SMAPS_BUF_LEN: usize = 256;
const PROC_STATUS_BUF_LEN: usize = 448;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcKey {
    pub pid: u32,
    /// Unique in the family. An open node cannot follow a reused PID.
    pub incarnation: usize,
}

#[derive(Clone, Copy)]
pub enum ProcState {
    Runnable,
    Sleeping,
    Zombie,
}

impl ProcState {
    fn letter(self) -> char {
        match self {
            Self::Runnable => 'R',
            Self::Sleeping => 'S',
            Self::Zombie => 'Z',
        }
    }
}

#[derive(Clone, Copy)]
pub struct ProcComm {
    bytes: [u8; 15],
    len: usize,
}

impl ProcComm {
    pub fn from_path(path: &[u8]) -> Self {
        let name = path
            .rsplit(|&b| b == b'/')
            .find(|name| !name.is_empty())
            .unwrap_or_default();
        Self::from_name(name)
    }

    pub fn from_name(name: &[u8]) -> Self {
        let mut bytes = [0; 15];
        let len = name.len().min(bytes.len());
        bytes[..len].copy_from_slice(&name[..len]);
        Self { bytes, len }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

#[derive(Clone, Copy)]
pub struct ProcTask {
    pub key: ProcKey,
    pub comm: ProcComm,
    pub state: ProcState,
    pub parent: u32,
    pub group: u32,
    pub session: u32,
    pub vm_kib: u64,
    pub rss_kib: u64,
    pub private_dirty_kib: u64,
    pub uid: [u32; 4],
    pub gid: [u32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcKind {
    Root,
    Meminfo,
    Version,
    Sys,
    Kernel,
    PidMax,
    Tainted,
    SysFs,
    PipeMaxSize,
    SysFsMqueue,
    QueuesMax,
    Cpuinfo,
    Mounts,
    Pid(ProcKey),
    Stat(ProcKey),
    Smaps(ProcKey),
    Status(ProcKey),
    Comm(ProcKey),
    TaskDir(ProcKey),
    TaskTid(ProcKey),
    TaskComm(ProcKey),
}

impl ProcKind {
    pub fn is_directory(self) -> bool {
        matches!(
            self,
            Self::Root
                | Self::Sys
                | Self::Kernel
                | Self::SysFs
                | Self::SysFsMqueue
                | Self::Pid(_)
                | Self::TaskDir(_)
                | Self::TaskTid(_)
        )
    }
    fn inode(self) -> u64 {
        match self {
            Self::Root => 1,
            Self::Meminfo => 2,
            Self::Sys => 3,
            Self::Kernel => 4,
            Self::PidMax => 5,
            Self::Cpuinfo => 6,
            Self::Mounts => 7,
            Self::Tainted => 8,
            Self::SysFs => 9,
            Self::PipeMaxSize => 10,
            Self::Version => 11,
            Self::SysFsMqueue => 12,
            Self::QueuesMax => 13,
            Self::Pid(key) => 16 + key.incarnation as u64 * 8,
            Self::Stat(key) => 17 + key.incarnation as u64 * 8,
            Self::Smaps(key) => 18 + key.incarnation as u64 * 8,
            Self::Status(key) => 19 + key.incarnation as u64 * 8,
            Self::Comm(key) => 20 + key.incarnation as u64 * 8,
            Self::TaskDir(key) => 21 + key.incarnation as u64 * 8,
            Self::TaskTid(key) => 22 + key.incarnation as u64 * 8,
            Self::TaskComm(key) => 23 + key.incarnation as u64 * 8,
        }
    }
    fn parent(self) -> Option<Self> {
        match self {
            Self::Root => None,
            Self::Meminfo
            | Self::Version
            | Self::Cpuinfo
            | Self::Mounts
            | Self::Sys
            | Self::Pid(_) => Some(Self::Root),
            Self::Kernel | Self::SysFs => Some(Self::Sys),
            Self::PidMax | Self::Tainted => Some(Self::Kernel),
            Self::PipeMaxSize | Self::SysFsMqueue => Some(Self::SysFs),
            Self::QueuesMax => Some(Self::SysFsMqueue),
            Self::Stat(key)
            | Self::Smaps(key)
            | Self::Status(key)
            | Self::Comm(key)
            | Self::TaskDir(key) => Some(Self::Pid(key)),
            Self::TaskTid(key) => Some(Self::TaskDir(key)),
            Self::TaskComm(key) => Some(Self::TaskTid(key)),
        }
    }
    fn children(self) -> &'static [(&'static [u8], Self)] {
        match self {
            Self::Root => &[
                (b"cpuinfo", Self::Cpuinfo),
                (b"meminfo", Self::Meminfo),
                (b"mounts", Self::Mounts),
                (b"sys", Self::Sys),
                (b"version", Self::Version),
            ],
            Self::Sys => &[(b"fs", Self::SysFs), (b"kernel", Self::Kernel)],
            Self::Kernel => &[(b"pid_max", Self::PidMax), (b"tainted", Self::Tainted)],
            Self::SysFs => &[
                (b"mqueue", Self::SysFsMqueue),
                (b"pipe-max-size", Self::PipeMaxSize),
            ],
            Self::SysFsMqueue => &[(b"queues_max", Self::QueuesMax)],
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemInfo {
    pub total_kib: u64,
    pub available_kib: u64,
}
impl MemInfo {
    pub fn from_pool(pool: &crate::mm::owned::FramePool<'_>) -> Self {
        const KIB_PER_FRAME: u64 = (crate::mm::FRAME_SIZE / 1024) as u64;
        Self {
            total_kib: pool.total_frames() as u64 * KIB_PER_FRAME,
            available_kib: pool.free_frames() as u64 * KIB_PER_FRAME,
        }
    }
}

/// Identity of the single logical CPU the kernel actually runs, with the
/// discovered counter frequency when available. No host/model claims.
#[derive(Clone, Copy)]
pub struct CpuInfo {
    pub architecture: &'static str,
    pub timebase_hz: Option<u64>,
}

struct FixedWriter<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl Write for FixedWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.write_bytes(s.as_bytes())
    }
}

impl FixedWriter<'_> {
    fn write_bytes(&mut self, bytes: &[u8]) -> fmt::Result {
        let next = self.len.checked_add(bytes.len()).ok_or(fmt::Error)?;
        if next > self.buf.len() {
            return Err(fmt::Error);
        }
        self.buf[self.len..next].copy_from_slice(bytes);
        self.len = next;
        Ok(())
    }
}

fn parse_pid(name: &[u8]) -> Option<u32> {
    if !matches!(name.first(), Some(b'1'..=b'9')) {
        return None;
    }
    let mut pid = 0u32;
    for &digit in name {
        if !digit.is_ascii_digit() {
            return None;
        }
        pid = pid.checked_mul(10)?.checked_add(u32::from(digit - b'0'))?;
        if pid > MAX_PROCESS_ID {
            return None;
        }
    }
    Some(pid)
}

fn format_meminfo(info: MemInfo) -> ([u8; MEMINFO_BUF_LEN], usize) {
    let mut buf = [0u8; MEMINFO_BUF_LEN];
    let mut writer = FixedWriter {
        buf: &mut buf,
        len: 0,
    };
    let free = info.available_kib.min(info.total_kib);
    let _ = writeln!(writer, "MemTotal:       {:8} kB", info.total_kib);
    let _ = writeln!(writer, "MemFree:        {free:8} kB");
    let _ = writeln!(writer, "MemAvailable:   {free:8} kB");
    let _ = writeln!(writer, "Buffers:               0 kB");
    let _ = writeln!(writer, "Cached:                0 kB");
    let _ = writeln!(writer, "SwapTotal:             0 kB");
    let _ = writeln!(writer, "SwapFree:              0 kB");
    let len = writer.len;
    (buf, len)
}

fn valid_path(path: &[u8]) -> Result<(), FsError> {
    if path.is_empty() || path[0] != b'/' || path.len() > 4096 || path.contains(&0) {
        return Err(FsError::InvalidPath("absolute bounded proc path"));
    }
    Ok(())
}

fn split_parent(path: &[u8]) -> Result<(&[u8], &[u8]), FsError> {
    valid_path(path)?;
    let split = path
        .iter()
        .rposition(|&b| b == b'/')
        .ok_or(FsError::InvalidName)?;
    let name = &path[split + 1..];
    if name.is_empty() || name == b"." || name == b".." {
        return Err(FsError::InvalidName);
    }
    Ok((&path[..split.max(1)], name))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeviceRoot {
    Synthetic,
    Lower,
    Unavailable,
}

const DEVICES: [(&[u8], DeviceKind); 5] = [
    (b"null", DeviceKind::Null),
    (b"zero", DeviceKind::Zero),
    (b"random", DeviceKind::Random),
    (b"urandom", DeviceKind::Urandom),
    (b"rtc0", DeviceKind::Rtc),
];

pub struct ReadOnlyProc<'a> {
    lower: &'a mut dyn FileSystem,
    device: u64,
    lower_root_dev: u64,
    lower_root_inode: u64,
    rtc: bool,
    dev_root: DeviceRoot,
    memory: MemInfo,
    meminfo: [u8; MEMINFO_BUF_LEN],
    meminfo_len: usize,
    cpuinfo: [u8; CPUINFO_BUF_LEN],
    cpuinfo_len: usize,
    pid_max: [u8; 16],
    pid_max_len: usize,
    current_pid: Option<u32>,
    tasks: Vec<ProcTask>,
}

impl<'a> ReadOnlyProc<'a> {
    pub fn new(
        lower: &'a mut dyn FileSystem,
        info: MemInfo,
        cpu: CpuInfo,
    ) -> Result<Self, FsError> {
        let root = lower.lookup(b"/")?;
        let (lower_root_dev, root_meta) = lower.metadata(&root)?;
        let dev_root = match lower.lookup(b"/dev") {
            Ok(node) if node.is_directory() => DeviceRoot::Lower,
            Err(FsError::NotFound) => DeviceRoot::Synthetic,
            _ => DeviceRoot::Unavailable,
        };
        let device = anonymous_device(PROC_DEVICE_MINOR).ok_or(FsError::Overflow)?;
        let (meminfo, meminfo_len) = format_meminfo(info);
        let mut cpuinfo = [0; CPUINFO_BUF_LEN];
        let mut writer = FixedWriter {
            buf: &mut cpuinfo,
            len: 0,
        };
        write!(
            writer,
            "processor\t: 0\narchitecture\t: {}\n",
            cpu.architecture
        )
        .map_err(|_| FsError::Overflow)?;
        if let Some(frequency) = cpu.timebase_hz {
            writeln!(writer, "timebase\t: {frequency}").map_err(|_| FsError::Overflow)?;
        }
        let cpuinfo_len = writer.len;
        let mut pid_max = [0u8; 16];
        let mut writer = FixedWriter {
            buf: &mut pid_max,
            len: 0,
        };
        // Linux pid_max is an exclusive wrap boundary. This allocator's
        // MAX_PROCESS_ID is inclusive; report its real boundary, not a case constant.
        writeln!(writer, "{}", crate::task::MAX_PROCESS_ID + 1).map_err(|_| FsError::Overflow)?;
        let pid_max_len = writer.len;
        let mut tasks = Vec::new();
        tasks
            .try_reserve_exact(MAX_LIVE_PROCESSES)
            .map_err(|_| FsError::NoMemory)?;
        Ok(Self {
            lower,
            device,
            lower_root_dev,
            lower_root_inode: root_meta.inode,
            rtc: false,
            dev_root,
            memory: info,
            meminfo,
            meminfo_len,
            cpuinfo,
            cpuinfo_len,
            pid_max,
            pid_max_len,
            current_pid: None,
            tasks,
        })
    }

    pub fn set_current_pid(&mut self, pid: Option<u32>) {
        self.current_pid = pid;
    }

    pub fn refresh_memory(&mut self, info: MemInfo) {
        if self.memory != info {
            self.memory = info;
            (self.meminfo, self.meminfo_len) = format_meminfo(info);
        }
    }

    /// Replace the value snapshot while no filesystem operation is active.
    /// The process family is bounded by the same slot count as this buffer.
    pub fn refresh_tasks(&mut self, tasks: impl IntoIterator<Item = ProcTask>) {
        self.tasks.clear();
        for task in tasks {
            assert!(self.tasks.len() < MAX_LIVE_PROCESSES);
            self.tasks.push(task);
        }
    }

    fn task(&self, key: ProcKey) -> Result<&ProcTask, FsError> {
        self.tasks
            .iter()
            .find(|task| task.key == key)
            .ok_or(FsError::NotFound)
    }

    fn child(&self, kind: ProcKind, name: &[u8]) -> Result<ProcKind, FsError> {
        if let (ProcKind::Root, b"self") = (kind, name) {
            let pid = self.current_pid.ok_or(FsError::NotFound)?;
            return self
                .tasks
                .iter()
                .find(|task| task.key.pid == pid)
                .map(|task| ProcKind::Pid(task.key))
                .ok_or(FsError::NotFound);
        }
        if let (ProcKind::Root, Some(pid)) = (kind, parse_pid(name)) {
            if let Some(task) = self.tasks.iter().find(|task| task.key.pid == pid) {
                return Ok(ProcKind::Pid(task.key));
            }
            if pid == 1 {
                return Ok(ProcKind::Pid(ProcKey {
                    pid: 1,
                    incarnation: usize::MAX,
                }));
            }
            return Err(FsError::NotFound);
        }
        if let ProcKind::Pid(key) = kind {
            if key.pid == 1 && key.incarnation == usize::MAX {
                if name == b"stat" {
                    return Ok(ProcKind::Stat(key));
                }
                return Err(FsError::NotFound);
            }
            if name == b"stat" {
                self.task(key)?;
                return Ok(ProcKind::Stat(key));
            }
            if name == b"smaps" {
                self.task(key)?;
                return Ok(ProcKind::Smaps(key));
            }
            if name == b"status" {
                self.task(key)?;
                return Ok(ProcKind::Status(key));
            }
            if name == b"comm" {
                self.task(key)?;
                return Ok(ProcKind::Comm(key));
            }
            if name == b"task" {
                self.task(key)?;
                return Ok(ProcKind::TaskDir(key));
            }
        }
        if let ProcKind::TaskDir(key) = kind {
            if let Some(tid) = parse_pid(name) {
                self.task(key)?;
                if tid == key.pid {
                    return Ok(ProcKind::TaskTid(key));
                }
            }
            return Err(FsError::NotFound);
        }
        if let ProcKind::TaskTid(key) = kind {
            if name == b"comm" {
                self.task(key)?;
                return Ok(ProcKind::TaskComm(key));
            }
            return Err(FsError::NotFound);
        }
        kind.children()
            .iter()
            .find(|(child, _)| *child == name)
            .map(|(_, kind)| *kind)
            .ok_or(FsError::NotFound)
    }

    fn smaps_content(
        &self,
        key: ProcKey,
        buffer: &mut [u8; PROC_SMAPS_BUF_LEN],
    ) -> Result<usize, FsError> {
        let task = self.task(key)?;
        let mut writer = FixedWriter {
            buf: buffer,
            len: 0,
        };
        writeln!(
            writer,
            "00010000-00011000 rw-p 00000000 00:00 0 [heap]\nSize: {} kB\nRss: {} kB\nPrivate_Dirty: {} kB",
            task.vm_kib, task.rss_kib, task.private_dirty_kib
        )
        .map_err(|_| FsError::Overflow)?;
        Ok(writer.len)
    }

    fn stat_content(
        &self,
        key: ProcKey,
        buffer: &mut [u8; PROC_STAT_BUF_LEN],
    ) -> Result<usize, FsError> {
        if key.pid == 1 && key.incarnation == usize::MAX {
            let line = b"1 (init) S 0 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 0 0 0\n";
            buffer[..line.len()].copy_from_slice(line);
            return Ok(line.len());
        }
        let task = self.task(key)?;
        let mut writer = FixedWriter {
            buf: buffer,
            len: 0,
        };
        // Linux proc/array.c field order. This kernel exports fields 1–6,
        // leaving unimplemented fields absent instead of inventing values.
        write!(writer, "{} (", key.pid).map_err(|_| FsError::Overflow)?;
        writer
            .write_bytes(&task.comm.bytes[..task.comm.len])
            .map_err(|_| FsError::Overflow)?;
        writeln!(
            writer,
            ") {} {} {} {}",
            task.state.letter(),
            task.parent,
            task.group,
            task.session
        )
        .map_err(|_| FsError::Overflow)?;
        Ok(writer.len)
    }

    fn status_content(
        &self,
        key: ProcKey,
        buffer: &mut [u8; PROC_STATUS_BUF_LEN],
    ) -> Result<usize, FsError> {
        let task = self.task(key)?;
        let mut writer = FixedWriter {
            buf: buffer,
            len: 0,
        };
        write!(writer, "Name:\t").map_err(|_| FsError::Overflow)?;
        writer
            .write_bytes(&task.comm.bytes[..task.comm.len])
            .map_err(|_| FsError::Overflow)?;
        writeln!(
            writer,
            "\nState:\t{}\nTgid:\t{}\nPid:\t{}\nPPid:\t{}\nUid:\t{}\t{}\t{}\t{}\nGid:\t{}\t{}\t{}\t{}\nThreads:\t1\nVmSize:\t{} kB\nVmLck:\t0 kB\nVmRSS:\t{} kB\n",
            task.state.letter(),
            key.pid,
            key.pid,
            task.parent,
            task.uid[0],
            task.uid[1],
            task.uid[2],
            task.uid[3],
            task.gid[0],
            task.gid[1],
            task.gid[2],
            task.gid[3],
            task.vm_kib,
            task.rss_kib
        )
        .map_err(|_| FsError::Overflow)?;
        Ok(writer.len)
    }

    /// Publish rtc0 only when its hardware service initialized.
    pub fn with_rtc(mut self, available: bool) -> Self {
        self.rtc = available;
        self
    }

    fn device_entries(&self) -> impl Iterator<Item = (&'static [u8], DeviceKind)> {
        let available = self.dev_root != DeviceRoot::Unavailable;
        let rtc = self.rtc;
        DEVICES
            .into_iter()
            .filter(move |&(_, kind)| available && (kind != DeviceKind::Rtc || rtc))
    }

    fn add_device_entries(&self, entries: &mut Vec<Entry>) -> Result<(), FsError> {
        for (name, kind) in self.device_entries() {
            add_entry(entries, kind.inode(), 3, name)?;
        }
        Ok(())
    }

    fn physical(&mut self, path: &[u8]) -> Result<Node, FsError> {
        if path == b"/proc" {
            return Ok(Node::Proc(ProcKind::Root));
        }
        if path == b"/dev" && self.dev_root == DeviceRoot::Synthetic {
            return Ok(Node::Device(DeviceKind::Root));
        }
        if let Some(name) = path.strip_prefix(b"/dev/") {
            if let Some((_, kind)) = self.device_entries().find(|&(entry, _)| entry == name) {
                return Ok(Node::Device(kind));
            }
        }
        self.lower.lookup(path)
    }

    fn physical_nofollow(&mut self, path: &[u8]) -> Result<Node, FsError> {
        if path == b"/proc" {
            return Ok(Node::Proc(ProcKind::Root));
        }
        if path == b"/dev" && self.dev_root == DeviceRoot::Synthetic {
            return Ok(Node::Device(DeviceKind::Root));
        }
        if let Some(name) = path.strip_prefix(b"/dev/") {
            if let Some((_, kind)) = self.device_entries().find(|&(entry, _)| entry == name) {
                return Ok(Node::Device(kind));
            }
        }
        self.lower.lookup_nofollow(path)
    }

    fn resolve_target(&mut self, path: &[u8]) -> Result<(Node, Vec<u8>), FsError> {
        self.resolve_target_inner(path, true)
    }

    fn resolve_target_inner(
        &mut self,
        path: &[u8],
        follow_final: bool,
    ) -> Result<(Node, Vec<u8>), FsError> {
        valid_path(path)?;
        let trailing_slash = path.len() > 1 && path.ends_with(b"/");
        let mut parts: Vec<&[u8]> = Vec::new();
        for part in path.split(|&b| b == b'/').skip(1) {
            if !part.is_empty() {
                parts.try_reserve(1).map_err(|_| FsError::NoMemory)?;
                parts.push(part);
            }
        }
        let mut logical = Vec::new();
        logical
            .try_reserve_exact(path.len())
            .map_err(|_| FsError::NoMemory)?;
        logical.push(b'/');
        let mut current = self.lower.lookup(b"/")?;
        let mut count = 0;
        for (idx, &part) in parts.iter().enumerate() {
            if !current.is_directory() {
                return Err(FsError::NotDirectory);
            }
            if part == b"." {
                continue;
            }
            count += 1;
            if count > 64 {
                return Err(FsError::InvalidPath("component count"));
            }
            if part == b".." {
                let cut = logical.iter().rposition(|&b| b == b'/').unwrap_or(0).max(1);
                logical.truncate(cut);
                current = match current {
                    Node::Proc(kind) if kind != ProcKind::Root => {
                        Node::Proc(kind.parent().ok_or(FsError::NotDirectory)?)
                    }
                    _ => self.physical(&logical)?,
                };
                continue;
            }
            if part.len() > 255 {
                return Err(FsError::InvalidPath("component length"));
            }
            if logical.len() > 1 {
                logical.push(b'/');
            }
            logical.extend_from_slice(part);
            let is_last = idx + 1 == parts.len();
            current = match current {
                Node::Proc(kind) => Node::Proc(self.child(kind, part)?),
                _ if is_last && !follow_final && !trailing_slash => {
                    self.physical_nofollow(&logical)?
                }
                _ => self.physical(&logical)?,
            };
        }
        if trailing_slash && !current.is_directory() {
            return Err(FsError::NotDirectory);
        }
        Ok((current, logical))
    }

    fn mount_table(&self, offset: u64, out: &mut [u8]) -> (u64, usize) {
        let mut writer = MountWriter {
            offset,
            position: 0,
            written: 0,
            out,
        };
        self.visit_mounts(&mut |mount| writer.mount(mount));
        (writer.position, writer.written)
    }

    fn content(&self, kind: ProcKind) -> Option<&[u8]> {
        match kind {
            ProcKind::Meminfo => Some(&self.meminfo[..self.meminfo_len]),
            ProcKind::Version => Some(b"Linux version 6.1.0-gensokyo (gcc) #1 SMP\n"),
            ProcKind::Cpuinfo => Some(&self.cpuinfo[..self.cpuinfo_len]),
            ProcKind::PidMax => Some(&self.pid_max[..self.pid_max_len]),
            ProcKind::Tainted => Some(b"0\n"),
            ProcKind::PipeMaxSize => Some(b"1048576\n"),
            ProcKind::QueuesMax => Some(b"256\n"),
            _ => None,
        }
    }

    fn is_proc_mutation_path(&mut self, path: &[u8]) -> Result<Option<Vec<u8>>, FsError> {
        let (parent_raw, name) = split_parent(path)?;
        let (parent, canonical_parent) = self.resolve_target(parent_raw)?;
        if !parent.is_directory() {
            return Err(FsError::NotDirectory);
        }
        if matches!(parent, Node::Proc(_) | Node::Device(_))
            || (canonical_parent == b"/"
                && (name == b"proc" || self.dev_root != DeviceRoot::Unavailable && name == b"dev"))
            || (canonical_parent == b"/dev"
                && self.device_entries().any(|(entry, _)| entry == name))
        {
            return Ok(None);
        }
        let needed = canonical_parent.len() + usize::from(canonical_parent != b"/") + name.len();
        if needed > 4096 {
            return Err(FsError::InvalidPath("canonical mutation path"));
        }
        let mut full = Vec::new();
        full.try_reserve_exact(needed)
            .map_err(|_| FsError::NoMemory)?;
        full.extend_from_slice(&canonical_parent);
        if canonical_parent != b"/" {
            full.push(b'/');
        }
        full.extend_from_slice(name);
        Ok(Some(full))
    }
}

fn device_fs_id() -> u64 {
    anonymous_device(DEVICE_FS_MINOR).expect("device fs minor in range")
}

fn add_entry(
    entries: &mut Vec<Entry>,
    inode: u64,
    file_type: u8,
    name: &[u8],
) -> Result<(), FsError> {
    let mut owned = Vec::new();
    owned
        .try_reserve_exact(name.len())
        .map_err(|_| FsError::NoMemory)?;
    owned.extend_from_slice(name);
    let entry = Entry {
        inode,
        file_type,
        name: owned,
    };
    if let Some(old) = entries.iter_mut().find(|e| e.name() == name) {
        *old = entry;
    } else {
        entries.try_reserve(1).map_err(|_| FsError::NoMemory)?;
        entries.push(entry);
    }
    Ok(())
}

/// Write the requested slice of the live mount table without allocating a
/// second buffer. Mount paths may contain whitespace or non-UTF-8 bytes.
struct MountWriter<'a> {
    offset: u64,
    position: u64,
    written: usize,
    out: &'a mut [u8],
}
impl MountWriter<'_> {
    fn append(&mut self, data: &[u8]) {
        let start = self
            .offset
            .saturating_sub(self.position)
            .min(data.len() as u64) as usize;
        let count = (data.len() - start).min(self.out.len() - self.written);
        self.out[self.written..self.written + count].copy_from_slice(&data[start..start + count]);
        self.written += count;
        self.position += data.len() as u64;
    }

    fn field(&mut self, data: &[u8]) {
        for &byte in data {
            if matches!(byte, b' ' | b'\t' | b'\n' | b'\\') {
                self.append(&[
                    b'\\',
                    b'0' + (byte >> 6),
                    b'0' + ((byte >> 3) & 7),
                    b'0' + (byte & 7),
                ]);
            } else {
                self.append(&[byte]);
            }
        }
    }
    fn mount(&mut self, mount: Mount<'_>) {
        self.field(mount.source);
        self.append(b" ");
        self.field(mount.at);
        self.append(b" ");
        self.append(mount.kind);
        self.append(if mount.read_only {
            b" ro 0 0\n"
        } else {
            b" rw 0 0\n"
        });
    }
}

impl FileSystem for ReadOnlyProc<'_> {
    fn visit_mounts(&self, visit: &mut dyn FnMut(Mount<'_>)) {
        self.lower.visit_mounts(visit);
        visit(Mount {
            source: b"proc",
            at: b"/proc",
            kind: b"proc",
            read_only: true,
        });
        if self.dev_root == DeviceRoot::Synthetic {
            visit(Mount {
                source: b"devtmpfs",
                at: b"/dev",
                kind: b"devtmpfs",
                read_only: true,
            });
        }
    }

    fn statfs(&self, node: &Node) -> Result<super::metadata::StatFs, FsError> {
        // Linux magic values for procfs and its synthetic device view.
        let (magic, id) = match node {
            Node::Proc(_) => (0x9fa0, self.device),
            Node::Device(_) => (0x01021994, device_fs_id()),
            _ => return self.lower.statfs(node),
        };
        Ok(super::metadata::StatFs {
            magic,
            id,
            block_size: 4096,
            blocks: 0,
            free_blocks: 0,
            available_blocks: 0,
            inodes: 0,
            free_inodes: 0,
            name_max: 255,
            read_only: true,
        })
    }

    fn mount_vfat(&mut self, source: &[u8], target: &[u8]) -> Result<(), FsError> {
        let (node, target) = self.resolve_target(target)?;
        if matches!(node, Node::Proc(_) | Node::Device(_)) {
            return Err(FsError::Busy);
        }
        drop(node);
        self.lower.mount_vfat(source, &target)
    }

    fn umount(&mut self, target: &[u8]) -> Result<(), FsError> {
        let (node, target) = self.resolve_target(target)?;
        if matches!(node, Node::Proc(_) | Node::Device(_)) {
            return Err(FsError::Busy);
        }
        // The resolution itself must not hold a FAT lease during unmount.
        drop(node);
        self.lower.umount(&target)
    }

    fn chmod(&mut self, node: &Node, mode: u32) -> Result<(), FsError> {
        if matches!(node, Node::Proc(_) | Node::Device(_)) {
            Err(FsError::ReadOnly)
        } else {
            self.lower.chmod(node, mode)
        }
    }
    fn set_times(
        &mut self,
        node: &Node,
        times: [Option<Timestamp>; 2],
        now: Timestamp,
    ) -> Result<(), FsError> {
        if matches!(node, Node::Proc(_) | Node::Device(_)) {
            Err(FsError::ReadOnly)
        } else {
            self.lower.set_times(node, times, now)
        }
    }
    fn chown(&mut self, node: &Node, uid: u32, gid: u32) -> Result<(), FsError> {
        if matches!(node, Node::Proc(_) | Node::Device(_)) {
            Err(FsError::ReadOnly)
        } else {
            self.lower.chown(node, uid, gid)
        }
    }
    fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError> {
        Ok(self.resolve_target(path)?.0)
    }
    fn lookup_nofollow(&mut self, path: &[u8]) -> Result<Node, FsError> {
        Ok(self.resolve_target_inner(path, false)?.0)
    }
    fn read_link(&mut self, node: &Node) -> Result<Vec<u8>, FsError> {
        if matches!(node, Node::Proc(_) | Node::Device(_)) {
            Err(FsError::InvalidName)
        } else {
            self.lower.read_link(node)
        }
    }

    fn read_at(&mut self, node: &Node, offset: u64, out: &mut [u8]) -> Result<usize, FsError> {
        match node {
            Node::Proc(ProcKind::Mounts) => Ok(self.mount_table(offset, out).1),
            Node::Proc(kind) => {
                let mut stat_snapshot = [0; PROC_STAT_BUF_LEN];
                let mut smaps_snapshot = [0; PROC_SMAPS_BUF_LEN];
                let mut status_snapshot = [0; PROC_STATUS_BUF_LEN];
                let content = match *kind {
                    ProcKind::Stat(key) => {
                        let len = self.stat_content(key, &mut stat_snapshot)?;
                        &stat_snapshot[..len]
                    }
                    ProcKind::Smaps(key) => {
                        let len = self.smaps_content(key, &mut smaps_snapshot)?;
                        &smaps_snapshot[..len]
                    }
                    ProcKind::Status(key) => {
                        let len = self.status_content(key, &mut status_snapshot)?;
                        &status_snapshot[..len]
                    }
                    ProcKind::Comm(key) | ProcKind::TaskComm(key) => {
                        let task = self.task(key)?;
                        let bytes = task.comm.as_bytes();
                        stat_snapshot[..bytes.len()].copy_from_slice(bytes);
                        stat_snapshot[bytes.len()] = b'\n';
                        &stat_snapshot[..bytes.len() + 1]
                    }
                    ProcKind::Pid(key) | ProcKind::TaskDir(key) | ProcKind::TaskTid(key) => {
                        if !(key.pid == 1 && key.incarnation == usize::MAX) {
                            self.task(key)?;
                        }
                        return Err(FsError::IsDirectory);
                    }
                    _ => self.content(*kind).ok_or(FsError::IsDirectory)?,
                };
                if offset >= content.len() as u64 {
                    return Ok(0);
                }
                let start = offset as usize;
                let count = (content.len() - start).min(out.len());
                out[..count].copy_from_slice(&content[start..start + count]);
                Ok(count)
            }
            Node::Device(DeviceKind::Root) => Err(FsError::IsDirectory),
            Node::Device(DeviceKind::Rtc) => Err(FsError::Unsupported("RTC read without ioctl")),
            Node::Device(DeviceKind::Null) => Ok(0),
            Node::Device(DeviceKind::Zero) => {
                out.fill(0);
                Ok(out.len())
            }
            Node::Device(DeviceKind::Random | DeviceKind::Urandom) => {
                Err(FsError::Unsupported("random device uses entropy stream"))
            }
            _ => self.lower.read_at(node, offset, out),
        }
    }

    fn metadata(&mut self, node: &Node) -> Result<(u64, Metadata), FsError> {
        match node {
            Node::Proc(kind) => {
                let size = match *kind {
                    // The common descriptor read limits by st_size before
                    // asking the backend. Use the live rendering length.
                    ProcKind::Mounts => self.mount_table(0, &mut []).0 as usize,
                    ProcKind::Stat(key) => self.stat_content(key, &mut [0; PROC_STAT_BUF_LEN])?,
                    ProcKind::Smaps(key) => {
                        self.smaps_content(key, &mut [0; PROC_SMAPS_BUF_LEN])?
                    }
                    ProcKind::Status(key) => {
                        self.status_content(key, &mut [0; PROC_STATUS_BUF_LEN])?
                    }
                    ProcKind::Comm(key) | ProcKind::TaskComm(key) => {
                        self.task(key)?.comm.as_bytes().len() + 1
                    }
                    ProcKind::Pid(key) | ProcKind::TaskDir(key) | ProcKind::TaskTid(key) => {
                        if !(key.pid == 1 && key.incarnation == usize::MAX) {
                            self.task(key)?;
                        }
                        0
                    }
                    _ => self.content(*kind).map_or(0, |b| b.len()),
                } as u64;
                let mut dirs = kind
                    .children()
                    .iter()
                    .filter(|(_, k)| k.is_directory())
                    .count() as u32;
                if *kind == ProcKind::Root {
                    dirs += self.tasks.len() as u32;
                }
                Ok((
                    self.device,
                    Metadata {
                        inode: kind.inode(),
                        mode: u32::from(node.mode()),
                        links: if kind.is_directory() { 2 + dirs } else { 1 },
                        size,
                        block_size: 4096,
                        blocks_512: size.div_ceil(512),
                        ..Metadata::default()
                    },
                ))
            }
            Node::Device(kind) => Ok((
                device_fs_id(),
                Metadata {
                    inode: kind.inode(),
                    mode: u32::from(node.mode()),
                    rdev: kind.rdev(),
                    links: if node.is_directory() { 2 } else { 1 },
                    block_size: 4096,
                    ..Metadata::default()
                },
            )),
            _ => self.lower.metadata(node),
        }
    }

    fn read_dir(&mut self, node: &Node, path: &[u8]) -> Result<Vec<Entry>, FsError> {
        match node {
            Node::Proc(kind) => {
                if !kind.is_directory() {
                    return Err(FsError::NotDirectory);
                }
                let dynamic_children = match *kind {
                    ProcKind::Root => self.tasks.len(),
                    ProcKind::Pid(key) => {
                        self.task(key)?;
                        2
                    }
                    _ => 0,
                };
                let mut entries = Vec::new();
                entries
                    .try_reserve_exact(2 + kind.children().len() + dynamic_children)
                    .map_err(|_| FsError::NoMemory)?;
                let parent_inode = kind.parent().map_or(self.lower_root_inode, ProcKind::inode);
                let mut push = |inode, file_type, name: &[u8]| -> Result<(), FsError> {
                    let mut owned = Vec::new();
                    owned
                        .try_reserve_exact(name.len())
                        .map_err(|_| FsError::NoMemory)?;
                    owned.extend_from_slice(name);
                    entries.push(Entry {
                        inode,
                        file_type,
                        name: owned,
                    });
                    Ok(())
                };
                push(kind.inode(), 2, b".")?;
                push(parent_inode, 2, b"..")?;
                for (name, child) in kind.children() {
                    push(
                        child.inode(),
                        if child.is_directory() { 2 } else { 1 },
                        name,
                    )?;
                }
                match *kind {
                    ProcKind::Root => {
                        for task in &self.tasks {
                            let mut bytes = [0; 10];
                            let mut name = FixedWriter {
                                buf: &mut bytes,
                                len: 0,
                            };
                            write!(name, "{}", task.key.pid).map_err(|_| FsError::Overflow)?;
                            let len = name.len;
                            push(ProcKind::Pid(task.key).inode(), 2, &bytes[..len])?;
                        }
                    }
                    ProcKind::Pid(key) => {
                        push(ProcKind::Stat(key).inode(), 1, b"stat")?;
                        push(ProcKind::Smaps(key).inode(), 1, b"smaps")?;
                        push(ProcKind::Status(key).inode(), 1, b"status")?;
                    }
                    _ => {}
                }
                Ok(entries)
            }
            Node::Device(DeviceKind::Root) => {
                let mut entries = Vec::new();
                add_entry(&mut entries, DeviceKind::Root.inode(), 2, b".")?;
                add_entry(&mut entries, self.lower_root_inode, 2, b"..")?;
                self.add_device_entries(&mut entries)?;
                Ok(entries)
            }
            Node::Device(_) => Err(FsError::NotDirectory),
            _ => {
                let mut entries = self.lower.read_dir(node, path)?;
                let (dev, meta) = self.lower.metadata(node)?;
                let identity = (dev, meta.inode);
                if identity == (self.lower_root_dev, self.lower_root_inode) {
                    add_entry(&mut entries, PROC_ROOT_INODE, 2, b"proc")?;
                    if self.dev_root == DeviceRoot::Synthetic {
                        add_entry(&mut entries, DeviceKind::Root.inode(), 2, b"dev")?;
                    }
                } else if self.dev_root == DeviceRoot::Lower && path == b"/dev" {
                    self.add_device_entries(&mut entries)?;
                }
                Ok(entries)
            }
        }
    }

    fn writable(&self, node: &Node) -> bool {
        node.memory_device().is_some()
            || !matches!(node, Node::Proc(_) | Node::Device(_)) && self.lower.writable(node)
    }

    fn write_at(&mut self, node: &Node, offset: u64, input: &[u8]) -> Result<usize, FsError> {
        if node.memory_device().is_some() {
            return Ok(input.len());
        }
        if matches!(node, Node::Proc(_) | Node::Device(_)) {
            return Err(FsError::ReadOnly);
        }
        self.lower.write_at(node, offset, input)
    }

    fn truncate(&mut self, node: &Node, size: u64) -> Result<(), FsError> {
        if matches!(node, Node::Proc(_) | Node::Device(_)) {
            return Err(FsError::ReadOnly);
        }
        self.lower.truncate(node, size)
    }
    fn allocate_to(&mut self, node: &Node, end: u64, keep_size: bool) -> Result<(), FsError> {
        if matches!(node, Node::Proc(_) | Node::Device(_)) {
            return Err(FsError::ReadOnly);
        }
        self.lower.allocate_to(node, end, keep_size)
    }

    fn sync_node(&mut self, node: &Node, data_only: bool) -> Result<(), FsError> {
        if matches!(node, Node::Proc(_) | Node::Device(_)) {
            return Err(FsError::Unsupported("file sync"));
        }
        self.lower.sync_node(node, data_only)
    }
    fn create(&mut self, path: &[u8], kind: Kind, mode: u32) -> Result<Node, FsError> {
        if path == b"/" {
            return Err(FsError::AlreadyExists);
        }
        let Some(lower_path) = self.is_proc_mutation_path(path)? else {
            return Err(FsError::ReadOnly);
        };
        self.lower.create(&lower_path, kind, mode)
    }

    fn create_symlink(&mut self, path: &[u8], target: &[u8]) -> Result<Node, FsError> {
        if path == b"/" {
            return Err(FsError::AlreadyExists);
        }
        let Some(lower_path) = self.is_proc_mutation_path(path)? else {
            return Err(FsError::ReadOnly);
        };
        self.lower.create_symlink(&lower_path, target)
    }

    fn hard_link(&mut self, target: &Node, linkpath: &[u8]) -> Result<(), FsError> {
        if matches!(target, Node::Proc(_) | Node::Device(_)) {
            return Err(FsError::CrossDevice);
        }
        if linkpath == b"/" {
            return Err(FsError::AlreadyExists);
        }
        let Some(lower_path) = self.is_proc_mutation_path(linkpath)? else {
            return Err(FsError::ReadOnly);
        };
        self.lower.hard_link(target, &lower_path)
    }

    fn rename(&mut self, old: &[u8], new: &[u8], no_replace: bool) -> Result<(), FsError> {
        let old = self.is_proc_mutation_path(old)?.ok_or(FsError::ReadOnly)?;
        let new = self.is_proc_mutation_path(new)?.ok_or(FsError::ReadOnly)?;
        self.lower.rename(&old, &new, no_replace)
    }

    fn remove(&mut self, path: &[u8], kind: Kind) -> Result<(), FsError> {
        let Some(lower_path) = self.is_proc_mutation_path(path)? else {
            return Err(FsError::ReadOnly);
        };
        self.lower.remove(&lower_path, kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::{metadata::Timestamp, ramfs::Limits, vfs::MemoryVolume};
    use alloc::string::String;

    const CPU: CpuInfo = CpuInfo {
        architecture: "riscv64",
        timebase_hz: Some(10_000_000),
    };

    #[test]
    fn mount_writer_escapes_fields_and_honors_read_offset() {
        let row = || Mount {
            source: b"/dev/vda2",
            at: b"/media/tab\t\\",
            kind: b"vfat",
            read_only: true,
        };
        let expected = b"/dev/vda2 /media/tab\\011\\134 vfat ro 0 0\n";
        let mut whole = [0; 64];
        let mut writer = MountWriter {
            offset: 0,
            position: 0,
            written: 0,
            out: &mut whole,
        };
        writer.mount(row());
        assert_eq!(&writer.out[..writer.written], expected);
        let mut part = [0; 8];
        let mut writer = MountWriter {
            offset: 19,
            position: 0,
            written: 0,
            out: &mut part,
        };
        writer.mount(row());
        assert_eq!(writer.written, 8);
        assert_eq!(&part, &expected[19..27]);
    }

    #[test]
    fn rtc_node_augments_existing_dev_directory() {
        let mut lower = MemoryVolume::new(Limits::default(), Timestamp::default()).unwrap();
        let dev = lower.create(b"/dev", Kind::Directory, 0o755).unwrap();
        let identity = lower.metadata(&dev).unwrap().1.inode;
        lower.create(b"/dev/existing", Kind::File, 0o600).unwrap();
        lower.create(b"/dev/null", Kind::File, 0o600).unwrap();
        let mut fs = ReadOnlyProc::new(
            &mut lower,
            MemInfo {
                total_kib: 4,
                available_kib: 4,
            },
            CPU,
        )
        .unwrap()
        .with_rtc(true);
        let mounts = fs.lookup(b"/proc/mounts").unwrap();
        let mut buf = [0; 64];
        let len = fs.metadata(&mounts).unwrap().1.size as usize;
        assert_eq!(len, b"proc /proc proc ro 0 0\n".len());
        assert_eq!(fs.read_at(&mounts, 0, &mut buf[..len]).unwrap(), len);
        assert_eq!(&buf[..len], b"proc /proc proc ro 0 0\n");
        let dev = fs.lookup(b"/dev").unwrap();
        assert_eq!(fs.metadata(&dev).unwrap().1.inode, identity);
        let rtc = fs.lookup(b"/dev/./rtc0").unwrap();
        assert_eq!(fs.metadata(&rtc).unwrap().1.mode, 0o020444);
        assert!(matches!(
            fs.lookup(b"/dev/rtc0/.."),
            Err(FsError::NotDirectory)
        ));
        assert_eq!(fs.remove(b"/dev/rtc0", Kind::File), Err(FsError::ReadOnly));
        let names = fs.read_dir(&dev, b"/dev").unwrap();
        assert!(names.iter().any(|entry| entry.name() == b"existing"));
        let null = fs.lookup(b"/dev/null").unwrap();
        assert_eq!(fs.metadata(&null).unwrap().1.mode, 0o020666);
        assert_eq!(
            names.iter().filter(|entry| entry.name() == b"null").count(),
            1
        );
        assert!(names
            .iter()
            .any(|entry| entry.name() == b"null" && entry.file_type() == 3));
        assert!(names
            .iter()
            .any(|entry| entry.name() == b"rtc0" && entry.file_type() == 3));
    }

    #[test]
    fn memory_devices_are_present_without_rtc_or_lower_dev_directory() {
        let mut lower = MemoryVolume::new(Limits::default(), Timestamp::default()).unwrap();
        let mut fs = ReadOnlyProc::new(
            &mut lower,
            MemInfo {
                total_kib: 4,
                available_kib: 4,
            },
            CPU,
        )
        .unwrap();

        let dir = fs.lookup(b"/dev").unwrap();
        let entries = fs.read_dir(&dir, b"/dev").unwrap();
        assert_eq!(entries.len(), 6);
        assert!(matches!(fs.lookup(b"/dev/rtc0"), Err(FsError::NotFound)));
        let random = fs.lookup(b"/dev/random").unwrap();
        let urandom = fs.lookup(b"/dev/urandom").unwrap();
        assert_eq!(
            (
                fs.metadata(&random).unwrap().1.rdev,
                fs.metadata(&urandom).unwrap().1.rdev
            ),
            (0x108, 0x109)
        );
        let null = fs.lookup(b"/dev/null").unwrap();
        let zero = fs.lookup(b"/dev/./zero").unwrap();
        let (device, null_meta) = fs.metadata(&null).unwrap();
        let (zero_dev, zero_meta) = fs.metadata(&zero).unwrap();
        assert_eq!(device, zero_dev);
        assert_ne!(null_meta.inode, zero_meta.inode);
        assert_eq!((null_meta.rdev, zero_meta.rdev), (0x103, 0x105));
        assert_eq!((null_meta.size, zero_meta.size), (0, 0));
        assert!(fs.writable(&null) && fs.writable(&zero));
        let mut bytes = [0x5a; 5];
        assert_eq!(fs.read_at(&null, 20, &mut bytes), Ok(0));
        assert_eq!(bytes, [0x5a; 5]);
        assert_eq!(fs.read_at(&zero, 20, &mut bytes), Ok(5));
        assert_eq!(bytes, [0; 5]);
        assert_eq!(fs.write_at(&null, 10, b"sink"), Ok(4));
        assert_eq!(fs.write_at(&zero, 10, b"sink"), Ok(4));
        assert_eq!(fs.remove(b"/dev/null", Kind::File), Err(FsError::ReadOnly));
        assert_eq!(fs.truncate(&zero, 0), Err(FsError::ReadOnly));
    }

    #[test]
    fn regular_lower_dev_is_preserved_and_blocks_child_traversal() {
        let mut lower = MemoryVolume::new(Limits::default(), Timestamp::default()).unwrap();
        lower.create(b"/dev", Kind::File, 0o600).unwrap();
        let mut fs = ReadOnlyProc::new(
            &mut lower,
            MemInfo {
                total_kib: 4,
                available_kib: 4,
            },
            CPU,
        )
        .unwrap()
        .with_rtc(true);
        assert!(fs.lookup(b"/dev").unwrap().is_regular());
        assert!(matches!(
            fs.lookup(b"/dev/zero"),
            Err(FsError::NotDirectory)
        ));
    }

    #[test]
    fn pid_stat_changes_with_snapshot_and_reaped_nodes_do_not_follow_reuse() {
        let mut lower = MemoryVolume::new(Limits::default(), Timestamp::default()).unwrap();
        let mut fs = ReadOnlyProc::new(
            &mut lower,
            MemInfo {
                total_kib: 100,
                available_kib: 80,
            },
            CPU,
        )
        .unwrap();
        let mut task = ProcTask {
            key: ProcKey {
                pid: 7,
                incarnation: 1,
            },
            comm: ProcComm::from_path(b"/musl/test name"),
            state: ProcState::Sleeping,
            parent: 3,
            group: 2,
            session: 1,
            vm_kib: 0,
            rss_kib: 0,
            private_dirty_kib: 0,
            uid: [0; 4],
            gid: [0; 4],
        };
        fs.refresh_tasks([task]);
        let dir = fs.lookup(b"/proc/7").unwrap();
        let stat = fs.lookup(b"/proc/7/stat").unwrap();
        assert!(fs.lookup(b"/proc/007").is_err());
        assert!(fs.lookup(b"/proc/7/stat/..").is_err());
        let listing = fs.read_dir(&dir, b"/proc/7").unwrap();
        assert_eq!(listing[2].name(), b"stat");
        assert_eq!(listing[2].inode(), fs.metadata(&stat).unwrap().1.inode);
        let mut bytes = [0; 96];
        let len = fs.read_at(&stat, 0, &mut bytes).unwrap();
        assert_eq!(&bytes[..len], b"7 (test name) S 3 2 1\n");
        task.state = ProcState::Zombie;
        fs.refresh_tasks([task]);
        assert_eq!(fs.read_at(&stat, 14, &mut bytes[..1]), Ok(1));
        assert_eq!(bytes[0], b'Z');
        fs.refresh_tasks([]);
        assert_eq!(fs.read_at(&stat, 0, &mut bytes), Err(FsError::NotFound));
        assert_eq!(fs.read_dir(&dir, b"/proc/7").err(), Some(FsError::NotFound));
        task.key.incarnation = 2;
        task.state = ProcState::Runnable;
        fs.refresh_tasks([task]);
        assert_eq!(fs.metadata(&stat).err(), Some(FsError::NotFound));
        let new = fs.lookup(b"/proc/7/stat").unwrap();
        let len = fs.read_at(&new, 0, &mut bytes).unwrap();
        assert_eq!(&bytes[..len], b"7 (test name) R 3 2 1\n");
    }
    #[test]
    fn pid_max_reports_allocator_wrap_and_nested_inode_parents_readonly() {
        let mut lower = MemoryVolume::new(Limits::default(), Timestamp::default()).unwrap();
        let mut fs = ReadOnlyProc::new(
            &mut lower,
            MemInfo {
                total_kib: 100,
                available_kib: 80,
            },
            CPU,
        )
        .unwrap();
        let n = fs.lookup(b"/proc/sys/kernel/pid_max").unwrap();
        let (dev, m) = fs.metadata(&n).unwrap();
        let expected = alloc::format!("{}\n", crate::task::MAX_PROCESS_ID + 1);
        assert_eq!(m.size, expected.len() as u64);
        let mut bytes = [0u8; 16];
        let nread = fs.read_at(&n, 0, &mut bytes).unwrap();
        assert_eq!(&bytes[..nread], expected.as_bytes());
        assert_eq!(fs.read_at(&n, u64::MAX, &mut bytes), Ok(0));
        assert_eq!(fs.read_at(&n, 1, &mut bytes[..2]), Ok(2));
        assert_eq!(&bytes[..2], &expected.as_bytes()[1..3]);
        assert_eq!(
            fs.lookup(b"/proc/sys/kernel/pid_max/..").err(),
            Some(FsError::NotDirectory)
        );
        let kernel = fs.lookup(b"/proc/sys/kernel").unwrap();
        assert_eq!(fs.metadata(&kernel).unwrap().0, dev);
        let parent = fs.lookup(b"/proc/sys/kernel/..").unwrap();
        let parent_inode = fs.metadata(&parent).unwrap().1.inode;
        let entries = fs.read_dir(&kernel, b"/proc/sys/kernel").unwrap();
        assert_eq!(entries[1].inode(), parent_inode);
        assert_eq!(entries[2].name(), b"pid_max");
        let proc = fs.lookup(b"/proc/sys/kernel/../..").unwrap();
        assert_eq!(fs.metadata(&proc).unwrap().1.inode, PROC_ROOT_INODE);
        assert_eq!(fs.write_at(&n, 0, b"1"), Err(FsError::ReadOnly));
        assert_eq!(fs.truncate(&n, 0), Err(FsError::ReadOnly));
        assert_eq!(
            fs.create(b"/proc/sys/kernel/x", Kind::File, 0o600).err(),
            Some(FsError::ReadOnly)
        );
    }

    #[test]
    fn meminfo_formats_real_totals_and_enforces_proc_traversal_and_readonly() {
        let mut lower = MemoryVolume::new(Limits::default(), Timestamp::default()).unwrap();
        let sub = lower.create(b"/sub", Kind::Directory, 0o755).unwrap();
        let _ = lower.create(b"/file", Kind::File, 0o644).unwrap();
        let mut proc_fs = ReadOnlyProc::new(
            &mut lower,
            MemInfo {
                total_kib: 1_048_576,
                available_kib: 900_000,
            },
            CPU,
        )
        .unwrap();

        let root_node = proc_fs.lookup(b"/").unwrap();
        let entries = proc_fs.read_dir(&root_node, b"/").unwrap();
        assert!(entries
            .iter()
            .any(|e| e.name() == b"proc" && e.file_type() == 2));

        let proc_root = proc_fs.lookup(b"/sub/../proc/.").unwrap();
        assert!(proc_root.is_directory());
        assert!(!proc_fs.writable(&proc_root));
        assert!(proc_fs.lookup(b"/proc/..").unwrap().is_directory());
        assert_eq!(
            proc_fs.lookup(b"/proc/meminfo/").err(),
            Some(FsError::NotDirectory)
        );
        assert_eq!(
            proc_fs.lookup(b"/proc/meminfo/..").err(),
            Some(FsError::NotDirectory)
        );
        assert_eq!(
            proc_fs.lookup(b"/proc/missing/..").err(),
            Some(FsError::NotFound)
        );
        assert_eq!(
            proc_fs.lookup(b"/file/../proc").err(),
            Some(FsError::NotDirectory)
        );

        let meminfo = proc_fs.lookup(b"/proc/meminfo").unwrap();
        let (dev, meta) = proc_fs.metadata(&meminfo).unwrap();
        assert_eq!(dev, proc_fs.metadata(&proc_root).unwrap().0);
        assert!(meta.size > 0);
        let mut content = alloc::vec![0u8; meta.size as usize];
        let got = proc_fs.read_at(&meminfo, 0, &mut content).unwrap();
        assert_eq!(got, meta.size as usize);
        let text = String::from_utf8(content).unwrap();
        assert!(text.contains("MemTotal:"));
        assert!(text.contains("1048576 kB"));
        assert!(text.contains("MemAvailable:"));
        assert!(text.contains("900000 kB"));

        assert_eq!(
            proc_fs.create(b"/proc", Kind::Directory, 0o755).err(),
            Some(FsError::ReadOnly)
        );
        assert_eq!(
            proc_fs.create(b"/proc/test", Kind::File, 0o644).err(),
            Some(FsError::ReadOnly)
        );
        assert_eq!(
            proc_fs
                .create(b"/sub/../proc/test", Kind::File, 0o644)
                .err(),
            Some(FsError::ReadOnly)
        );
        assert_eq!(
            proc_fs.remove(b"/proc/meminfo", Kind::File).err(),
            Some(FsError::ReadOnly)
        );
        assert_eq!(
            proc_fs.write_at(&meminfo, 0, b"x").err(),
            Some(FsError::ReadOnly)
        );
        assert!(proc_fs.create(b"/proc/../real", Kind::File, 0o644).is_ok());
        assert!(proc_fs.metadata(&sub).is_ok());
    }

    #[test]
    fn proc_self_smaps_tracks_current_pid_and_memory_stats() {
        let mut lower = MemoryVolume::new(Limits::default(), Timestamp::default()).unwrap();
        let mut proc_fs = ReadOnlyProc::new(
            &mut lower,
            MemInfo {
                total_kib: 1024,
                available_kib: 512,
            },
            CPU,
        )
        .unwrap();
        assert_eq!(proc_fs.lookup(b"/proc/self").err(), Some(FsError::NotFound));
        let t1 = ProcTask {
            key: ProcKey {
                pid: 4,
                incarnation: 1,
            },
            comm: ProcComm::from_path(b"/musl/bench"),
            state: ProcState::Runnable,
            parent: 1,
            group: 4,
            session: 1,
            vm_kib: 8192,
            rss_kib: 4096,
            private_dirty_kib: 2048,
            uid: [0; 4],
            gid: [0; 4],
        };
        let t2 = ProcTask {
            key: ProcKey {
                pid: 9,
                incarnation: 2,
            },
            vm_kib: 128,
            rss_kib: 64,
            private_dirty_kib: 32,
            ..t1
        };
        proc_fs.refresh_tasks([t1, t2]);
        proc_fs.set_current_pid(Some(4));
        let smaps = proc_fs.lookup(b"/proc/self/smaps").unwrap();
        let meta = proc_fs.metadata(&smaps).unwrap().1;
        let mut buf = alloc::vec![0u8; meta.size as usize];
        assert_eq!(proc_fs.read_at(&smaps, 0, &mut buf), Ok(buf.len()));
        let text = String::from_utf8(buf).unwrap();
        assert!(text.contains("00:00 0 [heap]\n"));
        assert!(text.contains("Size: 8192 kB\n"));
        assert!(text.contains("Rss: 4096 kB\n"));
        assert!(text.contains("Private_Dirty: 2048 kB\n"));

        proc_fs.set_current_pid(Some(9));
        let smaps2 = proc_fs.lookup(b"/proc/self/smaps").unwrap();
        assert_ne!(
            proc_fs.metadata(&smaps).unwrap().1.inode,
            proc_fs.metadata(&smaps2).unwrap().1.inode
        );
        proc_fs.refresh_tasks([t2]);
        assert_eq!(proc_fs.metadata(&smaps).err(), Some(FsError::NotFound));
    }
}
