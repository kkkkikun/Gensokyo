//! Owned node references and a single explicit RAM mount over a lower VFS.
//!
//! This is a backend boundary, not Linux mount(2). Disk inode capabilities
//! retain their checked volume identity; memory handles retain their real
//! allocation/last-close lifetime. No path is converted to a borrowed user
//! reference. Mutable dispatch stays on the kernel root, sole hart, SIE=0.

use super::{
    ext4_file::{Node as DiskNode, ReadOnlyVolume},
    ext4_ro::{BlockRead, DirEntry, FsError},
    metadata::{Metadata, Timestamp},
    namespace::ReadOnlyNamespace,
    procfs::ProcKind,
    ramfs::{self, Kind, Limits, RamFs},
};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone)]
pub enum Node {
    Disk(DiskNode),
    Memory(ramfs::Handle),
    Proc(ProcKind),
    Device(DeviceKind),
    Fat(super::fat32::Node),
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Root,
    Rtc,
    Null,
    Zero,
    Full,
    Random,
    Urandom,
    LoopControl,
    Loop0,
}
impl DeviceKind {
    pub(super) fn inode(self) -> u64 {
        match self {
            Self::Root => 1,
            Self::Rtc => 2,
            Self::Null => 3,
            Self::Zero => 4,
            Self::Random => 5,
            Self::Urandom => 6,
            Self::LoopControl => 7,
            Self::Loop0 => 8,
            Self::Full => 9,
        }
    }
    pub(super) fn rdev(self) -> u64 {
        // Linux memory major 1, loop major 7, and misc major 10.
        match self {
            Self::Root => 0,
            Self::Rtc => (10 << 8) | 135,
            Self::Null => (1 << 8) | 3,
            Self::Zero => (1 << 8) | 5,
            Self::Full => (1 << 8) | 7,
            Self::Random => (1 << 8) | 8,
            Self::Urandom => (1 << 8) | 9,
            Self::LoopControl => (10 << 8) | 237,
            Self::Loop0 => 7 << 8,
        }
    }
}

impl Node {
    /// The stateless memory character devices with ordinary byte I/O.
    pub fn memory_device(&self) -> Option<DeviceKind> {
        match self {
            Self::Device(
                kind @ (DeviceKind::Null
                | DeviceKind::Zero
                | DeviceKind::Full
                | DeviceKind::Random
                | DeviceKind::Urandom),
            ) => Some(*kind),
            _ => None,
        }
    }

    pub fn is_directory(&self) -> bool {
        match self {
            Self::Disk(n) => n.is_directory(),
            Self::Memory(n) => n.kind() == Kind::Directory,
            Self::Proc(k) => k.is_directory(),
            Self::Device(k) => *k == DeviceKind::Root,
            Self::Fat(n) => n.is_directory(),
        }
    }
    pub fn is_regular(&self) -> bool {
        match self {
            Self::Disk(n) => n.is_regular(),
            Self::Memory(n) => n.kind() == Kind::File,
            Self::Proc(k) => !k.is_directory(),
            Self::Device(_) => false,
            Self::Fat(n) => !n.is_directory(),
        }
    }
    pub fn is_symlink(&self) -> bool {
        matches!(self, Self::Memory(n) if n.kind() == Kind::Symlink)
    }
    pub fn is_fifo(&self) -> bool {
        matches!(self, Self::Memory(n) if n.kind() == Kind::Fifo)
    }
    pub fn mode(&self) -> u16 {
        match self {
            Self::Disk(n) => n.mode(),
            Self::Memory(n) => n.mode() as u16,
            Self::Fat(n) => n.mode(),
            Self::Device(DeviceKind::Root) => 0o040555,
            Self::Device(DeviceKind::Rtc) => 0o020444,
            Self::Device(
                DeviceKind::Null
                | DeviceKind::Zero
                | DeviceKind::Full
                | DeviceKind::Random
                | DeviceKind::Urandom,
            ) => 0o020666,
            Self::Device(DeviceKind::LoopControl) => 0o020660,
            Self::Device(DeviceKind::Loop0) => 0o060660,
            Self::Proc(kind) => {
                if kind.is_directory() {
                    0o040555
                } else {
                    0o100444
                }
            }
        }
    }
}

pub struct Entry {
    pub(super) inode: u64,
    pub(super) file_type: u8,
    pub(super) name: Vec<u8>,
}
impl Entry {
    pub fn inode(&self) -> u64 {
        self.inode
    }
    pub fn file_type(&self) -> u8 {
        self.file_type
    }
    pub fn name(&self) -> &[u8] {
        &self.name
    }
}

/// One mounted namespace view, as exported to userspace by procfs.
pub struct Mount<'a> {
    pub source: &'a [u8],
    pub at: &'a [u8],
    pub kind: &'static [u8],
    pub read_only: bool,
}
impl Mount<'static> {
    fn ext4_root(source: &'static [u8]) -> Self {
        Self {
            source,
            at: b"/",
            kind: b"ext4",
            read_only: true,
        }
    }
}

