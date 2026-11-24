//! Bounded in-memory nodes for an eventual writable mount adapter.
//!
//! File-byte behavior is adapted from ArceOS axfs_ramfs 0.1.2 file.rs,
//! axfs_crates 2841e2dd7ef131cc98d465863f7b3badeb72907e, authored by
//! Yuekai Jia. We use its Apache-2.0 license option (docs/licenses).
//! Gensokyo changes: checked offsets, fallible allocation, explicit quota
//! ownership, stable inode metadata and typed unlink operations. The original
//! package is retained unchanged in vendor for provenance and comparison.
//!
//! Rc/Cell/RefCell deliberately make these objects !Send/!Sync. The kernel
//! caller owns the mount on the sole hart with SIE=0 and no live user borrow.
//! Spin locks alone would not make the global heap IRQ-safe. No unsafe user
//! reference, disk IO, persistence or Linux mount syscall is provided here.

use super::metadata::{Metadata, Timestamp};
use alloc::{
    rc::{Rc, Weak},
    vec::Vec,
};
use core::cell::{Cell, RefCell};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    NameTooLong,
    NotFound,
    NotDirectory,
    IsDirectory,
    Exists,
    NotEmpty,
    NoMemory,
    NoSpace,
    TooLarge,
    ForeignNode,
    Busy,
    Overflow,
}
pub type Result<T> = core::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Includes unlinked nodes kept alive by handles, and the root.
    pub nodes: usize,
    /// File Vec capacity, not length. Truncation retains its allocation charge.
    pub data_capacity: usize,
    pub file_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            nodes: 64,
            data_capacity: 512 * 1024,
            file_bytes: 128 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    pub nodes: usize,
    pub data_capacity: usize,
}

struct Quota {
    limits: Limits,
    nodes: Cell<usize>,
    bytes: Cell<usize>,
    next_inode: Cell<u64>,
    now: Cell<Timestamp>,
}

enum Contents {
    File(Vec<u8>),
    Directory(Vec<Entry>),
}
struct Entry {
    name: Vec<u8>,
    node: Handle,
}

struct Node {
    quota: Rc<Quota>,
    inode: u64,
    kind: Kind,
    mode: Cell<u32>,
    uid: Cell<u32>,
    gid: Cell<u32>,
    linked: Cell<bool>,
    parent: Option<Weak<Node>>,
    parent_inode: u64,
    atime: Cell<Timestamp>,
    mtime: Cell<Timestamp>,
    ctime: Cell<Timestamp>,
    contents: RefCell<Contents>,
}
impl Drop for Node {
    fn drop(&mut self) {
        let capacity = match self.contents.get_mut() {
            Contents::File(v) => v.capacity(),
            Contents::Directory(_) => 0,
        };
        self.quota.bytes.set(
            self.quota
                .bytes
                .get()
                .checked_sub(capacity)
                .expect("owned RAM bytes"),
        );
        self.quota.nodes.set(
            self.quota
                .nodes
                .get()
                .checked_sub(1)
                .expect("owned RAM node"),
        );
    }
}

/// Cloning a handle never copies bytes or allocates. An unlinked open file
/// remains alive and charged until its last handle is dropped.
#[derive(Clone)]
pub struct Handle(Rc<Node>);

impl Handle {
    pub fn kind(&self) -> Kind {
        self.0.kind
    }
    pub fn mode(&self) -> u32 {
        self.0.mode.get()
    }
}

pub struct DirectoryEntry {
    pub inode: u64,
    pub kind: Kind,
    pub name: Vec<u8>,
}

pub struct RamFs {
    quota: Rc<Quota>,
    root: Handle,
}

