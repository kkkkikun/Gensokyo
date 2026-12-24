//! Additive, boot-owned RAM entries over an unchanged read-only lower tree.
//!
//! Existing lower files are never copied up, modified or removed. New entries
//! may be created in any resolved directory and retain real open-unlink
//! lifetimes. Lower-directory identity is preserved; aliases of the same
//! (device,inode) share additions. Renames move RAM entries only.
//! The owner outlives each borrowed namespace and each process family. Sole
//! hart, SIE=0 and inactive user roots are required, as for the RAM backend.

use super::{
    ext4_ro::FsError,
    fat32,
    metadata::{Metadata, Timestamp},
    ramfs::{Handle, Kind, Limits, Usage},
    vfs::{Entry, FileSystem, MemoryVolume, Mount, Node},
};
use crate::mm::shared::PageSource;
use alloc::{rc::Rc, vec::Vec};

struct Shadow {
    key: (u64, u64),
    directory: Handle,
}

struct FatMount {
    path: Vec<u8>,
    mountpoint: (u64, u64),
    volume: Rc<fat32::Volume>,
}

struct TmpfsMount {
    path: Vec<u8>,
    source: Vec<u8>,
    readonly: bool,
    nosymfollow: bool,
}

/// This owner holds only filesystem data, never user address spaces or FDs.
/// Internal shadow directories are quota-charged caches, not visible inodes.
pub struct RootState {
    memory: MemoryVolume,
    shadows: Vec<Shadow>,
    fat: Option<FatMount>,
    tmpfs_mounts: Vec<TmpfsMount>,
}
impl RootState {
    pub fn new(source: PageSource) -> Result<Self, FsError> {
        let mut limits = Limits {
            nodes: 256,
            ..Limits::default()
        };
        if matches!(source, PageSource::Frames(..)) {
            // Charge benchmark-sized payloads (e.g. iozone 4 MiB, UnixBench
            // fstime 32 MiB copy pairs, and lmbench lat_fs multi-ten-thousand-file
            // bursts when init_timing falls back to ENOUGH=1_000_000us under host
            // jitter) to the frame pool. Heap-only fixtures keep the smaller
            // defaults and never reserve this budget.
            // Include 12 KiB (3 pages) for seeded /etc/passwd, /etc/group, and
            // /etc/kconfig so user workloads retain the full 256 MiB frame quota.
            // Keep `file_bytes == 256 MiB` matching available `statfs` space so
            // single-file writers sized from `f_bavail` (e.g. LTP `fsync02`)
            // never hit `EFBIG` below reported free capacity.
            limits.nodes = 65536;
            limits.data_capacity = 256 * 1024 * 1024 + 12288;
            limits.file_bytes = 256 * 1024 * 1024;
        }
        Ok(Self {
            memory: MemoryVolume::with_backing(limits, Timestamp::default(), source)?,
            shadows: Vec::new(),
            fat: None,
            tmpfs_mounts: Vec::new(),
        })
    }
    pub fn retained_frames(&self) -> usize {
        self.memory.fs.retained_frames()
    }
    pub fn usage(&self) -> (Usage, usize) {
        (self.memory.fs.usage(), self.shadows.len())
    }
}

pub struct RootOverlay<'a> {
    lower: &'a mut dyn FileSystem,
    state: &'a mut RootState,
    /// Cached read-only lower root node and `(device, inode)` key for this borrow.
    /// Avoids re-reading the lower root inode on every lookup into RAMFS subtrees.
    lower_root: Option<(Node, (u64, u64))>,
}
impl<'a> RootOverlay<'a> {
    pub fn new(lower: &'a mut dyn FileSystem, state: &'a mut RootState) -> Self {
        Self {
            lower,
            state,
            lower_root: None,
        }
    }
    fn lower_root(&mut self) -> Result<(Node, (u64, u64)), FsError> {
        if let Some((node, key)) = &self.lower_root {
            return Ok((node.clone(), *key));
        }
        let root = self.lower.lookup(b"/")?;
        let (dev, meta) = self.lower.metadata(&root)?;
        let key = (dev, meta.inode);
        self.lower_root = Some((root.clone(), key));
        Ok((root, key))
    }
    fn resolve_path(
        &mut self,
        path: &[u8],
        follow_final: bool,
        depth: usize,
    ) -> Result<Node, FsError> {
        if depth > 40 {
            return Err(FsError::Loop);
        }
        valid(path)?;
        let trailing_slash = path.len() > 1 && path.ends_with(b"/");
        // Zero-alloc fast path for clean canonical paths (no `//`, `.`, `..`,
        // trailing `/`, symlinks handled via fallback, <= 64 components).
        if !trailing_slash && path.len() > 1 {
            let mut clean = true;
            let mut nparts = 0usize;
            for part in path[1..].split(|&b| b == b'/') {
                if part.is_empty() || part == b"." || part == b".." || part.len() > 255 {
                    clean = false;
                    break;
                }
                nparts += 1;
                if nparts > 64 {
                    clean = false;
                    break;
                }
            }
            if clean && nparts > 0 {
                let (mut current, root_key) = self.lower_root()?;
                let mut at_root = true;
                let mut prefix_end = 0usize;
                for (idx, part) in path[1..].split(|&b| b == b'/').enumerate() {
                    if !current.is_directory() {
                        return Err(FsError::NotDirectory);
                    }
                    prefix_end += 1 + part.len();
                    let logical = &path[..prefix_end];
                    let mut node = if let Node::Fat(directory) = &current {
                        let mount = self.state.fat.as_ref().ok_or(FsError::ForeignNode)?;
                        let disk = self.lower.partition_disk().ok_or(FsError::ForeignNode)?;
                        Node::Fat(mount.volume.child(disk, directory, part)?)
                    } else if self.own(&current) {
                        let Node::Memory(handle) = &current else {
                            unreachable!()
                        };
                        self.state
                            .memory
                            .fs
                            .lookup(handle, part)
                            .map(Node::Memory)
                            .map_err(super::vfs::ram_error)?
                    } else if let Some(shadow) = if at_root {
                        self.shadow_for_key(root_key)
                    } else {
                        self.shadow(&current)?
                    } {
                        match self.state.memory.fs.lookup(&shadow, part) {
                            Ok(node) => Node::Memory(node),
                            Err(super::ramfs::Error::NotFound) => self.lower.lookup(logical)?,
                            Err(error) => return Err(super::vfs::ram_error(error)),
                        }
                    } else {
                        self.lower.lookup(logical)?
                    };
                    let is_last = idx + 1 == nparts;
                    if node.is_symlink() && (!is_last || follow_final) {
                        return self.resolve_path_slow(path, follow_final, depth);
                    }
                    if node.is_directory() && !matches!(node, Node::Fat(_)) {
                        if let Some(mountpoint) = self.state.fat.as_ref().map(|m| m.mountpoint) {
                            if self.identity(&node)? == mountpoint {
                                let mount =
                                    self.state.fat.as_ref().expect("mount remains borrowed");
                                node = Node::Fat(mount.volume.root_node());
                            }
                        }
                    }
                    current = node;
                    at_root = false;
                }
                return Ok(current);
            }
        }
        self.resolve_path_slow(path, follow_final, depth)
    }