pub trait FileSystem {
    fn visit_mounts(&self, _visit: &mut dyn FnMut(Mount<'_>)) {}
    fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError>;
    fn lookup_nofollow(&mut self, path: &[u8]) -> Result<Node, FsError> {
        self.lookup(path)
    }
    fn read_link(&mut self, _node: &Node) -> Result<Vec<u8>, FsError> {
        Err(FsError::InvalidName)
    }
    fn read_at(&mut self, node: &Node, offset: u64, out: &mut [u8]) -> Result<usize, FsError>;
    /// Optional batched page-level read for RAM-backed regular files.
    fn read_at_pages(
        &mut self,
        _node: &Node,
        _offset: u64,
        _count: usize,
        _visit: &mut dyn FnMut(crate::mm::shared::PageView, usize, usize) -> Result<usize, ()>,
    ) -> Option<Result<usize, FsError>> {
        None
    }
    fn metadata(&mut self, node: &Node) -> Result<(u64, Metadata), FsError>;
    fn statfs(&self, _node: &Node) -> Result<super::metadata::StatFs, FsError> {
        Err(FsError::Unsupported("filesystem statistics"))
    }
    /// Path is the caller's validated logical name, for namespace overlays.
    fn read_dir(&mut self, node: &Node, path: &[u8]) -> Result<Vec<Entry>, FsError>;
    fn partition_disk(&mut self) -> Option<&mut dyn super::partition::PartitionDisk> {
        None
    }
    fn mount_vfat(&mut self, _source: &[u8], _target: &[u8]) -> Result<(), FsError> {
        Err(FsError::Unsupported("volume mounts in this namespace"))
    }
    fn mount_tmpfs(
        &mut self,
        _source: &[u8],
        _target: &[u8],
        _readonly: bool,
    ) -> Result<(), FsError> {
        Err(FsError::Unsupported("tmpfs mounts in this namespace"))
    }
    /// True when `path` lies inside a read-only mount (e.g. `MS_RDONLY` tmpfs).
    fn is_path_readonly(&self, _path: &[u8]) -> bool {
        false
    }
    fn is_path_nosymfollow(&self, _path: &[u8]) -> bool {
        false
    }
    fn set_mount_nosymfollow(&mut self, _target: &[u8], _nosymfollow: bool) {}
    /// Distinguish mounted tmpfs subtrees from the root filesystem for EXDEV checks.
    fn mount_id(&self, _path: &[u8]) -> usize {
        0
    }
    fn umount(&mut self, _target: &[u8]) -> Result<(), FsError> {
        Err(FsError::Unsupported("volume mounts in this namespace"))
    }
    fn writable(&self, _node: &Node) -> bool {
        false
    }
    fn write_at(&mut self, _node: &Node, _offset: u64, _input: &[u8]) -> Result<usize, FsError> {
        Err(FsError::ReadOnly)
    }
    /// Optional batched page-level write for RAM-backed regular files.
    fn write_at_pages(
        &mut self,
        _node: &Node,
        _offset: u64,
        _count: usize,
        _visit: &mut dyn FnMut(crate::mm::shared::PageView, usize, usize) -> Result<usize, ()>,
    ) -> Option<Result<usize, FsError>> {
        None
    }
    fn truncate(&mut self, _node: &Node, _size: u64) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }
    /// Ensure backing covers the prefix ending at `end`. With `keep_size`,
    /// bytes past logical EOF remain invisible to file readers and mappings.
    fn allocate_to(&mut self, _node: &Node, _end: u64, _keep_size: bool) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }
    /// Complete data and required metadata, or all metadata if requested.
    /// Only backends defining their own completion semantics can succeed.
    fn sync_node(&mut self, _node: &Node, _data_only: bool) -> Result<(), FsError> {
        Err(FsError::Unsupported("file sync"))
    }
    fn chown(&mut self, _node: &Node, _uid: u32, _gid: u32) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }
    /// Resolve `dir_path` into a pure-RAMFS writable parent handle (guaranteed
    /// to have no read-only lower entries or nested mounts) plus its SGID flag,
    /// enabling O(1) cached `openat(O_CREAT)` / `unlinkat` inside one slice.
    fn resolve_pure_ram_dir(&mut self, _dir_path: &[u8]) -> Option<(ramfs::Handle, bool)> {
        None
    }
    /// Single-pass O(1) open-or-create inside a handle returned by
    /// [`Self::resolve_pure_ram_dir`].
    fn ram_dir_open_create(
        &mut self,
        _dir: &ramfs::Handle,
        _name: &[u8],
        _create: bool,
        _excl: bool,
        _trunc: bool,
        _mode: u32,
    ) -> Option<Result<(Node, bool), FsError>> {
        None
    }
    /// Single-pass O(1) non-directory unlink inside a handle returned by
    /// [`Self::resolve_pure_ram_dir`].
    fn ram_dir_unlink_file(
        &mut self,
        _dir: &ramfs::Handle,
        _name: &[u8],
    ) -> Option<Result<(), FsError>> {
        None
    }
    /// Single-pass O(1) subdirectory creation inside a handle returned by
    /// [`Self::resolve_pure_ram_dir`].
    fn ram_dir_mkdir(
        &mut self,
        _dir: &ramfs::Handle,
        _name: &[u8],
        _mode: u32,
    ) -> Option<Result<(), FsError>> {
        None
    }
    /// Single-pass O(1) empty subdirectory removal inside a handle returned by
    /// [`Self::resolve_pure_ram_dir`].
    fn ram_dir_rmdir(&mut self, _dir: &ramfs::Handle, _name: &[u8]) -> Option<Result<(), FsError>> {
        None
    }
    fn chmod(&mut self, _node: &Node, _mode: u32) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }
    /// Replace selected timestamps on a writable inode and update its ctime.
    fn set_times(
        &mut self,
        _node: &Node,
        _times: [Option<Timestamp>; 2],
        _now: Timestamp,
    ) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }
    fn create(&mut self, _path: &[u8], _kind: Kind, _mode: u32) -> Result<Node, FsError> {
        Err(FsError::ReadOnly)
    }
    fn create_symlink(&mut self, _path: &[u8], _target: &[u8]) -> Result<Node, FsError> {
        Err(FsError::ReadOnly)
    }
    fn hard_link(&mut self, _target: &Node, _linkpath: &[u8]) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }
    fn rename(&mut self, _old: &[u8], _new: &[u8], _no_replace: bool) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }
    fn remove(&mut self, _path: &[u8], _kind: Kind) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }
}

