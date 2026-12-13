//! Read-only directory and regular-file bindings over one owned filesystem, chosen by boot
//! policy. Source paths refer to the physical volume, so bindings never recurse.
//! Logical traversal checks every directory before resolving dot/dotdot;
//! walking out of a bound directory returns its logical parent, not the
//! source directory's physical parent. No disk byte is rewritten.

use super::ext4_file::{Node, ReadOnlyVolume, MAX_PATH};
use super::ext4_ro::{BlockRead, DirEntry, FsError};
use alloc::vec::Vec;

pub const MAX_BINDINGS: usize = 8;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding<'a> {
    pub at: &'a [u8],
    pub source: &'a [u8],
    pub file: bool,
    /// Only NotFound is optional. Bad format/I/O/type is never ignored.
    pub optional: bool,
}

pub struct ReadOnlyNamespace<'a, 'config, D> {
    volume: &'a mut ReadOnlyVolume<D>,
    bindings: &'a [Binding<'config>],
    targets: [Option<Node>; MAX_BINDINGS],
}

fn canonical(path: &[u8]) -> bool {
    path.starts_with(b"/")
        && path.len() <= MAX_PATH
        && (path == b"/"
            || path[1..]
                .split(|&b| b == b'/')
                .all(|p| !p.is_empty() && p != b"." && p != b".." && !p.contains(&0)))
}
fn parent(path: &[u8]) -> &[u8] {
    &path[..path.iter().rposition(|&b| b == b'/').unwrap_or(0).max(1)]
}

impl<'a, 'config, D: BlockRead> ReadOnlyNamespace<'a, 'config, D> {
    pub(super) fn root_source(&self) -> &'static [u8] {
        self.volume.device().root_source()
    }

    pub(super) fn partition_disk(&mut self) -> Option<&mut dyn super::partition::PartitionDisk> {
        self.volume.partition_disk()
    }

    pub fn new(
        volume: &'a mut ReadOnlyVolume<D>,
        bindings: &'a [Binding<'config>],
    ) -> Result<Self, FsError> {
        if bindings.len() > MAX_BINDINGS {
            return Err(FsError::TooLarge);
        }
        let mut targets = [None; MAX_BINDINGS];
        for (i, binding) in bindings.iter().enumerate() {
            if binding.at == b"/"
                || !canonical(binding.at)
                || !canonical(binding.source)
                || bindings[..i].iter().any(|b| b.at == binding.at)
            {
                return Err(FsError::InvalidPath("invalid directory binding"));
            }
            let node = match volume.lookup(binding.source) {
                Ok(node) => node,
                Err(FsError::NotFound) if binding.optional => continue,
                Err(error) => return Err(error),
            };
            if binding.file {
                if !node.is_regular() {
                    return Err(FsError::Unsupported("binding source is not a regular file"));
                }
            } else if !node.is_directory() {
                return Err(FsError::NotDirectory);
            }
            targets[i] = Some(node);
        }
        let mut namespace = Self {
            volume,
            bindings,
            targets,
        };
        for (i, binding) in bindings.iter().enumerate() {
            if targets[i].is_some() && !namespace.lookup(parent(binding.at))?.is_directory() {
                return Err(FsError::NotDirectory);
            }
        }
        Ok(namespace)
    }

    fn physical(&mut self, logical: &[u8]) -> Result<Node, FsError> {
        let mut selected = None;
        for (i, binding) in self.bindings.iter().enumerate() {
            if self.targets[i].is_some()
                && (logical == binding.at
                    || (!binding.file
                        && logical.starts_with(binding.at)
                        && logical.get(binding.at.len()) == Some(&b'/')))
                && selected.is_none_or(|j: usize| self.bindings[j].at.len() < binding.at.len())
            {
                selected = Some(i);
            }
        }
        let Some(index) = selected else {
            return self.volume.lookup(logical);
        };
        let binding = self.bindings[index];
        let suffix = &logical[binding.at.len()..];
        let source = if binding.source == b"/" && !suffix.is_empty() {
            &binding.source[..0]
        } else {
            binding.source
        };
        let length = source
            .len()
            .checked_add(suffix.len())
            .ok_or(FsError::Overflow)?;
        if length > MAX_PATH {
            return Err(FsError::InvalidPath("bound path too long"));
        }
        let mut path = Vec::new();
        path.try_reserve_exact(length)
            .map_err(|_| FsError::NoMemory)?;
        path.extend_from_slice(source);
        path.extend_from_slice(suffix);
        self.volume.lookup(&path)
    }

    pub fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError> {
        // Fast zero-alloc path: a canonical path that neither matches nor
        // traverses any active binding resolves identically in one volume lookup.
        if canonical(path) {
            let mut hits_binding = false;
            for (i, binding) in self.bindings.iter().enumerate() {
                if self.targets[i].is_some()
                    && (path == binding.at
                        || (path.starts_with(binding.at)
                            && path.get(binding.at.len()) == Some(&b'/')))
                {
                    hits_binding = true;
                    break;
                }
            }
            if !hits_binding {
                return self.volume.lookup(path);
            }
        }
        let components = super::ext4_file::split_path(path)?;
        let mut logical = Vec::new();
        logical
            .try_reserve_exact(path.len().max(1))
            .map_err(|_| FsError::NoMemory)?;
        logical.push(b'/');
        let mut current = self.volume.root()?;
        for component in components {
            if !current.is_directory() {
                return Err(FsError::NotDirectory);
            }
            match component {
                b"." => continue,
                b".." => logical.truncate(parent(&logical).len()),
                name => {
                    if logical.len() != 1 {
                        logical.push(b'/');
                    }
                    logical.extend_from_slice(name);
                }
            }
            current = self.physical(&logical)?;
        }
        if path.ends_with(b"/") && !current.is_directory() {
            return Err(FsError::NotDirectory);
        }
        Ok(current)
    }

    pub(super) fn statfs(&self, node: &Node) -> Result<super::metadata::StatFs, FsError> {
        self.volume.statfs(node)
    }

    pub fn metadata(&mut self, node: &Node) -> Result<(u64, super::metadata::Metadata), FsError> {
        let device = super::metadata::anonymous_device(self.volume.identity() as u64)
            .ok_or(FsError::Overflow)?;
        self.volume.metadata(node).map(|m| (device, m))
    }
    pub fn read_at(&mut self, node: &Node, offset: u64, out: &mut [u8]) -> Result<usize, FsError> {
        self.volume.read_at(node, offset, out)
    }
    pub fn read_dir(&mut self, node: &Node, path: &[u8]) -> Result<Vec<DirEntry>, FsError> {
        let mut entries = self.volume.read_dir(node)?;
        if self.lookup(path)? != *node {
            return Err(FsError::ForeignNode);
        }
        for (i, binding) in self.bindings.iter().enumerate() {
            if let Some(target) = self.targets[i] {
                if parent(binding.at) == path {
                    let name = &binding.at[parent(binding.at).len()..];
                    let name = name.strip_prefix(b"/").unwrap_or(name);
                    let record = DirEntry::bound_entry(
                        target.number(),
                        name,
                        if binding.file { 1 } else { 2 },
                    )?;
                    if let Some(existing) = entries.iter_mut().find(|e| e.name() == name) {
                        *existing = record;
                    } else {
                        entries.try_reserve(1).map_err(|_| FsError::NoMemory)?;
                        entries.push(record);
                    }
                }
            }
        }
        Ok(entries)
    }
}