    #[inline(never)]
    fn resolve_path_slow(
        &mut self,
        initial_path: &[u8],
        follow_final: bool,
        mut depth: usize,
    ) -> Result<Node, FsError> {
        let mut owned_path: Option<Vec<u8>> = None;
        loop {
            if depth > 40 {
                return Err(FsError::Loop);
            }
            // Iterative symlink expansion keeps stack usage O(1) across 40-deep
            // `ELOOP` chains even when invoked on the 32 KiB fast-syscall trap stack.
            let next_target: Vec<u8> = 'step: {
                let path: &[u8] = owned_path.as_deref().unwrap_or(initial_path);
                valid(path)?;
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
                    .try_reserve_exact(path.len().max(1))
                    .map_err(|_| FsError::NoMemory)?;
                logical.push(b'/');
                let (root, root_key) = self.lower_root()?;
                let mut stack = Vec::new();
                stack.try_reserve_exact(65).map_err(|_| FsError::NoMemory)?;
                stack.push((root, 1));
                let mut count = 0;
                for (idx, &part) in parts.iter().enumerate() {
                    let current = &stack.last().expect("root entry").0;
                    if !current.is_directory() {
                        return Err(FsError::NotDirectory);
                    }
                    count += 1;
                    if count > 64 {
                        return Err(FsError::InvalidPath("component count"));
                    }
                    if part == b"." {
                        continue;
                    }
                    if part == b".." {
                        if stack.len() > 1 {
                            stack.pop();
                        }
                        logical.truncate(stack.last().unwrap().1);
                        continue;
                    }
                    if part.len() > 255 {
                        return Err(FsError::InvalidPath("component length"));
                    }
                    let parent_len = logical.len();
                    if logical.len() > 1 {
                        logical.push(b'/');
                    }
                    logical.extend_from_slice(part);
                    let mut node = if let Node::Fat(directory) = current {
                        let mount = self.state.fat.as_ref().ok_or(FsError::ForeignNode)?;
                        let disk = self.lower.partition_disk().ok_or(FsError::ForeignNode)?;
                        Node::Fat(mount.volume.child(disk, directory, part)?)
                    } else if self.own(current) {
                        let Node::Memory(handle) = current else {
                            unreachable!()
                        };
                        self.state
                            .memory
                            .fs
                            .lookup(handle, part)
                            .map(Node::Memory)
                            .map_err(super::vfs::ram_error)?
                    } else if let Some(shadow) = if stack.len() == 1 {
                        self.shadow_for_key(root_key)
                    } else {
                        self.shadow(current)?
                    } {
                        match self.state.memory.fs.lookup(&shadow, part) {
                            Ok(node) => Node::Memory(node),
                            Err(super::ramfs::Error::NotFound) => self.lower.lookup(&logical)?,
                            Err(error) => return Err(super::vfs::ram_error(error)),
                        }
                    } else {
                        self.lower.lookup(&logical)?
                    };
                    let is_last = idx + 1 == parts.len();
                    if node.is_symlink() && (!is_last || follow_final || trailing_slash) {
                        let target = self.read_link(&node)?;
                        let mut next = Vec::new();
                        if target.starts_with(b"/") {
                            next.try_reserve(target.len())
                                .map_err(|_| FsError::NoMemory)?;
                            next.extend_from_slice(&target);
                        } else {
                            let parent_slice = &logical[..parent_len];
                            let extra = usize::from(parent_slice != b"/") + target.len();
                            next.try_reserve(parent_slice.len() + extra)
                                .map_err(|_| FsError::NoMemory)?;
                            next.extend_from_slice(parent_slice);
                            if parent_slice != b"/" {
                                next.push(b'/');
                            }
                            next.extend_from_slice(&target);
                        }
                        for &rem in &parts[idx + 1..] {
                            next.try_reserve(1 + rem.len())
                                .map_err(|_| FsError::NoMemory)?;
                            if !next.ends_with(b"/") {
                                next.push(b'/');
                            }
                            next.extend_from_slice(rem);
                        }
                        if trailing_slash && !next.ends_with(b"/") {
                            next.try_reserve(1).map_err(|_| FsError::NoMemory)?;
                            next.push(b'/');
                        }
                        if next.len() > 4096 {
                            return Err(FsError::InvalidPath("symlink path length"));
                        }
                        break 'step next;
                    }
                    if node.is_directory() && !matches!(node, Node::Fat(_)) {
                        if let Some(mountpoint) =
                            self.state.fat.as_ref().map(|mount| mount.mountpoint)
                        {
                            if self.identity(&node)? == mountpoint {
                                let mount =
                                    self.state.fat.as_ref().expect("mount remains borrowed");
                                node = Node::Fat(mount.volume.root_node());
                            }
                        }
                    }
                    stack.push((node, logical.len()));
                }
                let result = stack.pop().unwrap().0;
                if trailing_slash && !result.is_directory() {
                    return Err(FsError::NotDirectory);
                }
                return Ok(result);
            };
            owned_path = Some(next_target);
            depth += 1;
        }
    }

    fn own(&self, node: &Node) -> bool {
        matches!(node, Node::Memory(n) if self.state.memory.fs.owns(n))
    }
    fn identity(&mut self, node: &Node) -> Result<(u64, u64), FsError> {
        self.metadata(node)
            .map(|(device, meta)| (device, meta.inode))
    }

    fn shadow_for_key(&self, key: (u64, u64)) -> Option<Handle> {
        self.state
            .shadows
            .iter()
            .find(|s| s.key == key)
            .map(|s| s.directory.clone())
    }
    fn shadow(&mut self, node: &Node) -> Result<Option<Handle>, FsError> {
        if self.state.shadows.is_empty() {
            return Ok(None);
        }
        let (dev, meta) = self.lower.metadata(node)?;
        Ok(self.shadow_for_key((dev, meta.inode)))
    }
    fn parent_handle(&mut self, node: &Node) -> Result<Handle, FsError> {
        if let Node::Memory(n) = node {
            if self.own(node) {
                return Ok(n.clone());
            }
        }
        if let Some(handle) = self.shadow(node)? {
            return Ok(handle);
        }
        let (dev, meta) = self.lower.metadata(node)?;
        if !node.is_directory() {
            return Err(FsError::NotDirectory);
        }
        self.state
            .shadows
            .try_reserve(1)
            .map_err(|_| FsError::NoMemory)?;
        // Fixed-width private names avoid formatting/allocation and collisions.
        let value = self.state.shadows.len();
        let mut name = [b'0'; 16];
        for (i, byte) in name.iter_mut().rev().enumerate() {
            *byte = b"0123456789abcdef"[(value >> (i * 4)) & 15];
        }
        let root = self.state.memory.fs.root();
        let directory = self
            .state
            .memory
            .fs
            .create(&root, &name, Kind::Directory, meta.mode)
            .map_err(super::vfs::ram_error)?;
        self.state.shadows.push(Shadow {
            key: (dev, meta.inode),
            directory: directory.clone(),
        });
        Ok(directory)
    }
}