fn disk(node: &Node) -> Result<&DiskNode, FsError> {
    match node {
        Node::Disk(n) => Ok(n),
        _ => Err(FsError::ForeignNode),
    }
}
fn copy(bytes: &[u8]) -> Result<Vec<u8>, FsError> {
    let mut out = Vec::new();
    out.try_reserve_exact(bytes.len())
        .map_err(|_| FsError::NoMemory)?;
    out.extend_from_slice(bytes);
    Ok(out)
}
fn entries(original: Vec<DirEntry>) -> Result<Vec<Entry>, FsError> {
    let mut out = Vec::new();
    out.try_reserve_exact(original.len())
        .map_err(|_| FsError::NoMemory)?;
    for entry in original {
        out.push(Entry {
            inode: u64::from(entry.inode()),
            file_type: entry.file_type(),
            name: copy(entry.name())?,
        });
    }
    Ok(out)
}
impl<D: BlockRead> FileSystem for ReadOnlyVolume<D> {
    fn visit_mounts(&self, visit: &mut dyn FnMut(Mount<'_>)) {
        visit(Mount::ext4_root(self.device().root_source()));
    }
    fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError> {
        ReadOnlyVolume::lookup(self, path).map(Node::Disk)
    }
    fn statfs(&self, node: &Node) -> Result<super::metadata::StatFs, FsError> {
        ReadOnlyVolume::statfs(self, disk(node)?)
    }
    fn read_at(&mut self, node: &Node, offset: u64, out: &mut [u8]) -> Result<usize, FsError> {
        ReadOnlyVolume::read_at(self, disk(node)?, offset, out)
    }
    fn metadata(&mut self, node: &Node) -> Result<(u64, Metadata), FsError> {
        let dev =
            super::metadata::anonymous_device(self.identity() as u64).ok_or(FsError::Overflow)?;
        ReadOnlyVolume::metadata(self, disk(node)?).map(|data| (dev, data))
    }
    fn read_dir(&mut self, node: &Node, _path: &[u8]) -> Result<Vec<Entry>, FsError> {
        entries(ReadOnlyVolume::read_dir(self, disk(node)?)?)
    }
}
impl<D: BlockRead> FileSystem for ReadOnlyNamespace<'_, '_, D> {
    fn visit_mounts(&self, visit: &mut dyn FnMut(Mount<'_>)) {
        visit(Mount::ext4_root(self.root_source()));
    }
    fn partition_disk(&mut self) -> Option<&mut dyn super::partition::PartitionDisk> {
        ReadOnlyNamespace::partition_disk(self)
    }

    fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError> {
        ReadOnlyNamespace::lookup(self, path).map(Node::Disk)
    }
    fn statfs(&self, node: &Node) -> Result<super::metadata::StatFs, FsError> {
        ReadOnlyNamespace::statfs(self, disk(node)?)
    }
    fn read_at(&mut self, node: &Node, offset: u64, out: &mut [u8]) -> Result<usize, FsError> {
        ReadOnlyNamespace::read_at(self, disk(node)?, offset, out)
    }
    fn metadata(&mut self, node: &Node) -> Result<(u64, Metadata), FsError> {
        ReadOnlyNamespace::metadata(self, disk(node)?)
    }
    fn read_dir(&mut self, node: &Node, path: &[u8]) -> Result<Vec<Entry>, FsError> {
        entries(ReadOnlyNamespace::read_dir(self, disk(node)?, path)?)
    }
}

pub(super) fn ram_error(error: ramfs::Error) -> FsError {
    match error {
        ramfs::Error::Invalid => FsError::InvalidName,
        ramfs::Error::NameTooLong => FsError::InvalidPath("component length"),
        ramfs::Error::NotFound => FsError::NotFound,
        ramfs::Error::NotDirectory => FsError::NotDirectory,
        ramfs::Error::IsDirectory => FsError::IsDirectory,
        ramfs::Error::Exists => FsError::AlreadyExists,
        ramfs::Error::NotEmpty => FsError::DirectoryNotEmpty,
        ramfs::Error::NoMemory => FsError::NoMemory,
        ramfs::Error::NoSpace => FsError::NoSpace,
        ramfs::Error::TooLarge => FsError::FileTooLarge,
        ramfs::Error::ForeignNode => FsError::ForeignNode,
        ramfs::Error::Busy => FsError::Busy,
        ramfs::Error::Overflow => FsError::Overflow,
        ramfs::Error::Permission => FsError::Permission,
    }
}
pub(super) fn ram_file_type(kind: Kind) -> u8 {
    match kind {
        Kind::File => 1,
        Kind::Directory => 2,
        Kind::Fifo => 5,
        Kind::Symlink => 7,
    }
}
fn valid_path(path: &[u8]) -> Result<(), FsError> {
    if path.is_empty() || path[0] != b'/' || path.len() > 4096 || path.contains(&0) {
        return Err(FsError::InvalidPath("absolute bounded path"));
    }
    Ok(())
}
fn parent_path(path: &[u8]) -> Result<(&[u8], &[u8]), FsError> {
    valid_path(path)?;
    let split = path
        .iter()
        .rposition(|&b| b == b'/')
        .ok_or(FsError::InvalidName)?;
    if split == path.len() - 1 {
        return Err(FsError::InvalidName);
    }
    Ok((&path[..split.max(1)], &path[split + 1..]))
}

/// Only after the parent has been resolved with directory checks. Stripping
/// dotdot before resolution could incorrectly accept /regular/../new.
fn canonical_validated(path: &[u8]) -> Result<Vec<u8>, FsError> {
    let mut out = Vec::new();
    out.try_reserve_exact(path.len())
        .map_err(|_| FsError::NoMemory)?;
    out.push(b'/');
    for part in path.split(|&b| b == b'/').skip(1) {
        if part.is_empty() || part == b"." {
            continue;
        }
        if part == b".." {
            let cut = out.iter().rposition(|&b| b == b'/').unwrap_or(0).max(1);
            out.truncate(cut);
        } else {
            if out.len() > 1 {
                out.push(b'/');
            }
            out.extend_from_slice(part);
        }
    }
    Ok(out)
}

static MEMORY_MINOR: AtomicUsize = AtomicUsize::new(1 << 19);
pub const PROC_DEVICE_MINOR: u64 = (1 << 20) - 1;
pub(super) const DEVICE_FS_MINOR: u64 = PROC_DEVICE_MINOR - 1;
use crate::mm::shared::PageSource;

pub struct MemoryVolume {
    pub(super) fs: RamFs,
    device: u64,
}
impl MemoryVolume {
    pub fn new(limits: Limits, now: Timestamp) -> Result<Self, FsError> {
        Self::with_backing(limits, now, PageSource::Heap)
    }
    pub fn with_backing(
        limits: Limits,
        now: Timestamp,
        source: PageSource,
    ) -> Result<Self, FsError> {
        let fs = RamFs::with_backing(limits, now, source).map_err(ram_error)?;
        let minor = MEMORY_MINOR
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < DEVICE_FS_MINOR as usize).then_some(n + 1)
            })
            .map_err(|_| FsError::Exhausted)?;
        let device = super::metadata::anonymous_device(minor as u64).ok_or(FsError::Overflow)?;
        fs.set_device(device);
        Ok(Self { fs, device })
    }
    fn own(&self, node: &Node) -> bool {
        matches!(node,Node::Memory(n) if self.fs.owns(n))
    }
    fn handle<'n>(&self, node: &'n Node) -> Result<&'n ramfs::Handle, FsError> {
        match node {
            Node::Memory(n) if self.fs.owns(n) => Ok(n),
            _ => Err(FsError::ForeignNode),
        }
    }
    pub fn set_time(&mut self, now: Timestamp) -> Result<(), FsError> {
        self.fs.set_time(now).map_err(ram_error)
    }
}
impl FileSystem for MemoryVolume {
    fn statfs(&self, node: &Node) -> Result<super::metadata::StatFs, FsError> {
        self.handle(node)?;
        const BLOCK: usize = 4096;
        const RAMFS_MAGIC: u64 = 0x8584_58f6;
        let limits = self.fs.limits();
        let usage = self.fs.usage();
        let free = (limits.data_capacity - usage.data_capacity) / BLOCK;
        Ok(super::metadata::StatFs {
            magic: RAMFS_MAGIC,
            block_size: BLOCK as u64,
            blocks: (limits.data_capacity / BLOCK) as u64,
            free_blocks: free as u64,
            available_blocks: free as u64,
            inodes: limits.nodes as u64,
            free_inodes: (limits.nodes - usage.nodes) as u64,
            id: self.device,
            name_max: 255,
            read_only: false,
        })
    }
    fn chmod(&mut self, node: &Node, mode: u32) -> Result<(), FsError> {
        let handle = self.handle(node)?.clone();
        self.fs.chmod(&handle, mode).map_err(ram_error)
    }
    fn chown(&mut self, node: &Node, uid: u32, gid: u32) -> Result<(), FsError> {
        let handle = self.handle(node)?.clone();
        self.fs.chown(&handle, uid, gid).map_err(ram_error)
    }
    fn set_times(
        &mut self,
        node: &Node,
        times: [Option<Timestamp>; 2],
        now: Timestamp,
    ) -> Result<(), FsError> {
        let handle = self.handle(node)?.clone();
        self.fs.set_times(&handle, times, now).map_err(ram_error)
    }
    fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError> {
        valid_path(path)?;
        let mut node = self.fs.root();
        let mut count = 0;
        for name in path.split(|&b| b == b'/').skip(1) {
            if node.kind() != Kind::Directory {
                return Err(FsError::NotDirectory);
            }
            if name.is_empty() {
                continue;
            }
            count += 1;
            if count > 32 {
                return Err(FsError::InvalidPath("component count"));
            }
            node = self.fs.lookup(&node, name).map_err(ram_error)?;
        }
        Ok(Node::Memory(node))
    }
    fn read_at(&mut self, node: &Node, offset: u64, out: &mut [u8]) -> Result<usize, FsError> {
        self.fs
            .read_at(self.handle(node)?, offset, out)
            .map_err(ram_error)
    }
    fn read_at_pages(
        &mut self,
        node: &Node,
        offset: u64,
        count: usize,
        visit: &mut dyn FnMut(crate::mm::shared::PageView, usize, usize) -> Result<usize, ()>,
    ) -> Option<Result<usize, FsError>> {
        let handle = match self.handle(node) {
            Ok(h) => h,
            Err(e) => return Some(Err(e)),
        };
        Some(
            self.fs
                .read_at_pages(handle, offset, count, visit)
                .map_err(ram_error),
        )
    }
    fn metadata(&mut self, node: &Node) -> Result<(u64, Metadata), FsError> {
        self.fs
            .metadata(self.handle(node)?)
            .map(|m| (self.device, m))
            .map_err(ram_error)
    }
    fn read_dir(&mut self, node: &Node, _path: &[u8]) -> Result<Vec<Entry>, FsError> {
        let original = self.fs.read_dir(self.handle(node)?).map_err(ram_error)?;
        let mut out = Vec::new();
        out.try_reserve_exact(original.len())
            .map_err(|_| FsError::NoMemory)?;
        for entry in original {
            out.push(Entry {
                inode: entry.inode,
                file_type: ram_file_type(entry.kind),
                name: entry.name,
            });
        }
        Ok(out)
    }
    fn writable(&self, node: &Node) -> bool {
        self.own(node)
    }
    fn write_at(&mut self, node: &Node, offset: u64, input: &[u8]) -> Result<usize, FsError> {
        let handle = self.handle(node)?.clone();
        self.fs.write_at(&handle, offset, input).map_err(ram_error)
    }
    fn write_at_pages(
        &mut self,
        node: &Node,
        offset: u64,
        count: usize,
        visit: &mut dyn FnMut(crate::mm::shared::PageView, usize, usize) -> Result<usize, ()>,
    ) -> Option<Result<usize, FsError>> {
        let handle = match self.handle(node) {
            Ok(h) => h.clone(),
            Err(e) => return Some(Err(e)),
        };
        Some(
            self.fs
                .write_at_pages(&handle, offset, count, visit)
                .map_err(ram_error),
        )
    }
    fn truncate(&mut self, node: &Node, size: u64) -> Result<(), FsError> {
        let handle = self.handle(node)?.clone();
        self.fs.truncate(&handle, size).map_err(ram_error)
    }
    fn allocate_to(&mut self, node: &Node, end: u64, keep_size: bool) -> Result<(), FsError> {
        let handle = self.handle(node)?.clone();
        self.fs
            .allocate_to(&handle, end, keep_size)
            .map_err(ram_error)
    }
    fn sync_node(&mut self, node: &Node, _data_only: bool) -> Result<(), FsError> {
        // Validate ownership, including unlinked nodes still held by an FD.
        // RAM writes and shared aliases update the inode in place. There
        // is no separate cache, writeback queue or backing block device.
        self.handle(node)?;
        Ok(())
    }
    fn create(&mut self, path: &[u8], kind: Kind, mode: u32) -> Result<Node, FsError> {
        let (parent, name) = parent_path(path)?;
        let parent = self.lookup(parent)?;
        let handle = self.handle(&parent)?.clone();
        self.fs
            .create(&handle, name, kind, mode)
            .map(Node::Memory)
            .map_err(ram_error)
    }
    fn read_link(&mut self, node: &Node) -> Result<Vec<u8>, FsError> {
        self.fs.read_link(self.handle(node)?).map_err(ram_error)
    }
    fn create_symlink(&mut self, path: &[u8], target: &[u8]) -> Result<Node, FsError> {
        let (parent, name) = parent_path(path)?;
        let parent = self.lookup(parent)?;
        let handle = self.handle(&parent)?.clone();
        self.fs
            .create_symlink(&handle, name, target)
            .map(Node::Memory)
            .map_err(ram_error)
    }
    fn hard_link(&mut self, target: &Node, linkpath: &[u8]) -> Result<(), FsError> {
        let target_handle = self.handle(target)?.clone();
        let (parent, name) = parent_path(linkpath)?;
        let parent = self.lookup(parent)?;
        let parent_handle = self.handle(&parent)?.clone();
        self.fs
            .link(&parent_handle, name, &target_handle)
            .map_err(ram_error)
    }
    fn rename(&mut self, old: &[u8], new: &[u8], no_replace: bool) -> Result<(), FsError> {
        let (old_parent, old_name) = parent_path(old)?;
        let (new_parent, new_name) = parent_path(new)?;
        if matches!(old_name, b"." | b"..") || matches!(new_name, b"." | b"..") {
            return Err(FsError::InvalidName);
        }
        let old_parent = self.lookup(old_parent)?;
        let new_parent = self.lookup(new_parent)?;
        let old_parent = self.handle(&old_parent)?.clone();
        let new_parent = self.handle(&new_parent)?.clone();
        self.fs
            .rename((&old_parent, old_name), (&new_parent, new_name), no_replace)
            .map_err(ram_error)
    }
    fn remove(&mut self, path: &[u8], kind: Kind) -> Result<(), FsError> {
        let (parent, name) = parent_path(path)?;
        let parent = self.lookup(parent)?;
        let handle = self.handle(&parent)?.clone();
        self.fs.remove(&handle, name, kind).map_err(ram_error)
    }
}

