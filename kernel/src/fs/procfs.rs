//! Read-only `/proc` overlay exposing CPU, memory and process snapshots.
//!
//! `/proc/meminfo` and `/proc/sys/kernel/pid_max` use bounded inline text.
//! Meminfo is fixed inline formatting
//! from a program family's physical frame-pool snapshot. Text/node storage is
//! inline; path resolution still uses fallible temporary Vec allocations.
//! No lower ext4 or RAMFS nodes are modified, and mutations inside
//! `/proc` return `ReadOnly` (`-EROFS`).

use crate::task::{MAX_LIVE_PROCESSES, MAX_PROCESS_ID};
use alloc::vec::Vec;
use core::fmt::{self, Write};

use super::{
    ext4_ro::FsError,
    metadata::{anonymous_device, Metadata},
    ramfs::Kind,
    vfs::{Entry, FileSystem, Node, PROC_DEVICE_MINOR},
};

const PROC_ROOT_INODE: u64 = 1;
const MEMINFO_BUF_LEN: usize = 256;
const CPUINFO_BUF_LEN: usize = 96;
const PROC_STAT_BUF_LEN: usize = 96;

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
        let mut bytes = [0; 15];
        let len = name.len().min(bytes.len());
        bytes[..len].copy_from_slice(&name[..len]);
        Self { bytes, len }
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcKind {
    Root,
    Meminfo,
    Sys,
    Kernel,
    PidMax,
    Cpuinfo,
    Pid(ProcKey),
    Stat(ProcKey),
}