fn name_valid(name: &[u8], special: bool) -> Result<()> {
    if name.len() > 255 {
        return Err(Error::NameTooLong);
    }
    if name.is_empty()
        || name.contains(&0)
        || name.contains(&b'/')
        || (!special && (name == b"." || name == b".."))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
fn copy_name(name: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(name.len())
        .map_err(|_| Error::NoMemory)?;
    out.extend_from_slice(name);
    Ok(out)
}

impl RamFs {
    pub fn owns(&self, node: &Handle) -> bool {
        Rc::ptr_eq(&self.quota, &node.0.quota)
    }
    pub fn new(limits: Limits, now: Timestamp) -> Result<Self> {
        if limits.nodes == 0
            || limits.nodes > 256
            || limits.data_capacity > 16 * 1024 * 1024
            || limits.file_bytes > 16 * 1024 * 1024
            || now.nanoseconds >= 1_000_000_000
        {
            return Err(Error::Invalid);
        }
        let quota = Rc::try_new(Quota {
            limits,
            nodes: Cell::new(0),
            bytes: Cell::new(0),
            next_inode: Cell::new(1),
            now: Cell::new(now),
        })
        .map_err(|_| Error::NoMemory)?;
        let root = Self::allocate(&quota, None, 1, Kind::Directory, 0o755)?;
        Ok(Self { quota, root })
    }
    fn allocate(
        quota: &Rc<Quota>,
        parent: Option<Weak<Node>>,
        parent_inode: u64,
        kind: Kind,
        mode: u32,
    ) -> Result<Handle> {
        if quota.nodes.get() >= quota.limits.nodes {
            return Err(Error::NoSpace);
        }
        let inode = quota.next_inode.get();
        let next = inode.checked_add(1).ok_or(Error::Overflow)?;
        quota.next_inode.set(next);
        // Charge before constructing the value: Rc::try_new drops it on an
        // allocation failure, so Node::drop rolls back this same charge.
        quota.nodes.set(quota.nodes.get() + 1);
        let now = quota.now.get();
        Rc::try_new(Node {
            quota: quota.clone(),
            inode,
            kind,
            mode: Cell::new(mode & 0o7777),
            uid: Cell::new(0),
            gid: Cell::new(0),
            linked: Cell::new(true),
            parent,
            parent_inode,
            atime: Cell::new(now),
            mtime: Cell::new(now),
            ctime: Cell::new(now),
            contents: RefCell::new(match kind {
                Kind::File => Contents::File(Vec::new()),
                Kind::Directory => Contents::Directory(Vec::new()),
            }),
        })
        .map(Handle)
        .map_err(|_| Error::NoMemory)
    }
    fn validate(&self, node: &Handle) -> Result<()> {
        if Rc::ptr_eq(&self.quota, &node.0.quota) {
            Ok(())
        } else {
            Err(Error::ForeignNode)
        }
    }
    pub fn root(&self) -> Handle {
        self.root.clone()
    }
    pub fn usage(&self) -> Usage {
        Usage {
            nodes: self.quota.nodes.get(),
            data_capacity: self.quota.bytes.get(),
        }
    }
    /// Caller supplies the actual filesystem clock; no host wall clock is read.
    pub fn set_time(&mut self, now: Timestamp) -> Result<()> {
        if now.nanoseconds >= 1_000_000_000 {
            return Err(Error::Invalid);
        }
        self.quota.now.set(now);
        Ok(())
    }
    pub fn lookup(&self, directory: &Handle, name: &[u8]) -> Result<Handle> {
        self.validate(directory)?;
        name_valid(name, true)?;
        let contents = directory.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let Contents::Directory(entries) = &*contents else {
            return Err(Error::NotDirectory);
        };
        if name == b"." {
            return Ok(directory.clone());
        }
        if name == b".." {
            return match &directory.0.parent {
                Some(parent) => parent.upgrade().map(Handle).ok_or(Error::NotFound),
                None => Ok(self.root.clone()),
            };
        }
        entries
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.node.clone())
            .ok_or(Error::NotFound)
    }
    pub fn create(
        &mut self,
        parent: &Handle,
        name: &[u8],
        kind: Kind,
        mode: u32,
    ) -> Result<Handle> {
        self.validate(parent)?;
        name_valid(name, false)?;
        let mut contents = parent
            .0
            .contents
            .try_borrow_mut()
            .map_err(|_| Error::Busy)?;
        let Contents::Directory(entries) = &mut *contents else {
            return Err(Error::NotDirectory);
        };
        if !parent.0.linked.get() {
            return Err(Error::NotFound);
        }
        if entries.iter().any(|entry| entry.name == name) {
            return Err(Error::Exists);
        }
        let name = copy_name(name)?;
        entries.try_reserve(1).map_err(|_| Error::NoMemory)?;
        let node = Self::allocate(
            &self.quota,
            Some(Rc::downgrade(&parent.0)),
            parent.0.inode,
            kind,
            mode,
        )?;
        entries.push(Entry {
            name,
            node: node.clone(),
        });
        parent.0.mtime.set(self.quota.now.get());
        parent.0.ctime.set(self.quota.now.get());
        Ok(node)
    }
    pub fn remove(&mut self, parent: &Handle, name: &[u8], expected: Kind) -> Result<()> {
        self.validate(parent)?;
        name_valid(name, false)?;
        let mut contents = parent
            .0
            .contents
            .try_borrow_mut()
            .map_err(|_| Error::Busy)?;
        let Contents::Directory(entries) = &mut *contents else {
            return Err(Error::NotDirectory);
        };
        let index = entries
            .iter()
            .position(|entry| entry.name == name)
            .ok_or(Error::NotFound)?;
        let node = &entries[index].node.0;
        if node.kind != expected {
            return Err(if expected == Kind::Directory {
                Error::NotDirectory
            } else {
                Error::IsDirectory
            });
        }
        let data = node.contents.try_borrow().map_err(|_| Error::Busy)?;
        if matches!(&*data,Contents::Directory(children) if !children.is_empty()) {
            return Err(Error::NotEmpty);
        }
        drop(data);
        node.linked.set(false);
        node.ctime.set(self.quota.now.get());
        entries.remove(index);
        parent.0.mtime.set(self.quota.now.get());
        parent.0.ctime.set(self.quota.now.get());
        Ok(())
    }
    pub fn read_at(&self, node: &Handle, offset: u64, out: &mut [u8]) -> Result<usize> {
        self.validate(node)?;
        let contents = node.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &*contents else {
            return Err(Error::IsDirectory);
        };
        // Compare before narrowing or adding: even u64::MAX is a legal EOF
        // read and cannot wrap an offset+length or create a backwards slice.
        if offset >= data.len() as u64 || out.is_empty() {
            return Ok(0);
        }
        let start = offset as usize;
        let count = out.len().min(data.len() - start);
        out[..count].copy_from_slice(&data[start..start + count]);
        node.0.atime.set(self.quota.now.get());
        Ok(count)
    }
    fn resize(&self, data: &mut Vec<u8>, length: usize) -> Result<()> {
        if length > self.quota.limits.file_bytes {
            return Err(Error::TooLarge);
        }
        if length <= data.capacity() {
            data.resize(length, 0);
            return Ok(());
        }
        let existing = self
            .quota
            .bytes
            .get()
            .checked_sub(data.capacity())
            .expect("RAM capacity ledger");
        if length > self.quota.limits.data_capacity.saturating_sub(existing) {
            return Err(Error::NoSpace);
        }
        // Prepare new initialized storage without changing the old buffer.
        // Retained capacity, not logical length, is charged. Check the actual
        // returned capacity before publishing, including allocator rounding.
        let mut replacement = Vec::new();
        replacement
            .try_reserve_exact(length)
            .map_err(|_| Error::NoMemory)?;
        if replacement.capacity() > self.quota.limits.data_capacity.saturating_sub(existing) {
            return Err(Error::NoSpace);
        }
        replacement.resize(length, 0);
        replacement[..data.len()].copy_from_slice(data);
        self.quota.bytes.set(existing + replacement.capacity());
        *data = replacement;
        Ok(())
    }
    pub fn write_at(&mut self, node: &Handle, offset: u64, input: &[u8]) -> Result<usize> {
        self.validate(node)?;
        let mut contents = node.0.contents.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &mut *contents else {
            return Err(Error::IsDirectory);
        };
        if input.is_empty() {
            return Ok(0);
        }
        let start = usize::try_from(offset).map_err(|_| Error::TooLarge)?;
        let end = start.checked_add(input.len()).ok_or(Error::TooLarge)?;
        if end > data.len() {
            self.resize(data, end)?;
        }
        data[start..end].copy_from_slice(input);
        node.0.mtime.set(self.quota.now.get());
        node.0.ctime.set(self.quota.now.get());
        Ok(input.len())
    }
    pub fn truncate(&mut self, node: &Handle, length: u64) -> Result<()> {
        self.validate(node)?;
        let mut contents = node.0.contents.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &mut *contents else {
            return Err(Error::IsDirectory);
        };
        self.resize(data, usize::try_from(length).map_err(|_| Error::TooLarge)?)?;
        node.0.mtime.set(self.quota.now.get());
        node.0.ctime.set(self.quota.now.get());
        Ok(())
    }
    /// Called only after root-credential permission checks at the VFS caller.
    /// IDs of u32::MAX retain that field. No allocation, name replacement or
    /// data mutation occurs; old open handles observe the same updated inode.
    pub fn chown(&mut self, node: &Handle, uid: u32, gid: u32) -> Result<()> {
        self.validate(node)?;
        if uid != u32::MAX {
            node.0.uid.set(uid);
        }
        if gid != u32::MAX {
            node.0.gid.set(gid);
        }
        if node.0.kind == Kind::File {
            let mut mode = node.0.mode.get() & !0o4000;
            // Non-group-executable SGID has mandatory-locking meaning in the
            // Linux ABI; it is not the executable setgid privilege bit.
            if mode & 0o010 != 0 {
                mode &= !0o2000;
            }
            node.0.mode.set(mode);
        }
        node.0.ctime.set(self.quota.now.get());
        Ok(())
    }
    /// Root-only frontend policy; change permission bits, not kind or owner.
    pub fn chmod(&mut self, node: &Handle, mode: u32) -> Result<()> {
        self.validate(node)?;
        node.0.mode.set(mode & 0o7777);
        node.0.ctime.set(self.quota.now.get());
        Ok(())
    }
    pub fn metadata(&self, node: &Handle) -> Result<Metadata> {
        self.validate(node)?;
        let contents = node.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let (size, links) = match &*contents {
            Contents::File(data) => (data.len() as u64, 1),
            Contents::Directory(entries) => (
                0,
                2 + entries
                    .iter()
                    .filter(|entry| entry.node.0.kind == Kind::Directory)
                    .count() as u32,
            ),
        };
        Ok(Metadata {
            inode: node.0.inode,
            mode: node.0.mode.get()
                | match node.0.kind {
                    Kind::File => 0o100000,
                    Kind::Directory => 0o040000,
                },
            links: if node.0.linked.get() { links } else { 0 },
            uid: node.0.uid.get(),
            gid: node.0.gid.get(),
            size,
            block_size: 4096,
            // RAMFS owns heap bytes, not allocated sectors of a block device.
            blocks_512: 0,
            atime: node.0.atime.get(),
            mtime: node.0.mtime.get(),
            ctime: node.0.ctime.get(),
        })
    }
    pub fn read_dir(&self, node: &Handle) -> Result<Vec<DirectoryEntry>> {
        self.validate(node)?;
        let contents = node.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let Contents::Directory(entries) = &*contents else {
            return Err(Error::NotDirectory);
        };
        let mut out = Vec::new();
        out.try_reserve_exact(entries.len() + 2)
            .map_err(|_| Error::NoMemory)?;
        out.push(DirectoryEntry {
            inode: node.0.inode,
            kind: Kind::Directory,
            name: copy_name(b".")?,
        });
        out.push(DirectoryEntry {
            inode: node.0.parent_inode,
            kind: Kind::Directory,
            name: copy_name(b"..")?,
        });
        for entry in entries {
            out.push(DirectoryEntry {
                inode: entry.node.0.inode,
                kind: entry.node.0.kind,
                name: copy_name(&entry.name)?,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fs() -> RamFs {
        RamFs::new(Limits::default(), Timestamp::default()).unwrap()
    }
    #[test]
    fn real_bytes_sparse_gap_truncate_and_overflow() {
        let mut fs = fs();
        let root = fs.root();
        let file = fs.create(&root, b"file", Kind::File, 0o640).unwrap();
        fs.write_at(&file, 4, b"abcd").unwrap();
        let mut b = [0xaa; 16];
        assert_eq!(fs.read_at(&file, 0, &mut b), Ok(8));
        assert_eq!(&b[..8], b"\0\0\0\0abcd");
        assert_eq!(b[8], 0xaa);
        fs.truncate(&file, 5).unwrap();
        fs.truncate(&file, 8).unwrap();
        fs.read_at(&file, 0, &mut b).unwrap();
        assert_eq!(&b[4..8], b"a\0\0\0");
        assert_eq!(fs.read_at(&file, u64::MAX, &mut b), Ok(0));
        assert_eq!(fs.write_at(&file, u64::MAX, b"x"), Err(Error::TooLarge));
        assert_eq!(fs.write_at(&file, u64::MAX, b""), Ok(0));
        assert_eq!(fs.metadata(&file).unwrap().mode, 0o100640);
    }
    #[test]
    fn quota_failure_rolls_back_and_truncate_keeps_capacity_charged() {
        let mut fs = RamFs::new(
            Limits {
                nodes: 3,
                data_capacity: 8,
                file_bytes: 16,
            },
            Timestamp::default(),
        )
        .unwrap();
        let root = fs.root();
        let file = fs.create(&root, b"file", Kind::File, 0o600).unwrap();
        fs.write_at(&file, 0, b"12345678").unwrap();
        let before = fs.usage();
        assert_eq!(fs.write_at(&file, 8, b"x"), Err(Error::NoSpace));
        assert_eq!(fs.usage(), before);
        assert_eq!(fs.metadata(&file).unwrap().size, 8);
        fs.truncate(&file, 0).unwrap();
        assert_eq!(fs.usage(), before);
        fs.remove(&root, b"file", Kind::File).unwrap();
        assert_eq!(fs.usage(), before);
        drop(file);
        assert_eq!(
            fs.usage(),
            Usage {
                nodes: 1,
                data_capacity: 0
            }
        );
    }
    #[test]
    fn open_unlink_and_same_name_recreation_have_distinct_identities() {
        let mut fs = fs();
        let root = fs.root();
        let old = fs.create(&root, b"x", Kind::File, 0o600).unwrap();
        fs.write_at(&old, 0, b"old").unwrap();
        let old_inode = fs.metadata(&old).unwrap().inode;
        fs.remove(&root, b"x", Kind::File).unwrap();
        assert_eq!(fs.metadata(&old).unwrap().links, 0);
        let new = fs.create(&root, b"x", Kind::File, 0o644).unwrap();
        assert_ne!(fs.metadata(&new).unwrap().inode, old_inode);
        fs.write_at(&old, 0, b"yes").unwrap();
        assert_eq!(fs.metadata(&new).unwrap().size, 0);
        let mut b = [0; 3];
        fs.read_at(&old, 0, &mut b).unwrap();
        assert_eq!(&b, b"yes");
    }
    #[test]
    fn node_budget_counts_unlinked_open_handles() {
        let mut fs = RamFs::new(
            Limits {
                nodes: 2,
                ..Limits::default()
            },
            Timestamp::default(),
        )
        .unwrap();
        let root = fs.root();
        let file = fs.create(&root, b"x", Kind::File, 0o600).unwrap();
        fs.remove(&root, b"x", Kind::File).unwrap();
        assert_eq!(
            fs.create(&root, b"y", Kind::File, 0o600).err(),
            Some(Error::NoSpace)
        );
        drop(file);
        assert!(fs.create(&root, b"y", Kind::File, 0o600).is_ok());
    }
    #[test]
    fn foreign_handles_and_name_errors_preserve_state() {
        let mut first = fs();
        let second = fs();
        let root = first.root();
        let other = second.root();
        assert_eq!(
            first.create(&other, b"x", Kind::File, 0o600).err(),
            Some(Error::ForeignNode)
        );
        assert_eq!(first.lookup(&root, b"/").err(), Some(Error::Invalid));
        assert_eq!(
            first.create(&root, b"..", Kind::File, 0o600).err(),
            Some(Error::Invalid)
        );
        assert_eq!(
            first.create(&root, &[b'a'; 256], Kind::File, 0o600).err(),
            Some(Error::NameTooLong)
        );
        assert_eq!(first.usage().nodes, 1);
    }
    #[test]
    fn typed_directory_removal_root_parent_and_stable_entries() {
        let mut fs = fs();
        let root = fs.root();
        assert!(Rc::ptr_eq(&fs.lookup(&root, b"..").unwrap().0, &root.0));
        let dir = fs.create(&root, b"d", Kind::Directory, 0o750).unwrap();
        let file = fs.create(&dir, b"f", Kind::File, 0o600).unwrap();
        assert_eq!(fs.remove(&root, b"d", Kind::File), Err(Error::IsDirectory));
        assert_eq!(
            fs.remove(&root, b"d", Kind::Directory),
            Err(Error::NotEmpty)
        );
        assert_eq!(fs.lookup(&file, b".").err(), Some(Error::NotDirectory));
        let entries = fs.read_dir(&dir).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[2].inode, fs.metadata(&file).unwrap().inode);
        assert_eq!(entries[2].name, b"f");
        assert_eq!(fs.metadata(&root).unwrap().links, 3);
        fs.remove(&dir, b"f", Kind::File).unwrap();
        fs.remove(&root, b"d", Kind::Directory).unwrap();
        assert_eq!(
            fs.create(&dir, b"x", Kind::File, 0o600).err(),
            Some(Error::NotFound)
        );
        assert_eq!(fs.metadata(&root).unwrap().links, 2);
    }
    #[test]
    fn explicit_clock_is_validated_and_written_to_real_node_metadata() {
        let mut fs = fs();
        let root = fs.root();
        let now = Timestamp {
            seconds: 42,
            nanoseconds: 7,
        };
        fs.set_time(now).unwrap();
        let file = fs.create(&root, b"x", Kind::File, 0o600).unwrap();
        assert_eq!(fs.metadata(&file).unwrap().ctime, now);
        assert_eq!(
            fs.set_time(Timestamp {
                seconds: 0,
                nanoseconds: 1_000_000_000
            }),
            Err(Error::Invalid)
        );
        fs.write_at(&file, 0, b"a").unwrap();
        assert_eq!(fs.metadata(&file).unwrap().mtime, now);
    }
}