/// One explicit directory mount. The lower namespace is exclusively borrowed
/// for this lifetime. No global backend, pointer cast or test-name policy.
pub struct RamMount<'a> {
    lower: &'a mut dyn FileSystem,
    at: Vec<u8>,
    memory: MemoryVolume,
}
impl<'a> RamMount<'a> {
    pub fn new(
        lower: &'a mut dyn FileSystem,
        at: &[u8],
        limits: Limits,
        now: Timestamp,
    ) -> Result<Self, FsError> {
        Self::with_backing(lower, at, limits, now, PageSource::Heap)
    }
    pub fn with_backing(
        lower: &'a mut dyn FileSystem,
        at: &[u8],
        limits: Limits,
        now: Timestamp,
        source: PageSource,
    ) -> Result<Self, FsError> {
        valid_path(at)?;
        if at == b"/"
            || at.ends_with(b"/")
            || at[1..]
                .split(|&b| b == b'/')
                .any(|part| part.is_empty() || part == b"." || part == b"..")
        {
            return Err(FsError::InvalidPath("canonical mount path"));
        }
        let (parent, _) = parent_path(at)?;
        if !lower.lookup(parent)?.is_directory() {
            return Err(FsError::NotDirectory);
        }
        match lower.lookup(at) {
            Ok(n) if !n.is_directory() => return Err(FsError::NotDirectory),
            Ok(_) | Err(FsError::NotFound) => {}
            Err(e) => return Err(e),
        }
        Ok(Self {
            lower,
            at: copy(at)?,
            memory: MemoryVolume::with_backing(limits, now, source)?,
        })
    }
    fn physical(&mut self, path: &[u8]) -> Result<Node, FsError> {
        if path == self.at || (path.starts_with(&self.at) && path.get(self.at.len()) == Some(&b'/'))
        {
            let suffix = &path[self.at.len()..];
            self.memory
                .lookup(if suffix.is_empty() { b"/" } else { suffix })
        } else {
            self.lower.lookup(path)
        }
    }
}
impl FileSystem for RamMount<'_> {
    fn visit_mounts(&self, visit: &mut dyn FnMut(Mount<'_>)) {
        self.lower.visit_mounts(visit);
        visit(Mount {
            source: b"ramfs",
            at: &self.at,
            kind: b"ramfs",
            read_only: false,
        });
    }

    fn statfs(&self, node: &Node) -> Result<super::metadata::StatFs, FsError> {
        if self.memory.own(node) {
            self.memory.statfs(node)
        } else {
            self.lower.statfs(node)
        }
    }

    fn chmod(&mut self, node: &Node, mode: u32) -> Result<(), FsError> {
        if self.memory.own(node) {
            self.memory.chmod(node, mode)
        } else {
            self.lower.chmod(node, mode)
        }
    }
    fn chown(&mut self, node: &Node, uid: u32, gid: u32) -> Result<(), FsError> {
        if self.memory.own(node) {
            self.memory.chown(node, uid, gid)
        } else {
            self.lower.chown(node, uid, gid)
        }
    }
    fn set_times(
        &mut self,
        node: &Node,
        times: [Option<Timestamp>; 2],
        now: Timestamp,
    ) -> Result<(), FsError> {
        if self.memory.own(node) {
            self.memory.set_times(node, times, now)
        } else {
            self.lower.set_times(node, times, now)
        }
    }
    fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError> {
        valid_path(path)?;
        let mut logical = Vec::new();
        logical
            .try_reserve_exact(path.len())
            .map_err(|_| FsError::NoMemory)?;
        logical.push(b'/');
        let mut current = self.physical(b"/")?;
        let mut count = 0;
        for part in path.split(|&b| b == b'/').skip(1) {
            if !current.is_directory() {
                return Err(FsError::NotDirectory);
            }
            if part.is_empty() {
                continue;
            }
            count += 1;
            if count > 32 {
                return Err(FsError::InvalidPath("component count"));
            }
            if part == b"." {
                continue;
            }
            if part == b".." {
                let cut = logical.iter().rposition(|&b| b == b'/').unwrap_or(0).max(1);
                logical.truncate(cut);
            } else {
                if logical.len() > 1 {
                    logical.push(b'/');
                }
                logical.extend_from_slice(part);
            }
            current = self.physical(&logical)?;
        }
        Ok(current)
    }
    fn read_at(&mut self, node: &Node, offset: u64, out: &mut [u8]) -> Result<usize, FsError> {
        if self.memory.own(node) {
            self.memory.read_at(node, offset, out)
        } else {
            self.lower.read_at(node, offset, out)
        }
    }
    fn read_at_pages(
        &mut self,
        node: &Node,
        offset: u64,
        count: usize,
        visit: &mut dyn FnMut(crate::mm::shared::PageView, usize, usize) -> Result<usize, ()>,
    ) -> Option<Result<usize, FsError>> {
        if self.memory.own(node) {
            self.memory.read_at_pages(node, offset, count, visit)
        } else {
            self.lower.read_at_pages(node, offset, count, visit)
        }
    }
    fn metadata(&mut self, node: &Node) -> Result<(u64, Metadata), FsError> {
        if self.memory.own(node) {
            self.memory.metadata(node)
        } else {
            self.lower.metadata(node)
        }
    }
    fn read_dir(&mut self, node: &Node, path: &[u8]) -> Result<Vec<Entry>, FsError> {
        let (parent, name) = parent_path(&self.at)?;
        if self.memory.own(node) {
            let mut entries = self.memory.read_dir(node, path)?;
            // A mounted root's parent belongs to the containing namespace,
            // not to the RAM backend's self-parented standalone root.
            if self.memory.metadata(node)?.1.inode == 1 {
                let parent_node = self.lower.lookup(parent)?;
                let inode = self.lower.metadata(&parent_node)?.1.inode;
                if let Some(dotdot) = entries.iter_mut().find(|e| e.name == b"..") {
                    dotdot.inode = inode;
                }
            }
            return Ok(entries);
        }
        let mut entries = self.lower.read_dir(node, path)?;
        let parent_node = self.lower.lookup(parent)?;
        // Match the actual directory identity: aliases such as /./ must
        // expose the mount entry too. The supplied path is not an inode.
        let actual = self.lower.metadata(node)?;
        let expected = self.lower.metadata(&parent_node)?;
        if (actual.0, actual.1.inode) == (expected.0, expected.1.inode) {
            let root = self.memory.lookup(b"/")?;
            let inode = self.memory.metadata(&root)?.1.inode;
            let entry = Entry {
                inode,
                file_type: 2,
                name: copy(name)?,
            };
            if let Some(old) = entries.iter_mut().find(|e| e.name == name) {
                *old = entry;
            } else {
                entries.try_reserve(1).map_err(|_| FsError::NoMemory)?;
                entries.push(entry);
            }
        }
        Ok(entries)
    }
    fn writable(&self, node: &Node) -> bool {
        if self.memory.own(node) {
            true
        } else {
            self.lower.writable(node)
        }
    }
    fn write_at(&mut self, node: &Node, offset: u64, input: &[u8]) -> Result<usize, FsError> {
        if self.memory.own(node) {
            self.memory.write_at(node, offset, input)
        } else {
            self.lower.write_at(node, offset, input)
        }
    }
    fn write_at_pages(
        &mut self,
        node: &Node,
        offset: u64,
        count: usize,
        visit: &mut dyn FnMut(crate::mm::shared::PageView, usize, usize) -> Result<usize, ()>,
    ) -> Option<Result<usize, FsError>> {
        if self.memory.own(node) {
            self.memory.write_at_pages(node, offset, count, visit)
        } else {
            self.lower.write_at_pages(node, offset, count, visit)
        }
    }
    fn truncate(&mut self, node: &Node, size: u64) -> Result<(), FsError> {
        if self.memory.own(node) {
            self.memory.truncate(node, size)
        } else {
            self.lower.truncate(node, size)
        }
    }
    fn allocate_to(&mut self, node: &Node, end: u64, keep_size: bool) -> Result<(), FsError> {
        if self.memory.own(node) {
            self.memory.allocate_to(node, end, keep_size)
        } else {
            self.lower.allocate_to(node, end, keep_size)
        }
    }
    fn sync_node(&mut self, node: &Node, data_only: bool) -> Result<(), FsError> {
        if self.memory.own(node) {
            self.memory.sync_node(node, data_only)
        } else {
            self.lower.sync_node(node, data_only)
        }
    }
    fn create(&mut self, path: &[u8], kind: Kind, mode: u32) -> Result<Node, FsError> {
        let (parent, name) = parent_path(path)?;
        let parent = self.lookup(parent)?;
        let canonical = canonical_validated(path)?;
        if canonical == self.at {
            return Err(FsError::AlreadyExists);
        }
        if self.memory.own(&parent) {
            let handle = self.memory.handle(&parent)?.clone();
            self.memory
                .fs
                .create(&handle, name, kind, mode)
                .map(Node::Memory)
                .map_err(ram_error)
        } else {
            self.lower.create(&canonical, kind, mode)
        }
    }
    fn rename(&mut self, old: &[u8], new: &[u8], no_replace: bool) -> Result<(), FsError> {
        let (old_parent, old_name) = parent_path(old)?;
        let (new_parent, new_name) = parent_path(new)?;
        if matches!(old_name, b"." | b"..") || matches!(new_name, b"." | b"..") {
            return Err(FsError::InvalidName);
        }
        let old_parent = self.lookup(old_parent)?;
        let new_parent = self.lookup(new_parent)?;
        if !old_parent.is_directory() || !new_parent.is_directory() {
            return Err(FsError::NotDirectory);
        }
        let old = canonical_validated(old)?;
        let new = canonical_validated(new)?;
        if old == self.at || new == self.at {
            return Err(FsError::Busy);
        }
        match (self.memory.own(&old_parent), self.memory.own(&new_parent)) {
            (true, true) => {
                let old_parent = self.memory.handle(&old_parent)?.clone();
                let new_parent = self.memory.handle(&new_parent)?.clone();
                self.memory
                    .fs
                    .rename((&old_parent, old_name), (&new_parent, new_name), no_replace)
                    .map_err(ram_error)
            }
            (false, false) => self.lower.rename(&old, &new, no_replace),
            _ => Err(FsError::CrossDevice),
        }
    }
    fn remove(&mut self, path: &[u8], kind: Kind) -> Result<(), FsError> {
        if path == self.at {
            return Err(FsError::Busy);
        }
        let (parent, name) = parent_path(path)?;
        let parent = self.lookup(parent)?;
        if name == b"." || name == b".." {
            return Err(FsError::InvalidName);
        }
        let canonical = canonical_validated(path)?;
        if canonical == self.at {
            return Err(FsError::Busy);
        }
        // A virtual mount entry makes its containing directories nonempty,
        // even when that entry has no physical lower counterpart.
        if kind == Kind::Directory
            && self.at.starts_with(&canonical)
            && self.at.get(canonical.len()) == Some(&b'/')
        {
            return Err(FsError::DirectoryNotEmpty);
        }
        if self.memory.own(&parent) {
            let handle = self.memory.handle(&parent)?.clone();
            self.memory
                .fs
                .remove(&handle, name, kind)
                .map_err(ram_error)
        } else {
            self.lower.remove(&canonical, kind)
        }
    }
}