fn valid(path: &[u8]) -> Result<(), FsError> {
    if path.is_empty() || path[0] != b'/' || path.len() > 4096 || path.contains(&0) {
        return Err(FsError::InvalidPath("absolute bounded overlay path"));
    }
    Ok(())
}
fn parent(path: &[u8]) -> Result<(&[u8], &[u8]), FsError> {
    valid(path)?;
    let i = path
        .iter()
        .rposition(|&b| b == b'/')
        .ok_or(FsError::InvalidName)?;
    let name = &path[i + 1..];
    if name.is_empty() || name == b"." || name == b".." {
        return Err(FsError::InvalidName);
    }
    Ok((&path[..i.max(1)], name))
}

impl FileSystem for RootOverlay<'_> {
    fn visit_mounts(&self, visit: &mut dyn FnMut(Mount<'_>)) {
        self.lower.visit_mounts(visit);
        if let Some(mount) = &self.state.fat {
            visit(Mount {
                source: b"/dev/vda2",
                at: &mount.path,
                kind: b"vfat",
                read_only: true,
            });
        }
        for mount in &self.state.tmpfs_mounts {
            visit(Mount {
                source: if mount.source.is_empty() {
                    b"tmpfs"
                } else {
                    &mount.source
                },
                at: &mount.path,
                kind: b"tmpfs",
                read_only: mount.readonly,
            });
        }
    }

    fn statfs(&self, node: &Node) -> Result<super::metadata::StatFs, FsError> {
        if self.own(node) {
            self.state.memory.statfs(node)
        } else if matches!(node, Node::Fat(_)) {
            Err(FsError::Unsupported("FAT filesystem statistics"))
        } else {
            self.lower.statfs(node)
        }
    }

    fn mount_vfat(&mut self, source: &[u8], target: &[u8]) -> Result<(), FsError> {
        if self.state.fat.is_some() {
            return Err(FsError::Busy);
        }
        // The first disk's primary slots retain their actual ordinal numbers.
        // These are kernel device names, independent of ordinary files at /dev.
        let index = match source.strip_prefix(b"/dev/vda") {
            Some([slot @ b'1'..=b'4']) => usize::from(*slot - b'1'),
            _ => return Err(FsError::NotFound),
        };
        let node = self.lookup(target)?;
        if !node.is_directory() {
            return Err(FsError::NotDirectory);
        }
        let mountpoint = self.identity(&node)?;
        let root = self.lookup(b"/")?;
        if mountpoint == self.identity(&root)? {
            return Err(FsError::Busy);
        }
        let disk = self.lower.partition_disk().ok_or(FsError::NotFound)?;
        let partition = disk.partition(index).ok_or(FsError::NotFound)?;
        if !matches!(partition.kind, 0x0b | 0x0c | 0x1b | 0x1c) {
            return Err(FsError::InvalidName);
        }
        // Publish only after both the target and the on-disk geometry validate.
        let volume = fat32::Volume::open(disk, partition)?;
        let mut path = Vec::new();
        path.try_reserve_exact(target.len())
            .map_err(|_| FsError::NoMemory)?;
        path.extend_from_slice(target);
        self.state.fat = Some(FatMount {
            mountpoint,
            volume,
            path,
        });
        Ok(())
    }

    fn is_path_readonly(&self, path: &[u8]) -> bool {
        if self.state.tmpfs_mounts.is_empty() {
            return false;
        }
        // Zero-allocation fast path when `path` is already canonical (starts
        // with `/`, no `//`, no `/.` segment, no trailing `/` except root).
        let is_canon = !path.is_empty()
            && path[0] == b'/'
            && (path.len() == 1 || path[path.len() - 1] != b'/')
            && !path
                .windows(2)
                .any(|w| w[0] == b'/' && (w[1] == b'/' || w[1] == b'.'));
        if is_canon {
            return self.state.tmpfs_mounts.iter().any(|m| {
                m.readonly
                    && (path == m.path.as_slice()
                        || (path.len() > m.path.len()
                            && path.starts_with(&m.path)
                            && path[m.path.len()] == b'/'))
            });
        }
        // Normalize redundant slashes and `.` / `..` segments before prefix matching.
        let mut stack: Vec<&[u8]> = Vec::new();
        for seg in path.split(|&b| b == b'/') {
            match seg {
                b"" | b"." => {}
                b".." => {
                    stack.pop();
                }
                other => stack.push(other),
            }
        }
        let mut norm = Vec::with_capacity(path.len().max(1));
        if stack.is_empty() {
            norm.push(b'/');
        } else {
            for seg in stack {
                norm.push(b'/');
                norm.extend_from_slice(seg);
            }
        }
        self.state.tmpfs_mounts.iter().any(|m| {
            m.readonly
                && (norm == m.path
                    || (norm.len() > m.path.len()
                        && norm.starts_with(&m.path)
                        && norm[m.path.len()] == b'/'))
        })
    }

    fn is_path_nosymfollow(&self, path: &[u8]) -> bool {
        if self.state.tmpfs_mounts.is_empty() {
            return false;
        }
        let is_canon = !path.is_empty()
            && path[0] == b'/'
            && (path.len() == 1 || path[path.len() - 1] != b'/')
            && !path
                .windows(2)
                .any(|w| w[0] == b'/' && (w[1] == b'/' || w[1] == b'.'));
        if is_canon {
            return self.state.tmpfs_mounts.iter().any(|m| {
                m.nosymfollow
                    && (path == m.path.as_slice()
                        || (path.len() > m.path.len()
                            && path.starts_with(&m.path)
                            && path[m.path.len()] == b'/'))
            });
        }
        let mut stack: Vec<&[u8]> = Vec::new();
        for seg in path.split(|&b| b == b'/') {
            match seg {
                b"" | b"." => {}
                b".." => {
                    stack.pop();
                }
                other => stack.push(other),
            }
        }
        let mut norm = Vec::with_capacity(path.len().max(1));
        if stack.is_empty() {
            norm.push(b'/');
        } else {
            for seg in stack {
                norm.push(b'/');
                norm.extend_from_slice(seg);
            }
        }
        self.state.tmpfs_mounts.iter().any(|m| {
            m.nosymfollow
                && (norm == m.path
                    || (norm.len() > m.path.len()
                        && norm.starts_with(&m.path)
                        && norm[m.path.len()] == b'/'))
        })
    }

    fn set_mount_nosymfollow(&mut self, target: &[u8], nosymfollow: bool) {
        if let Some(m) = self
            .state
            .tmpfs_mounts
            .iter_mut()
            .find(|m| m.path == target)
        {
            m.nosymfollow = nosymfollow;
        }
    }

    fn mount_id(&self, path: &[u8]) -> usize {
        if self.state.tmpfs_mounts.is_empty() {
            return 0;
        }
        let mut stack: Vec<&[u8]> = Vec::new();
        for seg in path.split(|&b| b == b'/') {
            match seg {
                b"" | b"." => {}
                b".." => {
                    stack.pop();
                }
                other => stack.push(other),
            }
        }
        let mut norm = Vec::with_capacity(path.len().max(1));
        if stack.is_empty() {
            norm.push(b'/');
        } else {
            for seg in stack {
                norm.push(b'/');
                norm.extend_from_slice(seg);
            }
        }
        let mut best_id = 0usize;
        let mut best_len = 0usize;
        for (idx, m) in self.state.tmpfs_mounts.iter().enumerate() {
            let matches = norm == m.path
                || (norm.len() > m.path.len()
                    && norm.starts_with(&m.path)
                    && norm[m.path.len()] == b'/');
            if matches && m.path.len() >= best_len {
                best_len = m.path.len();
                best_id = idx + 1;
            }
        }
        best_id
    }

    fn mount_tmpfs(&mut self, source: &[u8], target: &[u8], readonly: bool) -> Result<(), FsError> {
        if let Some(existing) = self
            .state
            .tmpfs_mounts
            .iter_mut()
            .find(|m| m.path == target)
        {
            existing.readonly = readonly;
            return Ok(());
        }
        if self.state.tmpfs_mounts.len() >= 16 {
            return Err(FsError::NoSpace);
        }
        let node = self.lookup(target)?;
        if !node.is_directory() {
            return Err(FsError::NotDirectory);
        }
        let mountpoint = self.identity(&node)?;
        let root = self.lookup(b"/")?;
        if mountpoint == self.identity(&root)? {
            return Err(FsError::Busy);
        }
        let mut path = Vec::new();
        path.try_reserve_exact(target.len())
            .map_err(|_| FsError::NoMemory)?;
        path.extend_from_slice(target);
        let mut src = Vec::new();
        src.try_reserve_exact(source.len())
            .map_err(|_| FsError::NoMemory)?;
        src.extend_from_slice(source);
        self.state
            .tmpfs_mounts
            .try_reserve(1)
            .map_err(|_| FsError::NoMemory)?;
        self.state.tmpfs_mounts.push(TmpfsMount {
            path,
            source: src,
            readonly,
            nosymfollow: false,
        });
        Ok(())
    }

    fn umount(&mut self, target: &[u8]) -> Result<(), FsError> {
        if let Some(pos) = self
            .state
            .tmpfs_mounts
            .iter()
            .position(|m| m.path == target)
        {
            self.state.tmpfs_mounts.remove(pos);
            return Ok(());
        }
        let Node::Fat(node) = self.lookup(target)? else {
            return Err(FsError::InvalidName);
        };
        let mount = self.state.fat.as_ref().ok_or(FsError::ForeignNode)?;
        if !mount.volume.is_root(&node) {
            return Err(FsError::InvalidName);
        }
        drop(node);
        if Rc::strong_count(&mount.volume) != 1 {
            return Err(FsError::Busy);
        }
        self.state.fat = None;
        Ok(())
    }

    fn chmod(&mut self, node: &Node, mode: u32) -> Result<(), FsError> {
        if self.own(node) {
            self.state.memory.chmod(node, mode)
        } else {
            Err(FsError::ReadOnly)
        }
    }
    fn set_times(
        &mut self,
        node: &Node,
        times: [Option<Timestamp>; 2],
        now: Timestamp,
    ) -> Result<(), FsError> {
        if self.own(node) {
            self.state.memory.set_times(node, times, now)
        } else {
            Err(FsError::ReadOnly)
        }
    }
    fn chown(&mut self, node: &Node, uid: u32, gid: u32) -> Result<(), FsError> {
        if self.own(node) {
            self.state.memory.chown(node, uid, gid)
        } else {
            Err(FsError::ReadOnly)
        }
    }
    fn resolve_pure_ram_dir(&mut self, dir_path: &[u8]) -> Option<(Handle, bool)> {
        if dir_path.len() <= 1
            || self.is_path_readonly(dir_path)
            || self.is_path_nosymfollow(dir_path)
        {
            return None;
        }
        // Reject if any nested FAT or tmpfs mount lies under `dir_path`.
        let under = |mount_path: &[u8]| {
            mount_path.len() > dir_path.len()
                && mount_path.starts_with(dir_path)
                && mount_path[dir_path.len()] == b'/'
        };
        if self.state.fat.as_ref().is_some_and(|m| under(&m.path))
            || self.state.tmpfs_mounts.iter().any(|m| under(&m.path))
        {
            return None;
        }
        let dir = self.lookup(dir_path).ok()?;
        if !dir.is_directory() || matches!(dir, Node::Fat(_) | Node::Proc(_) | Node::Device(_)) {
            return None;
        }
        if self.own(&dir) {
            let Node::Memory(handle) = dir else {
                unreachable!()
            };
            let has_sgid = (handle.mode() & 0o2000) != 0;
            return Some((handle, has_sgid));
        }
        // Lower read-only directory (e.g. empty `/tmp` or `/var/tmp` on ext4):
        // safe to bypass lower lookups only if the read-only lower dir has zero
        // non-dot entries, so every child lives exclusively in its RAMFS shadow.
        let lower_entries = self.lower.read_dir(&dir, dir_path).ok()?;
        if lower_entries
            .iter()
            .any(|e| e.name() != b"." && e.name() != b"..")
        {
            return None;
        }
        let (_, meta) = self.lower.metadata(&dir).ok()?;
        let has_sgid = (meta.mode & 0o2000) != 0;
        let shadow = self.parent_handle(&dir).ok()?;
        Some((shadow, has_sgid))
    }
    fn ram_dir_open_create(
        &mut self,
        dir: &Handle,
        name: &[u8],
        create: bool,
        excl: bool,
        trunc: bool,
        mode: u32,
    ) -> Option<Result<(Node, bool), FsError>> {
        Some(
            self.state
                .memory
                .fs
                .open_or_create_file(dir, name, create, excl, trunc, mode)
                .map(|(h, c)| (Node::Memory(h), c))
                .map_err(super::vfs::ram_error),
        )
    }
    fn ram_dir_unlink_file(&mut self, dir: &Handle, name: &[u8]) -> Option<Result<(), FsError>> {
        Some(
            self.state
                .memory
                .fs
                .remove(dir, name, Kind::File)
                .map_err(super::vfs::ram_error),
        )
    }
    fn ram_dir_mkdir(
        &mut self,
        dir: &Handle,
        name: &[u8],
        mode: u32,
    ) -> Option<Result<(), FsError>> {
        Some(
            self.state
                .memory
                .fs
                .create(dir, name, Kind::Directory, mode)
                .map(|_| ())
                .map_err(super::vfs::ram_error),
        )
    }
    fn ram_dir_rmdir(&mut self, dir: &Handle, name: &[u8]) -> Option<Result<(), FsError>> {
        Some(
            self.state
                .memory
                .fs
                .remove(dir, name, Kind::Directory)
                .map_err(super::vfs::ram_error),
        )
    }
    fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError> {
        self.resolve_path(path, true, 0)
    }
    fn lookup_nofollow(&mut self, path: &[u8]) -> Result<Node, FsError> {
        self.resolve_path(path, false, 0)
    }
    fn read_link(&mut self, node: &Node) -> Result<Vec<u8>, FsError> {
        if self.own(node) {
            self.state.memory.read_link(node)
        } else {
            self.lower.read_link(node)
        }
    }
    fn read_at(&mut self, node: &Node, offset: u64, out: &mut [u8]) -> Result<usize, FsError> {
        if let Node::Fat(node) = node {
            let mount = self.state.fat.as_ref().ok_or(FsError::ForeignNode)?;
            let disk = self.lower.partition_disk().ok_or(FsError::ForeignNode)?;
            mount.volume.read_at(disk, node, offset, out)
        } else if self.own(node) {
            self.state.memory.read_at(node, offset, out)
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
        if self.own(node) {
            self.state.memory.read_at_pages(node, offset, count, visit)
        } else if matches!(node, Node::Fat(_)) {
            None
        } else {
            self.lower.read_at_pages(node, offset, count, visit)
        }
    }
    fn metadata(&mut self, node: &Node) -> Result<(u64, Metadata), FsError> {
        if let Node::Fat(node) = node {
            let mount = self.state.fat.as_ref().ok_or(FsError::ForeignNode)?;
            return mount.volume.metadata(node);
        }
        if self.own(node) {
            return self.state.memory.metadata(node);
        }
        let (dev, mut meta) = self.lower.metadata(node)?;
        if node.is_directory() {
            if let Some(shadow) = self.shadow(node)? {
                let extra = self
                    .state
                    .memory
                    .fs
                    .read_dir(&shadow)
                    .map_err(super::vfs::ram_error)?
                    .into_iter()
                    .filter(|e| e.name != b"." && e.name != b".." && e.kind == Kind::Directory)
                    .count();
                meta.links = meta
                    .links
                    .checked_add(extra as u32)
                    .ok_or(FsError::Overflow)?;
            }
        }
        Ok((dev, meta))
    }
    fn read_dir(&mut self, node: &Node, path: &[u8]) -> Result<Vec<Entry>, FsError> {
        if let Node::Fat(node) = node {
            let mount = self.state.fat.as_ref().ok_or(FsError::ForeignNode)?;
            let disk = self.lower.partition_disk().ok_or(FsError::ForeignNode)?;
            return mount.volume.read_dir(disk, node);
        }
        if self.own(node) {
            let mut entries = self.state.memory.read_dir(node, path)?;
            if let Some(dotdot) = entries.iter_mut().find(|e| e.name() == b"..") {
                for shadow in &self.state.shadows {
                    let inode = self
                        .state
                        .memory
                        .fs
                        .metadata(&shadow.directory)
                        .map_err(super::vfs::ram_error)?
                        .inode;
                    if dotdot.inode == inode {
                        dotdot.inode = shadow.key.1;
                        break;
                    }
                }
            }
            return Ok(entries);
        }
        let mut entries = self.lower.read_dir(node, path)?;
        if let Some(shadow) = self.shadow(node)? {
            let extra = self
                .state
                .memory
                .fs
                .read_dir(&shadow)
                .map_err(super::vfs::ram_error)?;
            entries
                .try_reserve(extra.len())
                .map_err(|_| FsError::NoMemory)?;
            for entry in extra {
                if entry.name == b"." || entry.name == b".." {
                    continue;
                }
                if entries.iter().any(|old| old.name() == entry.name) {
                    return Err(FsError::AlreadyExists);
                }
                entries.push(Entry {
                    inode: entry.inode,
                    file_type: super::vfs::ram_file_type(entry.kind),
                    name: entry.name,
                });
            }
        }
        Ok(entries)
    }
    fn writable(&self, node: &Node) -> bool {
        self.own(node) || (node.is_directory() && !matches!(node, Node::Fat(_)))
    }
    fn write_at(&mut self, node: &Node, offset: u64, input: &[u8]) -> Result<usize, FsError> {
        if self.own(node) {
            self.state.memory.write_at(node, offset, input)
        } else {
            Err(FsError::ReadOnly)
        }
    }
    fn write_at_pages(
        &mut self,
        node: &Node,
        offset: u64,
        count: usize,
        visit: &mut dyn FnMut(crate::mm::shared::PageView, usize, usize) -> Result<usize, ()>,
    ) -> Option<Result<usize, FsError>> {
        if self.own(node) {
            self.state.memory.write_at_pages(node, offset, count, visit)
        } else {
            None
        }
    }
    fn truncate(&mut self, node: &Node, size: u64) -> Result<(), FsError> {
        if self.own(node) {
            self.state.memory.truncate(node, size)
        } else {
            Err(FsError::ReadOnly)
        }
    }
    fn allocate_to(&mut self, node: &Node, end: u64, keep_size: bool) -> Result<(), FsError> {
        if self.own(node) {
            self.state.memory.allocate_to(node, end, keep_size)
        } else {
            Err(FsError::ReadOnly)
        }
    }
    fn sync_node(&mut self, node: &Node, data_only: bool) -> Result<(), FsError> {
        if self.own(node) {
            self.state.memory.sync_node(node, data_only)
        } else {
            self.lower.sync_node(node, data_only)
        }
    }
    fn create(&mut self, path: &[u8], kind: Kind, mode: u32) -> Result<Node, FsError> {
        if path == b"/" {
            return Err(FsError::AlreadyExists);
        }
        let (base, name) = parent(path)?;
        let directory = self.lookup(base)?;
        if matches!(directory, Node::Fat(_)) {
            return Err(FsError::ReadOnly);
        }
        match self.lookup_nofollow(path) {
            Ok(_) => return Err(FsError::AlreadyExists),
            Err(FsError::NotFound) => {}
            Err(error) => return Err(error),
        }
        if self.is_path_readonly(path) {
            return Err(FsError::ReadOnly);
        }
        let handle = self.parent_handle(&directory)?;
        self.state
            .memory
            .fs
            .create(&handle, name, kind, mode)
            .map(Node::Memory)
            .map_err(super::vfs::ram_error)
    }
    fn create_symlink(&mut self, path: &[u8], target: &[u8]) -> Result<Node, FsError> {
        if path == b"/" {
            return Err(FsError::AlreadyExists);
        }
        let (base, name) = parent(path)?;
        let directory = self.lookup(base)?;
        if matches!(directory, Node::Fat(_)) {
            return Err(FsError::ReadOnly);
        }
        match self.lookup_nofollow(path) {
            Ok(_) => return Err(FsError::AlreadyExists),
            Err(FsError::NotFound) => {}
            Err(error) => return Err(error),
        }
        if self.is_path_readonly(path) {
            return Err(FsError::ReadOnly);
        }
        let handle = self.parent_handle(&directory)?;
        self.state
            .memory
            .fs
            .create_symlink(&handle, name, target)
            .map(Node::Memory)
            .map_err(super::vfs::ram_error)
    }
    fn hard_link(&mut self, target: &Node, linkpath: &[u8]) -> Result<(), FsError> {
        if linkpath == b"/" {
            return Err(FsError::AlreadyExists);
        }
        if target.is_directory() {
            return Err(FsError::Permission);
        }
        let (base, name) = parent(linkpath)?;
        let directory = self.lookup(base)?;
        if matches!(directory, Node::Fat(_)) {
            return Err(FsError::ReadOnly);
        }
        match self.lookup_nofollow(linkpath) {
            Ok(_) => return Err(FsError::AlreadyExists),
            Err(FsError::NotFound) => {}
            Err(error) => return Err(error),
        }
        if self.is_path_readonly(linkpath) {
            return Err(FsError::ReadOnly);
        }
        let Node::Memory(target_handle) = target else {
            return Err(FsError::CrossDevice);
        };
        if !self.state.memory.fs.owns(target_handle) {
            return Err(FsError::CrossDevice);
        }
        let handle = self.parent_handle(&directory)?;
        self.state
            .memory
            .fs
            .link(&handle, name, target_handle)
            .map_err(super::vfs::ram_error)
    }
    fn rename(&mut self, old: &[u8], new: &[u8], no_replace: bool) -> Result<(), FsError> {
        let (old_base, old_name) = parent(old)?;
        let (new_base, new_name) = parent(new)?;
        let old_parent = self.lookup(old_base)?;
        let new_parent = self.lookup(new_base)?;
        if !old_parent.is_directory() || !new_parent.is_directory() {
            return Err(FsError::NotDirectory);
        }
        if matches!(old_parent, Node::Fat(_)) != matches!(new_parent, Node::Fat(_)) {
            return Err(FsError::CrossDevice);
        }
        let source = self.lookup_nofollow(old)?;
        if !self.own(&source) || self.is_path_readonly(old) || self.is_path_readonly(new) {
            return Err(FsError::ReadOnly);
        }
        match self.lookup_nofollow(new) {
            Ok(_) if no_replace => return Err(FsError::AlreadyExists),
            Ok(target) if !self.own(&target) => return Err(FsError::ReadOnly),
            Ok(_) | Err(FsError::NotFound) => {}
            Err(error) => return Err(error),
        }
        let old_parent = self.parent_handle(&old_parent)?;
        let new_parent = self.parent_handle(&new_parent)?;
        self.state
            .memory
            .fs
            .rename((&old_parent, old_name), (&new_parent, new_name), no_replace)
            .map_err(super::vfs::ram_error)
    }
    fn remove(&mut self, path: &[u8], kind: Kind) -> Result<(), FsError> {
        if self
            .state
            .tmpfs_mounts
            .iter()
            .any(|m| path == m.path.as_slice())
        {
            return Err(FsError::Busy);
        }
        if self.is_path_readonly(path) {
            return Err(FsError::ReadOnly);
        }
        let (base, name) = parent(path)?;
        let directory = self.lookup(base)?;
        let node = self.lookup_nofollow(path)?;
        if let Node::Fat(node) = &node {
            let mount = self.state.fat.as_ref().ok_or(FsError::ForeignNode)?;
            return Err(if mount.volume.is_root(node) {
                FsError::Busy
            } else {
                FsError::ReadOnly
            });
        }
        if !self.own(&node) {
            return Err(FsError::ReadOnly);
        }
        let handle = self.parent_handle(&directory)?;
        self.state
            .memory
            .fs
            .remove(&handle, name, kind)
            .map_err(super::vfs::ram_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lower() -> MemoryVolume {
        MemoryVolume::new(Limits::default(), Timestamp::default()).unwrap()
    }
    #[test]
    fn persists_across_borrows_without_replacing_lower_directory_identity() {
        let mut lower = lower();
        let root = lower.lookup(b"/").unwrap();
        let identity = lower.metadata(&root).unwrap();
        let mut state = RootState::new(PageSource::Heap).unwrap();
        let old;
        {
            let mut fs = RootOverlay::new(&mut lower, &mut state);
            old = fs.create(b"/new", Kind::File, 0o600).unwrap();
            fs.write_at(&old, 0, b"persist").unwrap();
            fs.create(b"/dir", Kind::Directory, 0o700).unwrap();
            let current = fs.lookup(b"/").unwrap();
            let meta = fs.metadata(&current).unwrap();
            assert_eq!((identity.0, identity.1.inode), (meta.0, meta.1.inode));
            assert_eq!(meta.1.links, identity.1.links + 1);
            let dir = fs.lookup(b"/dir").unwrap();
            assert_eq!(
                fs.read_dir(&dir, b"/dir")
                    .unwrap()
                    .iter()
                    .find(|e| e.name() == b"..")
                    .unwrap()
                    .inode(),
                identity.1.inode
            );
        }
        let mut fs = RootOverlay::new(&mut lower, &mut state);
        let node = fs.lookup(b"/new").unwrap();
        let mut bytes = [0; 7];
        assert_eq!(fs.read_at(&node, 0, &mut bytes), Ok(7));
        assert_eq!(&bytes, b"persist");
        fs.remove(b"/new", Kind::File).unwrap();
        let new = fs.create(b"/new", Kind::File, 0o600).unwrap();
        assert_ne!(
            fs.metadata(&old).unwrap().1.inode,
            fs.metadata(&new).unwrap().1.inode
        );
        assert_eq!(fs.metadata(&old).unwrap().1.links, 0);
        assert_eq!(fs.read_at(&old, 0, &mut bytes), Ok(7));
    }
    #[test]
    fn merged_listing_type_checks_and_unchanged_lower_bytes() {
        let mut lower = lower();
        let file = lower.create(b"/original", Kind::File, 0o600).unwrap();
        lower.write_at(&file, 0, b"disk").unwrap();
        let mut state = RootState::new(PageSource::Heap).unwrap();
        let mut fs = RootOverlay::new(&mut lower, &mut state);
        assert_eq!(fs.write_at(&file, 0, b"bad"), Err(FsError::ReadOnly));
        assert_eq!(fs.remove(b"/original", Kind::File), Err(FsError::ReadOnly));
        assert_eq!(
            fs.create(b"/original/../bad", Kind::File, 0o600).err(),
            Some(FsError::NotDirectory)
        );
        fs.create(b"/newdir", Kind::Directory, 0o700).unwrap();
        fs.create(b"/newdir/child", Kind::File, 0o600).unwrap();
        assert_eq!(
            fs.remove(b"/newdir", Kind::Directory),
            Err(FsError::DirectoryNotEmpty)
        );
        let root = fs.lookup(b"/").unwrap();
        let entries = fs.read_dir(&root, b"/").unwrap();
        assert!(entries.iter().any(|e| e.name() == b"original"));
        assert!(entries.iter().any(|e| e.name() == b"newdir"));
        let mut bytes = [0; 4];
        fs.read_at(&file, 0, &mut bytes).unwrap();
        assert_eq!(&bytes, b"disk");
    }
    struct Alias(MemoryVolume);
    impl FileSystem for Alias {
        fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError> {
            if path == b"/alias" {
                self.0.lookup(b"/base")
            } else {
                self.0.lookup(path)
            }
        }
        fn read_at(&mut self, n: &Node, o: u64, b: &mut [u8]) -> Result<usize, FsError> {
            self.0.read_at(n, o, b)
        }
        fn metadata(&mut self, n: &Node) -> Result<(u64, Metadata), FsError> {
            self.0.metadata(n)
        }
        fn read_dir(&mut self, n: &Node, p: &[u8]) -> Result<Vec<Entry>, FsError> {
            self.0.read_dir(n, p)
        }
    }
    #[test]
    fn lower_aliases_share_the_same_added_children() {
        let mut lower = Alias(lower());
        lower.0.create(b"/base", Kind::Directory, 0o755).unwrap();
        let mut state = RootState::new(PageSource::Heap).unwrap();
        let mut fs = RootOverlay::new(&mut lower, &mut state);
        let file = fs.create(b"/alias/new", Kind::File, 0o600).unwrap();
        fs.write_at(&file, 0, b"yes").unwrap();
        let other = fs.lookup(b"/base/new").unwrap();
        assert_eq!(
            fs.metadata(&file).unwrap().1.inode,
            fs.metadata(&other).unwrap().1.inode
        );
        fs.remove(b"/base/new", Kind::File).unwrap();
        assert_eq!(fs.lookup(b"/alias/new").err(), Some(FsError::NotFound));
    }

    struct CountingLower {
        inner: MemoryVolume,
        lookups: usize,
        metadatas: usize,
    }
    impl FileSystem for CountingLower {
        fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError> {
            self.lookups += 1;
            self.inner.lookup(path)
        }
        fn read_at(&mut self, n: &Node, o: u64, b: &mut [u8]) -> Result<usize, FsError> {
            self.inner.read_at(n, o, b)
        }
        fn metadata(&mut self, n: &Node) -> Result<(u64, Metadata), FsError> {
            self.metadatas += 1;
            self.inner.metadata(n)
        }
        fn read_dir(&mut self, n: &Node, p: &[u8]) -> Result<Vec<Entry>, FsError> {
            self.inner.read_dir(n, p)
        }
    }

    #[test]
    fn ramfs_paths_under_root_do_not_re_read_lower_root() {
        let mut lower = CountingLower {
            inner: lower(),
            lookups: 0,
            metadatas: 0,
        };
        let mut state = RootState::new(PageSource::Heap).unwrap();
        {
            let mut fs = RootOverlay::new(&mut lower, &mut state);
            fs.create(b"/var", Kind::Directory, 0o755).unwrap();
            fs.create(b"/var/tmp", Kind::Directory, 0o755).unwrap();
            fs.create(b"/var/tmp/lmbench", Kind::File, 0o644).unwrap();
        }
        lower.lookups = 0;
        lower.metadatas = 0;
        {
            let mut fs = RootOverlay::new(&mut lower, &mut state);
            for _ in 0..10 {
                let node = fs.lookup(b"/var/tmp/lmbench").unwrap();
                let (_, meta) = fs.metadata(&node).unwrap();
                assert_eq!(meta.size, 0);
            }
        }
        assert_eq!(lower.lookups, 1);
        assert_eq!(lower.metadatas, 1);
    }
}