impl ProcKind {
    pub fn is_directory(self) -> bool {
        matches!(self, Self::Root | Self::Sys | Self::Kernel | Self::Pid(_))
    }
    fn inode(self) -> u64 {
        match self {
            Self::Root => 1,
            Self::Meminfo => 2,
            Self::Sys => 3,
            Self::Kernel => 4,
            Self::PidMax => 5,
            Self::Cpuinfo => 6,
            Self::Pid(key) => 16 + key.incarnation as u64 * 2,
            Self::Stat(key) => 17 + key.incarnation as u64 * 2,
        }
    }
    fn parent(self) -> Option<Self> {
        match self {
            Self::Root => None,
            Self::Meminfo | Self::Cpuinfo | Self::Sys | Self::Pid(_) => Some(Self::Root),
            Self::Kernel => Some(Self::Sys),
            Self::PidMax => Some(Self::Kernel),
            Self::Stat(key) => Some(Self::Pid(key)),
        }
    }
    fn children(self) -> &'static [(&'static [u8], Self)] {
        match self {
            Self::Root => &[
                (b"cpuinfo", Self::Cpuinfo),
                (b"meminfo", Self::Meminfo),
                (b"sys", Self::Sys),
            ],
            Self::Sys => &[(b"kernel", Self::Kernel)],
            Self::Kernel => &[(b"pid_max", Self::PidMax)],
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemInfo {
    pub total_kib: u64,
    pub available_kib: u64,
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

pub struct ReadOnlyProc<'a> {
    lower: &'a mut dyn FileSystem,
    device: u64,
    lower_root_dev: u64,
    lower_root_inode: u64,
    meminfo: [u8; MEMINFO_BUF_LEN],
    meminfo_len: usize,
    cpuinfo: [u8; CPUINFO_BUF_LEN],
    cpuinfo_len: usize,
    pid_max: [u8; 16],
    pid_max_len: usize,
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
            meminfo,
            meminfo_len,
            cpuinfo,
            cpuinfo_len,
            pid_max,
            pid_max_len,
            tasks,
        })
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
        if let (ProcKind::Root, Some(pid)) = (kind, parse_pid(name)) {
            return self
                .tasks
                .iter()
                .find(|task| task.key.pid == pid)
                .map(|task| ProcKind::Pid(task.key))
                .ok_or(FsError::NotFound);
        }
        if let ProcKind::Pid(key) = kind {
            if name == b"stat" {
                self.task(key)?;
                return Ok(ProcKind::Stat(key));
            }
        }
        kind.children()
            .iter()
            .find(|(child, _)| *child == name)
            .map(|(_, kind)| *kind)
            .ok_or(FsError::NotFound)
    }

    fn stat_content(
        &self,
        key: ProcKey,
        buffer: &mut [u8; PROC_STAT_BUF_LEN],
    ) -> Result<usize, FsError> {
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

    fn resolve_target(&mut self, path: &[u8]) -> Result<(Node, Vec<u8>), FsError> {
        valid_path(path)?;
        let mut logical = Vec::new();
        logical
            .try_reserve_exact(path.len())
            .map_err(|_| FsError::NoMemory)?;
        logical.push(b'/');
        let mut current = self.lower.lookup(b"/")?;
        let mut proc_kind: Option<ProcKind> = None;
        let mut count = 0usize;
        for part in path.split(|&b| b == b'/').skip(1) {
            if !current.is_directory() {
                return Err(FsError::NotDirectory);
            }
            if part.is_empty() || part == b"." {
                continue;
            }
            count += 1;
            if count > 32 {
                return Err(FsError::InvalidPath("component count"));
            }
            if part == b".." {
                match proc_kind {
                    Some(ProcKind::Root) => {
                        proc_kind = None;
                        logical.truncate(1);
                        current = self.lower.lookup(b"/")?;
                    }
                    Some(kind) => {
                        let parent = kind.parent().ok_or(FsError::NotDirectory)?;
                        let cut = logical
                            .iter()
                            .rposition(|&b| b == b'/')
                            .expect("proc parent");
                        logical.truncate(cut);
                        proc_kind = Some(parent);
                        current = Node::Proc(parent);
                    }
                    None => {
                        let cut = logical.iter().rposition(|&b| b == b'/').unwrap_or(0).max(1);
                        logical.truncate(cut);
                        current = self.lower.lookup(&logical)?;
                    }
                }
                continue;
            }
            if part.len() > 255 {
                return Err(FsError::InvalidPath("component length"));
            }
            match proc_kind {
                Some(kind) => {
                    let child = self.child(kind, part)?;
                    proc_kind = Some(child);
                    current = Node::Proc(child);
                    logical.push(b'/');
                    logical.extend_from_slice(part);
                }
                None => {
                    if logical == b"/" && part == b"proc" {
                        proc_kind = Some(ProcKind::Root);
                        current = Node::Proc(ProcKind::Root);
                        logical.extend_from_slice(b"proc");
                    } else {
                        if logical.len() > 1 {
                            logical.push(b'/');
                        }
                        logical.extend_from_slice(part);
                        current = self.lower.lookup(&logical)?;
                    }
                }
            }
        }
        if path.ends_with(b"/") && !current.is_directory() {
            return Err(FsError::NotDirectory);
        }
        Ok((current, logical))
    }

    fn content(&self, kind: ProcKind) -> Option<&[u8]> {
        match kind {
            ProcKind::Meminfo => Some(&self.meminfo[..self.meminfo_len]),
            ProcKind::Cpuinfo => Some(&self.cpuinfo[..self.cpuinfo_len]),
            ProcKind::PidMax => Some(&self.pid_max[..self.pid_max_len]),
            _ => None,
        }
    }

    fn is_proc_mutation_path(&mut self, path: &[u8]) -> Result<Option<Vec<u8>>, FsError> {
        let (parent_raw, name) = split_parent(path)?;
        let (parent, canonical_parent) = self.resolve_target(parent_raw)?;
        if !parent.is_directory() {
            return Err(FsError::NotDirectory);
        }
        if matches!(parent, Node::Proc(_)) || (canonical_parent == b"/" && name == b"proc") {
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

impl FileSystem for ReadOnlyProc<'_> {
    fn statfs(&self, node: &Node) -> Result<super::metadata::StatFs, FsError> {
        if matches!(node, Node::Proc(_)) {
            Err(FsError::Unsupported("proc filesystem statistics"))
        } else {
            self.lower.statfs(node)
        }
    }

    fn mount_vfat(&mut self, source: &[u8], target: &[u8]) -> Result<(), FsError> {
        let (node, target) = self.resolve_target(target)?;
        if matches!(node, Node::Proc(_)) {
            return Err(FsError::Busy);
        }
        drop(node);
        self.lower.mount_vfat(source, &target)
    }

    fn umount(&mut self, target: &[u8]) -> Result<(), FsError> {
        let (node, target) = self.resolve_target(target)?;
        if matches!(node, Node::Proc(_)) {
            return Err(FsError::Busy);
        }
        // The resolution itself must not hold a FAT lease during unmount.
        drop(node);
        self.lower.umount(&target)
    }

    fn chmod(&mut self, node: &Node, mode: u32) -> Result<(), FsError> {
        if matches!(node, Node::Proc(_)) {
            Err(FsError::ReadOnly)
        } else {
            self.lower.chmod(node, mode)
        }
    }
    fn chown(&mut self, node: &Node, uid: u32, gid: u32) -> Result<(), FsError> {
        if matches!(node, Node::Proc(_)) {
            Err(FsError::ReadOnly)
        } else {
            self.lower.chown(node, uid, gid)
        }
    }
    fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError> {
        Ok(self.resolve_target(path)?.0)
    }

    fn read_at(&mut self, node: &Node, offset: u64, out: &mut [u8]) -> Result<usize, FsError> {
        match node {
            Node::Proc(kind) => {
                let mut snapshot = [0; PROC_STAT_BUF_LEN];
                let content = match *kind {
                    ProcKind::Stat(key) => {
                        let len = self.stat_content(key, &mut snapshot)?;
                        &snapshot[..len]
                    }
                    ProcKind::Pid(key) => {
                        self.task(key)?;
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
            _ => self.lower.read_at(node, offset, out),
        }
    }

    fn metadata(&mut self, node: &Node) -> Result<(u64, Metadata), FsError> {
        match node {
            Node::Proc(kind) => {
                let size = match *kind {
                    ProcKind::Stat(key) => self.stat_content(key, &mut [0; PROC_STAT_BUF_LEN])?,
                    ProcKind::Pid(key) => {
                        self.task(key)?;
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
                        1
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
                    ProcKind::Pid(key) => push(ProcKind::Stat(key).inode(), 1, b"stat")?,
                    _ => {}
                }
                Ok(entries)
            }
            _ => {
                let mut entries = self.lower.read_dir(node, path)?;
                let (dev, meta) = self.lower.metadata(node)?;
                if (dev, meta.inode) == (self.lower_root_dev, self.lower_root_inode) {
                    let mut proc_name = Vec::new();
                    proc_name
                        .try_reserve_exact(4)
                        .map_err(|_| FsError::NoMemory)?;
                    proc_name.extend_from_slice(b"proc");
                    let synthetic = Entry {
                        inode: PROC_ROOT_INODE,
                        file_type: 2,
                        name: proc_name,
                    };
                    if let Some(existing) = entries.iter_mut().find(|e| e.name() == b"proc") {
                        *existing = synthetic;
                    } else {
                        entries.try_reserve(1).map_err(|_| FsError::NoMemory)?;
                        entries.push(synthetic);
                    }
                }
                Ok(entries)
            }
        }
    }

    fn writable(&self, node: &Node) -> bool {
        !matches!(node, Node::Proc(_)) && self.lower.writable(node)
    }

    fn write_at(&mut self, node: &Node, offset: u64, input: &[u8]) -> Result<usize, FsError> {
        if matches!(node, Node::Proc(_)) {
            return Err(FsError::ReadOnly);
        }
        self.lower.write_at(node, offset, input)
    }

    fn truncate(&mut self, node: &Node, size: u64) -> Result<(), FsError> {
        if matches!(node, Node::Proc(_)) {
            return Err(FsError::ReadOnly);
        }
        self.lower.truncate(node, size)
    }
    fn allocate_to(&mut self, node: &Node, end: u64, keep_size: bool) -> Result<(), FsError> {
        if matches!(node, Node::Proc(_)) {
            return Err(FsError::ReadOnly);
        }
        self.lower.allocate_to(node, end, keep_size)
    }

    fn sync_node(&mut self, node: &Node, data_only: bool) -> Result<(), FsError> {
        if matches!(node, Node::Proc(_)) {
            return Err(FsError::Unsupported("file sync"));
        }
        self.lower.sync_node(node, data_only)
    }
    fn create(&mut self, path: &[u8], kind: Kind, mode: u32) -> Result<Node, FsError> {
        let Some(lower_path) = self.is_proc_mutation_path(path)? else {
            return Err(FsError::ReadOnly);
        };
        self.lower.create(&lower_path, kind, mode)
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
}