/// Trusted mount/backend exercise used by both host and bare-metal probes.
#[cfg(feature = "ramfs-probe")]
pub fn check_mounts() {
    for _ in 0..32 {
        let mut lower = MemoryVolume::new(Limits::default(), Timestamp::default()).unwrap();
        let existing = lower.create(b"/base", Kind::File, 0o600).unwrap();
        lower.write_at(&existing, 0, b"lower").unwrap();
        let mut mounted =
            RamMount::new(&mut lower, b"/tmp", Limits::default(), Timestamp::default()).unwrap();
        let file = mounted.create(b"/tmp/file", Kind::File, 0o640).unwrap();
        mounted.write_at(&file, 2, b"upper").unwrap();
        let root = mounted.lookup(b"/").unwrap();
        assert!(mounted
            .read_dir(&root, b"/")
            .unwrap()
            .iter()
            .any(|e| e.name() == b"tmp"));
        let escaped = mounted
            .create(b"/tmp/../created", Kind::File, 0o600)
            .unwrap();
        mounted.write_at(&escaped, 0, b"ok").unwrap();
        assert!(mounted.lookup(b"/created").is_ok());
        assert_eq!(
            mounted.lookup(b"/base/../tmp").err(),
            Some(FsError::NotDirectory)
        );
        assert_eq!(
            mounted.remove(b"/tmp/../tmp", Kind::Directory),
            Err(FsError::Busy)
        );
        mounted.remove(b"/tmp/file", Kind::File).unwrap();
        assert_eq!(mounted.metadata(&file).unwrap().1.links, 0);
        let mut bytes = [0; 7];
        assert_eq!(mounted.read_at(&file, 0, &mut bytes), Ok(7));
        assert_eq!(&bytes, b"\0\0upper");
        let mut base = [0; 5];
        assert_eq!(mounted.read_at(&existing, 0, &mut base), Ok(5));
        assert_eq!(&base, b"lower");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct ReadOnly<'a>(&'a mut MemoryVolume);
    impl FileSystem for ReadOnly<'_> {
        fn lookup(&mut self, p: &[u8]) -> Result<Node, FsError> {
            self.0.lookup(p)
        }
        fn metadata(&mut self, n: &Node) -> Result<(u64, Metadata), FsError> {
            self.0.metadata(n)
        }
        fn read_at(&mut self, n: &Node, o: u64, b: &mut [u8]) -> Result<usize, FsError> {
            self.0.read_at(n, o, b)
        }
        fn read_dir(&mut self, n: &Node, p: &[u8]) -> Result<Vec<Entry>, FsError> {
            self.0.read_dir(n, p)
        }
    }
    fn volume() -> MemoryVolume {
        MemoryVolume::new(Limits::default(), Timestamp::default()).unwrap()
    }
    #[test]
    fn writable_mount_preserves_lower_bytes_and_has_real_metadata() {
        let mut lower = volume();
        let file = lower.create(b"/file", Kind::File, 0o640).unwrap();
        lower.write_at(&file, 0, b"disk").unwrap();
        let mut ro = ReadOnly(&mut lower);
        let mut mount =
            RamMount::new(&mut ro, b"/tmp", Limits::default(), Timestamp::default()).unwrap();
        let root = mount.lookup(b"/").unwrap();
        let tmp = mount.lookup(b"/tmp").unwrap();
        assert_ne!(
            mount.metadata(&root).unwrap().0,
            mount.metadata(&tmp).unwrap().0
        );
        assert!(mount
            .read_dir(&root, b"/")
            .unwrap()
            .iter()
            .any(|e| e.name() == b"tmp"));
        let data = mount.create(b"/tmp/data", Kind::File, 0o600).unwrap();
        mount.write_at(&data, 0, b"abc").unwrap();
        assert_eq!(mount.metadata(&data).unwrap().1.size, 3);
        assert_eq!(mount.write_at(&file, 0, b"x"), Err(FsError::ReadOnly));
        let mut b = [0; 4];
        assert_eq!(mount.read_at(&file, 0, &mut b), Ok(4));
        assert_eq!(&b, b"disk");
    }
    #[test]
    fn traversal_checks_type_before_dotdot_and_crosses_mount_parent() {
        let mut lower = volume();
        lower.create(b"/file", Kind::File, 0o600).unwrap();
        let mut mount =
            RamMount::new(&mut lower, b"/tmp", Limits::default(), Timestamp::default()).unwrap();
        mount.create(b"/tmp/a", Kind::Directory, 0o755).unwrap();
        mount.create(b"/tmp/a/data", Kind::File, 0o600).unwrap();
        assert!(mount.lookup(b"/tmp/a/../../file").is_ok());
        assert_eq!(
            mount.lookup(b"/file/../tmp").err(),
            Some(FsError::NotDirectory)
        );
        assert_eq!(
            mount.lookup(b"/tmp/a/data/").err(),
            Some(FsError::NotDirectory)
        );
        assert_eq!(mount.remove(b"/tmp", Kind::Directory), Err(FsError::Busy));
    }
    #[test]
    fn unlinked_open_nodes_are_distinct_from_recreated_names() {
        let mut lower = volume();
        let mut mount =
            RamMount::new(&mut lower, b"/tmp", Limits::default(), Timestamp::default()).unwrap();
        let old = mount.create(b"/tmp/file", Kind::File, 0o600).unwrap();
        mount.write_at(&old, 0, b"old").unwrap();
        mount.remove(b"/tmp/file", Kind::File).unwrap();
        let new = mount.create(b"/tmp/file", Kind::File, 0o600).unwrap();
        assert_ne!(
            mount.metadata(&old).unwrap().1.inode,
            mount.metadata(&new).unwrap().1.inode
        );
        assert_eq!(mount.metadata(&old).unwrap().1.links, 0);
        let mut b = [0; 3];
        assert_eq!(mount.read_at(&old, 0, &mut b), Ok(3));
        assert_eq!(&b, b"old");
        let mut other = volume();
        let foreign = other.lookup(b"/").unwrap();
        assert_eq!(mount.metadata(&foreign).err(), Some(FsError::ForeignNode));
    }

    #[test]
    fn mutations_leaving_mount_use_the_resolved_lower_path() {
        let mut lower = volume();
        let mut mount =
            RamMount::new(&mut lower, b"/tmp", Limits::default(), Timestamp::default()).unwrap();
        let file = mount.create(b"/tmp/../created", Kind::File, 0o600).unwrap();
        mount.write_at(&file, 0, b"x").unwrap();
        assert!(mount.lookup(b"/created").is_ok());
        assert_eq!(
            mount.remove(b"/tmp/../tmp", Kind::Directory),
            Err(FsError::Busy)
        );
        mount.remove(b"/tmp/../created", Kind::File).unwrap();
        assert_eq!(mount.metadata(&file).unwrap().1.links, 0);
    }

    #[test]
    fn readdir_uses_mount_parent_and_directory_identity_for_aliases() {
        let mut lower = volume();
        lower.create(b"/container", Kind::Directory, 0o755).unwrap();
        let mut mount = RamMount::new(
            &mut lower,
            b"/container/tmp",
            Limits::default(),
            Timestamp::default(),
        )
        .unwrap();
        let parent = mount.lookup(b"/container").unwrap();
        let inode = mount.metadata(&parent).unwrap().1.inode;
        let root = mount.lookup(b"/container/tmp").unwrap();
        let entries = mount.read_dir(&root, b"/container/tmp").unwrap();
        assert_eq!(
            entries.iter().find(|e| e.name() == b"..").unwrap().inode(),
            inode
        );
        let entries = mount.read_dir(&parent, b"/container/.").unwrap();
        assert!(entries.iter().any(|e| e.name() == b"tmp"));
        assert_eq!(
            mount.create(b"/container/tmp", Kind::File, 0o600).err(),
            Some(FsError::AlreadyExists)
        );
        assert_eq!(
            mount.remove(b"/container", Kind::Directory),
            Err(FsError::DirectoryNotEmpty)
        );
        assert!(mount.lookup(b"/container/tmp").is_ok());
    }
}
