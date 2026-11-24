//! Read-only synthetic `/proc` overlay exposing real memory accounting.
//!
//! Only `/proc` and `/proc/meminfo` exist here, backed by fixed inline formatting
//! from a program family's physical frame-pool snapshot. Text/node storage is
//! inline; path resolution still uses fallible temporary Vec allocations.
//! No lower ext4 or RAMFS nodes are modified, and mutations inside
//! `/proc` return `ReadOnly` (`-EROFS`).

use alloc::vec::Vec;
use core::fmt::{self, Write};

use super::{
    ext4_ro::FsError,
    metadata::{anonymous_device, Metadata},
    ramfs::Kind,
    vfs::{Entry, FileSystem, Node, PROC_DEVICE_MINOR},
};

const PROC_ROOT_INODE: u64 = 1;
const PROC_MEMINFO_INODE: u64 = 2;
const MEMINFO_BUF_LEN: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcKind {
    Root,
    Meminfo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemInfo {
    pub total_kib: u64,
    pub available_kib: u64,
}

struct FixedWriter<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl Write for FixedWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let next = self.len.checked_add(bytes.len()).ok_or(fmt::Error)?;
        if next > self.buf.len() {
            return Err(fmt::Error);
        }
        self.buf[self.len..next].copy_from_slice(bytes);
        self.len = next;
        Ok(())
    }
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
}

impl<'a> ReadOnlyProc<'a> {
    pub fn new(lower: &'a mut dyn FileSystem, info: MemInfo) -> Result<Self, FsError> {
        let root = lower.lookup(b"/")?;
        let (lower_root_dev, root_meta) = lower.metadata(&root)?;
        let device = anonymous_device(PROC_DEVICE_MINOR).ok_or(FsError::Overflow)?;
        let (meminfo, meminfo_len) = format_meminfo(info);
        Ok(Self {
            lower,
            device,
            lower_root_dev,
            lower_root_inode: root_meta.inode,
            meminfo,
            meminfo_len,
        })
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
                    Some(ProcKind::Meminfo) => return Err(FsError::NotDirectory),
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
                Some(ProcKind::Root) => {
                    if part == b"meminfo" {
                        proc_kind = Some(ProcKind::Meminfo);
                        current = Node::Proc(ProcKind::Meminfo);
                        logical.extend_from_slice(b"/meminfo");
                    } else {
                        return Err(FsError::NotFound);
                    }
                }
                Some(ProcKind::Meminfo) => return Err(FsError::NotDirectory),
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
            Node::Proc(ProcKind::Meminfo) => {
                if offset >= self.meminfo_len as u64 {
                    return Ok(0);
                }
                let start = offset as usize;
                let count = (self.meminfo_len - start).min(out.len());
                out[..count].copy_from_slice(&self.meminfo[start..start + count]);
                Ok(count)
            }
            Node::Proc(ProcKind::Root) => Err(FsError::IsDirectory),
            _ => self.lower.read_at(node, offset, out),
        }
    }

    fn metadata(&mut self, node: &Node) -> Result<(u64, Metadata), FsError> {
        match node {
            Node::Proc(ProcKind::Root) => Ok((
                self.device,
                Metadata {
                    inode: PROC_ROOT_INODE,
                    mode: u32::from(node.mode()),
                    links: 2,
                    block_size: 4096,
                    ..Metadata::default()
                },
            )),
            Node::Proc(ProcKind::Meminfo) => Ok((
                self.device,
                Metadata {
                    inode: PROC_MEMINFO_INODE,
                    mode: u32::from(node.mode()),
                    links: 1,
                    size: self.meminfo_len as u64,
                    block_size: 4096,
                    blocks_512: (self.meminfo_len as u64).div_ceil(512),
                    ..Metadata::default()
                },
            )),
            _ => self.lower.metadata(node),
        }
    }

    fn read_dir(&mut self, node: &Node, path: &[u8]) -> Result<Vec<Entry>, FsError> {
        match node {
            Node::Proc(ProcKind::Root) => {
                let mut entries = Vec::new();
                entries
                    .try_reserve_exact(3)
                    .map_err(|_| FsError::NoMemory)?;
                for (inode, file_type, name) in [
                    (PROC_ROOT_INODE, 2u8, b".".as_slice()),
                    (self.lower_root_inode, 2u8, b"..".as_slice()),
                    (PROC_MEMINFO_INODE, 1u8, b"meminfo".as_slice()),
                ] {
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
                }
                Ok(entries)
            }
            Node::Proc(ProcKind::Meminfo) => Err(FsError::NotDirectory),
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
