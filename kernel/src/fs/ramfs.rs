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
use crate::mm::{
    shared::{PageSource, SharedPage},
    FRAME_SIZE,
};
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
    Permission,
}
pub type Result<T> = core::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    Symlink,
    Fifo,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Includes unlinked nodes kept alive by handles, and the root.
    pub nodes: usize,
    /// Allocated payload frame bytes, rounded up independently per file.
    /// Metadata/alignment overhead is additionally checked by final heap audit.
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
    source: PageSource,
}

enum Contents {
    File(FileData),
    Directory(Vec<Entry>),
    Symlink(Vec<u8>),
    Fifo,
}
#[derive(Default)]
struct FileData {
    pages: Vec<Rc<SharedPage>>,
    length: usize,
}
impl FileData {
    fn len(&self) -> usize {
        self.length
    }
    fn capacity(&self) -> usize {
        self.pages.len() * FRAME_SIZE
    }
    fn read(&self, start: usize, out: &mut [u8]) {
        let mut done = 0;
        while done < out.len() {
            let at = start + done;
            let n = (FRAME_SIZE - at % FRAME_SIZE).min(out.len() - done);
            self.pages[at / FRAME_SIZE].read(at % FRAME_SIZE, &mut out[done..done + n]);
            done += n;
        }
    }
    fn write(&self, start: usize, input: &[u8]) {
        let mut done = 0;
        while done < input.len() {
            let at = start + done;
            let n = (FRAME_SIZE - at % FRAME_SIZE).min(input.len() - done);
            self.pages[at / FRAME_SIZE].write(at % FRAME_SIZE, &input[done..done + n]);
            done += n;
        }
    }
    fn clear(&self, mut start: usize, end: usize) {
        while start < end {
            let offset = start % FRAME_SIZE;
            let n = (FRAME_SIZE - offset).min(end - start);
            self.pages[start / FRAME_SIZE].zero(offset, n);
            start += n;
        }
    }
}

// One guard per mmap operation, cloned without allocation for pages/fork.
// Keeping the inode alive also keeps its quota and canonical data charged.
struct MappingLease(Handle);
impl Drop for MappingLease {
    fn drop(&mut self) {
        self.0 .0.mappings.set(
            self.0
                 .0
                .mappings
                .get()
                .checked_sub(1)
                .expect("mapping lease"),
        );
    }
}
#[derive(Clone)]
pub struct SharedFilePage {
    page: Option<Rc<SharedPage>>,
    _lease: Rc<MappingLease>,
    pub writable: bool,
}
impl SharedFilePage {
    pub fn beyond_eof(&self) -> bool {
        self.page.is_none()
    }
    /// # Safety
    /// Keep the mapping lease alive and invalidate old hardware leaves before dropping it.
    /// EOF reservations have no leaf and return zero only as an unused marker.
    pub unsafe fn identity_address(&self) -> crate::mm::PhysAddr {
        self.page
            .as_ref()
            .map_or(crate::mm::PhysAddr(0), |p| unsafe { p.identity_address() })
    }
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
    link_count: Cell<u32>,
    parent: RefCell<Option<Weak<Node>>>,
    parent_inode: Cell<u64>,
    atime: Cell<Timestamp>,
    mtime: Cell<Timestamp>,
    ctime: Cell<Timestamp>,
    mappings: Cell<usize>,
    // Explicit KEEP_SIZE reservation. File size and mapping visibility are
    // determined by FileData::len, while quota follows allocated capacity.
    reserved_end: Cell<usize>,
    contents: RefCell<Contents>,
}
impl Drop for Node {
    fn drop(&mut self) {
        let capacity = match self.contents.get_mut() {
            Contents::File(v) => v.capacity(),
            Contents::Directory(_) | Contents::Symlink(_) | Contents::Fifo => 0,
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
    /// Direct RAM-file read bypassing multi-layer `dyn FileSystem` vtables.
    /// Returns `None` if the node is not a regular file or is currently borrowed.
    #[inline]
    pub fn fast_read_at(&self, offset: u64, out: &mut [u8]) -> Option<usize> {
        let contents = self.0.contents.try_borrow().ok()?;
        let Contents::File(data) = &*contents else {
            return None;
        };
        let start = usize::try_from(offset).ok()?;
        if start >= data.len() || out.is_empty() {
            return Some(0);
        }
        let count = out.len().min(data.len() - start);
        let page_off = start & (FRAME_SIZE - 1);
        if page_off + count <= FRAME_SIZE {
            data.pages[start / FRAME_SIZE].read(page_off, &mut out[..count]);
        } else {
            data.read(start, &mut out[..count]);
        }
        Some(count)
    }

    /// Direct RAM-file write bypassing multi-layer `dyn FileSystem` vtables
    /// for in-place overwrites and sequential appends (including single-page
    /// backing growth when no holes or shared mmap leases exist).
    #[inline]
    pub fn fast_write_at(&self, offset: u64, input: &[u8]) -> Option<usize> {
        let mut contents = self.0.contents.try_borrow_mut().ok()?;
        let Contents::File(data) = &mut *contents else {
            return None;
        };
        if input.is_empty() {
            return Some(0);
        }
        let start = usize::try_from(offset).ok()?;
        let end = start.checked_add(input.len())?;
        let old_len = data.len();
        if end > old_len {
            if self.0.mappings.get() != 0 || start > old_len {
                return None;
            }
            if end > data.capacity() {
                if end > self.0.quota.limits.file_bytes {
                    return None;
                }
                let new_pages = end.div_ceil(FRAME_SIZE);
                if new_pages != data.pages.len() + 1 {
                    return None;
                }
                let existing = self.0.quota.bytes.get() - data.capacity();
                let charge = new_pages * FRAME_SIZE;
                if charge > self.0.quota.limits.data_capacity - existing {
                    return None;
                }
                data.pages.try_reserve(1).ok()?;
                let page = self.0.quota.source.allocate()?;
                data.pages.push(page);
                self.0.quota.bytes.set(existing + charge);
            }
            data.length = end;
        }
        let page_off = start & (FRAME_SIZE - 1);
        if page_off + input.len() <= FRAME_SIZE {
            data.pages[start / FRAME_SIZE].write(page_off, input);
        } else {
            data.write(start, input);
        }
        let now = self.0.quota.now.get();
        self.0.mtime.set(now);
        self.0.ctime.set(now);
        Some(input.len())
    }

    /// Canonical RAM-file pages. Changing EOF is explicitly EBUSY while any
    /// lease survives (including PROT_NONE/fork/whole-EOF reservations), since
    /// this stage has no reverse-mapping invalidation. Unlink remains legal.
    /// Mappings borrow the same pages used by descriptor IO; no conversion.
    pub fn shared_pages(
        &self,
        offset: u64,
        length: usize,
        writable: bool,
    ) -> Result<Vec<SharedFilePage>> {
        if offset % FRAME_SIZE as u64 != 0 || length == 0 || length > crate::mm::user::MAX_MAP_BYTES
        {
            return Err(Error::Invalid);
        }
        let start = usize::try_from(offset).map_err(|_| Error::Overflow)?;
        start.checked_add(length).ok_or(Error::Overflow)?;
        let contents = self.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &*contents else {
            return Err(Error::IsDirectory);
        };
        let count = length.div_ceil(FRAME_SIZE);
        let mut out = Vec::new();
        out.try_reserve_exact(count).map_err(|_| Error::NoMemory)?;
        // Rc::try_new drops its value on failure; precharge for balanced Drop.
        self.0.mappings.set(
            self.0
                .mappings
                .get()
                .checked_add(1)
                .ok_or(Error::Overflow)?,
        );
        let lease = Rc::try_new(MappingLease(self.clone())).map_err(|_| Error::NoMemory)?;
        // A reserved page wholly past EOF still faults on access.
        let visible = &data.pages[..data.len().div_ceil(FRAME_SIZE)];
        for index in 0..count {
            out.push(SharedFilePage {
                page: visible.get(start / FRAME_SIZE + index).cloned(),
                _lease: lease.clone(),
                writable,
            });
        }
        Ok(out)
    }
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
        Self::with_backing(limits, now, PageSource::Heap)
    }

    pub fn with_backing(limits: Limits, now: Timestamp, source: PageSource) -> Result<Self> {
        let max_bytes = if matches!(source, PageSource::Frames(..)) {
            128 * 1024 * 1024
        } else {
            16 * 1024 * 1024
        };
        if limits.nodes == 0
            || limits.nodes > 256
            || limits.data_capacity > max_bytes
            || limits.file_bytes > max_bytes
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
            source,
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
            link_count: Cell::new(1),
            parent: RefCell::new(parent),
            parent_inode: Cell::new(parent_inode),
            atime: Cell::new(now),
            mtime: Cell::new(now),
            ctime: Cell::new(now),
            mappings: Cell::new(0),
            reserved_end: Cell::new(0),
            contents: RefCell::new(match kind {
                Kind::File => Contents::File(FileData::default()),
                Kind::Directory => Contents::Directory(Vec::new()),
                Kind::Symlink => Contents::Symlink(Vec::new()),
                Kind::Fifo => Contents::Fifo,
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
    pub(super) fn limits(&self) -> Limits {
        self.quota.limits
    }
    pub(super) fn retained_frames(&self) -> usize {
        match self.quota.source {
            PageSource::Frames(..) => self.quota.bytes.get() / FRAME_SIZE,
            PageSource::Heap => 0,
        }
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
            return match &*directory.0.parent.borrow() {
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
        if parent.0.link_count.get() == 0 {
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

    pub fn create_symlink(
        &mut self,
        parent: &Handle,
        name: &[u8],
        target: &[u8],
    ) -> Result<Handle> {
        self.validate(parent)?;
        name_valid(name, false)?;
        if target.is_empty() || target.len() > 4095 || target.contains(&0) {
            return Err(if target.len() > 4095 {
                Error::NameTooLong
            } else {
                Error::Invalid
            });
        }
        let mut contents = parent
            .0
            .contents
            .try_borrow_mut()
            .map_err(|_| Error::Busy)?;
        let Contents::Directory(entries) = &mut *contents else {
            return Err(Error::NotDirectory);
        };
        if parent.0.link_count.get() == 0 {
            return Err(Error::NotFound);
        }
        if entries.iter().any(|entry| entry.name == name) {
            return Err(Error::Exists);
        }
        let name = copy_name(name)?;
        let mut target_vec = Vec::new();
        target_vec
            .try_reserve_exact(target.len())
            .map_err(|_| Error::NoMemory)?;
        target_vec.extend_from_slice(target);
        entries.try_reserve(1).map_err(|_| Error::NoMemory)?;
        let node = Self::allocate(
            &self.quota,
            Some(Rc::downgrade(&parent.0)),
            parent.0.inode,
            Kind::Symlink,
            0o777,
        )?;
        *node.0.contents.borrow_mut() = Contents::Symlink(target_vec);
        entries.push(Entry {
            name,
            node: node.clone(),
        });
        let now = self.quota.now.get();
        parent.0.mtime.set(now);
        parent.0.ctime.set(now);
        Ok(node)
    }

    pub fn read_link(&self, node: &Handle) -> Result<Vec<u8>> {
        self.validate(node)?;
        let contents = node.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let Contents::Symlink(target) = &*contents else {
            return Err(Error::Invalid);
        };
        let mut out = Vec::new();
        out.try_reserve_exact(target.len())
            .map_err(|_| Error::NoMemory)?;
        out.extend_from_slice(target);
        Ok(out)
    }

    pub fn link(&mut self, parent: &Handle, name: &[u8], target: &Handle) -> Result<()> {
        self.validate(parent)?;
        self.validate(target)?;
        name_valid(name, false)?;
        if target.0.kind == Kind::Directory {
            return Err(Error::Permission);
        }
        let mut contents = parent
            .0
            .contents
            .try_borrow_mut()
            .map_err(|_| Error::Busy)?;
        let Contents::Directory(entries) = &mut *contents else {
            return Err(Error::NotDirectory);
        };
        if parent.0.link_count.get() == 0 {
            return Err(Error::NotFound);
        }
        if entries.iter().any(|entry| entry.name == name) {
            return Err(Error::Exists);
        }
        let new_links = target
            .0
            .link_count
            .get()
            .checked_add(1)
            .ok_or(Error::Overflow)?;
        let name = copy_name(name)?;
        entries.try_reserve(1).map_err(|_| Error::NoMemory)?;
        entries.push(Entry {
            name,
            node: target.clone(),
        });
        target.0.link_count.set(new_links);
        let now = self.quota.now.get();
        target.0.ctime.set(now);
        parent.0.mtime.set(now);
        parent.0.ctime.set(now);
        Ok(())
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
        Self::check_removal(node, expected)?;
        node.link_count.set(node.link_count.get().saturating_sub(1));
        let now = self.quota.now.get();
        node.ctime.set(now);
        entries.remove(index);
        parent.0.mtime.set(now);
        parent.0.ctime.set(now);
        Ok(())
    }

    fn check_removal(node: &Node, expected: Kind) -> Result<()> {
        if expected == Kind::Directory {
            if node.kind != Kind::Directory {
                return Err(Error::NotDirectory);
            }
            let data = node.contents.try_borrow().map_err(|_| Error::Busy)?;
            if matches!(&*data, Contents::Directory(children) if !children.is_empty()) {
                return Err(Error::NotEmpty);
            }
        } else if node.kind == Kind::Directory {
            return Err(Error::IsDirectory);
        }
        Ok(())
    }

    /// Move a linked entry within this volume without replacing its inode.
    /// Prepare allocatable names/slots before unpublishing either entry.
    pub fn rename(
        &mut self,
        (old_parent, old_name): (&Handle, &[u8]),
        (new_parent, new_name): (&Handle, &[u8]),
        no_replace: bool,
    ) -> Result<()> {
        name_valid(old_name, false)?;
        name_valid(new_name, false)?;
        let source = self.lookup(old_parent, old_name)?;
        if new_parent.0.link_count.get() == 0 {
            return Err(Error::NotFound);
        }
        let target = match self.lookup(new_parent, new_name) {
            Ok(_) if no_replace => return Err(Error::Exists),
            Ok(node) if Rc::ptr_eq(&source.0, &node.0) => return Ok(()),
            Ok(node) => {
                Self::check_removal(&node.0, source.kind())?;
                Some(node)
            }
            Err(Error::NotFound) => None,
            Err(error) => return Err(error),
        };
        if source.kind() == Kind::Directory {
            let mut ancestor = Some(new_parent.0.clone());
            while let Some(node) = ancestor {
                if Rc::ptr_eq(&source.0, &node) {
                    return Err(Error::Invalid);
                }
                ancestor = node.parent.borrow().as_ref().and_then(Weak::upgrade);
            }
        }
        let name = copy_name(new_name)?;
        let mut old_contents = old_parent
            .0
            .contents
            .try_borrow_mut()
            .map_err(|_| Error::Busy)?;
        let Contents::Directory(old_entries) = &mut *old_contents else {
            return Err(Error::NotDirectory);
        };
        let old_index = old_entries
            .iter()
            .position(|entry| entry.name == old_name)
            .expect("looked up source");
        if Rc::ptr_eq(&old_parent.0, &new_parent.0) {
            if let Some(index) = old_entries.iter().position(|entry| entry.name == new_name) {
                old_entries.swap(old_index, index);
                old_entries.remove(old_index);
            }
            let entry = old_entries
                .iter_mut()
                .find(|entry| entry.name == old_name)
                .expect("source still linked");
            entry.name = name;
        } else {
            let mut new_contents = new_parent
                .0
                .contents
                .try_borrow_mut()
                .map_err(|_| Error::Busy)?;
            let Contents::Directory(new_entries) = &mut *new_contents else {
                return Err(Error::NotDirectory);
            };
            let new_index = new_entries.iter().position(|entry| entry.name == new_name);
            if new_index.is_none() {
                new_entries.try_reserve(1).map_err(|_| Error::NoMemory)?;
            }
            let mut entry = old_entries.remove(old_index);
            entry.name = name;
            if let Some(index) = new_index {
                new_entries[index] = entry;
            } else {
                new_entries.push(entry);
            }
            *source.0.parent.borrow_mut() = Some(Rc::downgrade(&new_parent.0));
            source.0.parent_inode.set(new_parent.0.inode);
        }
        let now = self.quota.now.get();
        if let Some(target) = target {
            target
                .0
                .link_count
                .set(target.0.link_count.get().saturating_sub(1));
            target.0.ctime.set(now);
        }
        source.0.ctime.set(now);
        for parent in [old_parent, new_parent] {
            parent.0.mtime.set(now);
            parent.0.ctime.set(now);
        }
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
        data.read(start, &mut out[..count]);
        node.0.atime.set(self.quota.now.get());
        Ok(count)
    }

    /// Batched page-level read: validates and borrows the file once, then
    /// invokes `visit(page, page_offset, chunk_len)` across contiguous backing
    /// pages so large multi-page reads avoid per-4KiB VFS/borrow/atime overhead.
    pub fn read_at_pages(
        &self,
        node: &Handle,
        offset: u64,
        count: usize,
        visit: &mut dyn FnMut(&SharedPage, usize, usize) -> core::result::Result<usize, ()>,
    ) -> Result<usize> {
        self.validate(node)?;
        let contents = node.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &*contents else {
            return Err(Error::IsDirectory);
        };
        if offset >= data.len() as u64 || count == 0 {
            return Ok(0);
        }
        let start = offset as usize;
        let total = count.min(data.len() - start);
        let mut done = 0usize;
        while done < total {
            let at = start + done;
            let page_off = at % FRAME_SIZE;
            let chunk = (FRAME_SIZE - page_off).min(total - done);
            match visit(&data.pages[at / FRAME_SIZE], page_off, chunk) {
                Ok(n) if n <= chunk => {
                    done += n;
                    if n < chunk {
                        break;
                    }
                }
                _ => break,
            }
        }
        node.0.atime.set(self.quota.now.get());
        Ok(done)
    }
    fn resize(&self, data: &mut FileData, length: usize, node: &Node) -> Result<()> {
        if length > self.quota.limits.file_bytes {
            return Err(Error::TooLarge);
        }
        if length == data.len() {
            return Ok(());
        }
        if node.mappings.get() != 0 {
            return Err(Error::Busy);
        }
        let old = data.len();
        let capacity = if length < old {
            length
        } else {
            length.max(node.reserved_end.get())
        };
        self.set_capacity(data, capacity)?;
        // User mappings of the last page can have written beyond the old EOF.
        // Clear that tail on growth, and the retained partial page on shrink.
        if length < old {
            data.clear(length, data.capacity());
        } else {
            data.clear(old, length);
        }
        data.length = length;
        Ok(())
    }

    fn resize_for_write(
        &self,
        data: &mut FileData,
        write_start: usize,
        length: usize,
        node: &Node,
    ) -> Result<()> {
        if length > self.quota.limits.file_bytes {
            return Err(Error::TooLarge);
        }
        if length == data.len() {
            return Ok(());
        }
        if node.mappings.get() != 0 {
            return Err(Error::Busy);
        }
        let old = data.len();
        let capacity = length.max(node.reserved_end.get());
        self.set_capacity(data, capacity)?;
        // Only zero any gap strictly between old EOF and write_start; bytes in
        // [write_start, length) are about to be completely overwritten by the
        // caller.
        if write_start > old {
            data.clear(old, write_start);
        }
        data.length = length;
        Ok(())
    }

    /// Charge physical capacity only on success. A partial allocation drops
    /// the new leases without publishing pages or changing the old EOF.
    fn set_capacity(&self, data: &mut FileData, capacity: usize) -> Result<()> {
        let pages = capacity.div_ceil(FRAME_SIZE);
        let existing = self.quota.bytes.get() - data.capacity();
        let charge = pages * FRAME_SIZE;
        if charge > self.quota.limits.data_capacity - existing {
            return Err(Error::NoSpace);
        }
        if pages > data.pages.len() {
            let growth = pages - data.pages.len();
            if growth == 1 {
                data.pages.try_reserve(1).map_err(|_| Error::NoMemory)?;
                let page = self.quota.source.allocate().ok_or(Error::NoMemory)?;
                data.pages.push(page);
            } else {
                let mut pending = Vec::new();
                pending
                    .try_reserve_exact(growth)
                    .map_err(|_| Error::NoMemory)?;
                for _ in 0..growth {
                    pending.push(self.quota.source.allocate().ok_or(Error::NoMemory)?);
                }
                data.pages
                    .try_reserve(growth)
                    .map_err(|_| Error::NoMemory)?;
                data.pages.extend(pending);
            }
        } else {
            data.pages.truncate(pages);
        }
        self.quota.bytes.set(existing + charge);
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
            self.resize_for_write(data, start, end, &node.0)?;
        }
        data.write(start, input);
        node.0.mtime.set(self.quota.now.get());
        node.0.ctime.set(self.quota.now.get());
        Ok(input.len())
    }

    /// Batched page-level write: validates, borrows, and grows backing capacity
    /// once for the full range, then invokes `visit(page, page_offset, chunk_len)`
    /// per backing page. If `visit` stops early (e.g. unmapped user page), EOF
    /// is trimmed back to `old_len.max(start + done)`.
    pub fn write_at_pages(
        &mut self,
        node: &Handle,
        offset: u64,
        count: usize,
        visit: &mut dyn FnMut(&SharedPage, usize, usize) -> core::result::Result<usize, ()>,
    ) -> Result<usize> {
        self.validate(node)?;
        let mut contents = node.0.contents.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &mut *contents else {
            return Err(Error::IsDirectory);
        };
        if count == 0 {
            return Ok(0);
        }
        let start = usize::try_from(offset).map_err(|_| Error::TooLarge)?;
        let end = start.checked_add(count).ok_or(Error::TooLarge)?;
        let old_len = data.len();
        if end > old_len {
            self.resize_for_write(data, start, end, &node.0)?;
        }
        let mut done = 0usize;
        while done < count {
            let at = start + done;
            let page_off = at % FRAME_SIZE;
            let chunk = (FRAME_SIZE - page_off).min(count - done);
            match visit(&data.pages[at / FRAME_SIZE], page_off, chunk) {
                Ok(n) if n <= chunk => {
                    done += n;
                    if n < chunk {
                        break;
                    }
                }
                _ => break,
            }
        }
        if done < count {
            let committed_len = old_len.max(start + done);
            if committed_len < data.length {
                data.length = committed_len;
            }
        }
        if done > 0 {
            node.0.mtime.set(self.quota.now.get());
            node.0.ctime.set(self.quota.now.get());
        }
        Ok(done)
    }
    pub fn truncate(&mut self, node: &Handle, length: u64) -> Result<()> {
        self.validate(node)?;
        let Ok(mut contents) = node.0.contents.try_borrow_mut() else {
            // A same-size truncate does not reallocate or drop mapped pages.
            if let Ok(ro) = node.0.contents.try_borrow() {
                if let Contents::File(data) = &*ro {
                    if data.len() as u64 == length {
                        return Ok(());
                    }
                }
            }
            return Err(Error::Busy);
        };
        let Contents::File(data) = &mut *contents else {
            return Err(Error::IsDirectory);
        };
        let length = usize::try_from(length).map_err(|_| Error::TooLarge)?;
        let shrinking = length < data.len();
        self.resize(data, length, &node.0)?;
        if shrinking {
            node.0
                .reserved_end
                .set(node.0.reserved_end.get().min(length));
        }
        node.0.mtime.set(self.quota.now.get());
        node.0.ctime.set(self.quota.now.get());
        Ok(())
    }
    /// Back the dense prefix through `end`, independently of logical EOF
    /// for KEEP_SIZE. The last inode reference owns and releases the charge.
    pub fn allocate_to(&mut self, node: &Handle, end: u64, keep_size: bool) -> Result<()> {
        self.validate(node)?;
        let end = usize::try_from(end).map_err(|_| Error::TooLarge)?;
        if end > self.quota.limits.file_bytes {
            return Err(Error::TooLarge);
        }
        let mut contents = node.0.contents.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Contents::File(data) = &mut *contents else {
            return Err(Error::IsDirectory);
        };
        if end <= data.len() {
            return Ok(());
        }
        if !keep_size {
            self.resize(data, end, &node.0)?;
            node.0.mtime.set(self.quota.now.get());
        } else {
            if end > data.capacity() {
                if node.0.mappings.get() != 0 {
                    return Err(Error::Busy);
                }
                self.set_capacity(data, end)?;
            }
            node.0.reserved_end.set(node.0.reserved_end.get().max(end));
        }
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
    pub fn set_times(
        &mut self,
        node: &Handle,
        times: [Option<Timestamp>; 2],
        now: Timestamp,
    ) -> Result<()> {
        self.validate(node)?;
        if now.nanoseconds >= 1_000_000_000
            || times
                .iter()
                .flatten()
                .any(|ts| ts.nanoseconds >= 1_000_000_000)
        {
            return Err(Error::Invalid);
        }
        if let [None, None] = times {
            return Ok(());
        }
        if let Some(atime) = times[0] {
            node.0.atime.set(atime);
        }
        if let Some(mtime) = times[1] {
            node.0.mtime.set(mtime);
        }
        node.0.ctime.set(now);
        Ok(())
    }
    pub fn metadata(&self, node: &Handle) -> Result<Metadata> {
        self.validate(node)?;
        let contents = node.0.contents.try_borrow().map_err(|_| Error::Busy)?;
        let (size, links, blocks_512) = match &*contents {
            Contents::File(data) => (
                data.len() as u64,
                node.0.link_count.get(),
                (data.capacity() / 512) as u64,
            ),
            Contents::Symlink(target) => (target.len() as u64, node.0.link_count.get(), 0),
            Contents::Fifo => (0, node.0.link_count.get(), 0),
            Contents::Directory(entries) => (
                0,
                if node.0.link_count.get() > 0 {
                    2 + entries
                        .iter()
                        .filter(|entry| entry.node.0.kind == Kind::Directory)
                        .count() as u32
                } else {
                    0
                },
                0,
            ),
        };
        Ok(Metadata {
            inode: node.0.inode,
            mode: node.0.mode.get()
                | match node.0.kind {
                    Kind::File => 0o100000,
                    Kind::Directory => 0o040000,
                    Kind::Symlink => 0o120000,
                    Kind::Fifo => 0o010000,
                },
            rdev: 0,
            links,
            uid: node.0.uid.get(),
            gid: node.0.gid.get(),
            size,
            block_size: 4096,
            // Report actual payload capacity in the stat ABI's 512-byte units.
            blocks_512,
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
            inode: node.0.parent_inode.get(),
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
    fn rename_preserves_identity_reparents_and_keeps_replaced_handles() {
        let mut fs = fs();
        let root = fs.root();
        let dir = fs.create(&root, b"dir", Kind::Directory, 0o755).unwrap();
        let child = fs.create(&dir, b"child", Kind::Directory, 0o755).unwrap();
        assert_eq!(
            fs.rename((&root, b"dir"), (&child, b"loop"), false),
            Err(Error::Invalid)
        );
        let to = fs.create(&root, b"to", Kind::Directory, 0o755).unwrap();
        fs.rename((&dir, b"child"), (&to, b"moved"), false).unwrap();
        assert!(matches!(fs.lookup(&dir, b"child"), Err(Error::NotFound)));
        assert!(Rc::ptr_eq(&fs.lookup(&child, b"..").unwrap().0, &to.0));
        assert_eq!(
            fs.read_dir(&child).unwrap()[1].inode,
            fs.metadata(&to).unwrap().inode
        );
        let a = fs.create(&root, b"a", Kind::File, 0o600).unwrap();
        let b = fs.create(&root, b"b", Kind::File, 0o600).unwrap();
        fs.write_at(&b, 0, b"old").unwrap();
        assert_eq!(
            fs.rename((&root, b"a"), (&root, b"b"), true),
            Err(Error::Exists)
        );
        fs.rename((&root, b"a"), (&root, b"b"), false).unwrap();
        assert!(Rc::ptr_eq(&fs.lookup(&root, b"b").unwrap().0, &a.0));
        assert_eq!(fs.metadata(&b).unwrap().links, 0);
        let mut bytes = [0; 3];
        assert_eq!(fs.read_at(&b, 0, &mut bytes), Ok(3));
        assert_eq!(&bytes, b"old");
    }

    #[test]
    fn set_times_is_atomic_and_preserves_omitted_fields() {
        let mut fs = fs();
        let file = fs.create(&fs.root(), b"file", Kind::File, 0o600).unwrap();
        let now = Timestamp {
            seconds: 9,
            nanoseconds: 8,
        };
        let explicit = Timestamp {
            seconds: -4,
            nanoseconds: 5,
        };
        fs.set_times(&file, [None, Some(explicit)], now).unwrap();
        let after = fs.metadata(&file).unwrap();
        assert_eq!(
            (after.atime, after.mtime, after.ctime),
            (Timestamp::default(), explicit, now)
        );
        let invalid = Timestamp {
            seconds: 0,
            nanoseconds: 1_000_000_000,
        };
        assert_eq!(
            fs.set_times(&file, [Some(explicit), Some(invalid)], now),
            Err(Error::Invalid)
        );
        fs.set_times(&file, [None, None], Timestamp::default())
            .unwrap();
        assert_eq!(fs.metadata(&file).unwrap(), after);
    }

    #[test]
    fn canonical_shared_pages_fd_io_eof_and_last_lease() {
        let mut fs = fs();
        let root = fs.root();
        let f = fs.create(&root, b"shared", Kind::File, 0o600).unwrap();
        fs.write_at(&f, 4095, b"ab").unwrap();
        let pages = f.shared_pages(0, 12288, true).unwrap();
        assert!(!pages[0].beyond_eof() && !pages[1].beyond_eof() && pages[2].beyond_eof());
        let aliases = f.shared_pages(4096, 4096, false).unwrap();
        assert!(Rc::ptr_eq(
            pages[1].page.as_ref().unwrap(),
            aliases[0].page.as_ref().unwrap()
        ));
        pages[0].page.as_ref().unwrap().write(4095, b"X");
        let mut out = [0; 2];
        fs.read_at(&f, 4095, &mut out).unwrap();
        assert_eq!(&out, b"Xb");
        fs.write_at(&f, 4096, b"Y").unwrap();
        aliases[0].page.as_ref().unwrap().read(0, &mut out);
        assert_eq!(&out, b"Y\0");
        assert_eq!(fs.truncate(&f, 0), Err(Error::Busy));
        assert_eq!(fs.write_at(&f, 4097, b"z"), Err(Error::Busy));
        assert_eq!(fs.metadata(&f).unwrap().size, 4097);
        fs.remove(&root, b"shared", Kind::File).unwrap();
        let charge = fs.usage();
        drop(f);
        drop(pages);
        assert_eq!(fs.usage(), charge);
        drop(aliases);
        assert_eq!(
            fs.usage(),
            Usage {
                nodes: 1,
                data_capacity: 0
            }
        );
    }
    #[test]
    fn allocation_charges_quota_and_survives_canonical_mapping_without_exposing_eof() {
        let mut fs = RamFs::new(
            Limits {
                nodes: 4,
                data_capacity: 8192,
                file_bytes: 16384,
            },
            Timestamp::default(),
        )
        .unwrap();
        let root = fs.root();
        let file = fs.create(&root, b"file", Kind::File, 0o600).unwrap();
        fs.write_at(&file, 0, b"abc").unwrap();
        fs.allocate_to(&file, 4097, true).unwrap();
        let reserved = fs.usage();
        assert!(reserved.data_capacity >= 4097);
        assert_eq!(fs.metadata(&file).unwrap().size, 3);
        assert_eq!(fs.allocate_to(&file, 8193, true), Err(Error::NoSpace));
        assert_eq!(fs.usage(), reserved);

        let pages = file.shared_pages(0, 8192, true).unwrap();
        assert!(!pages[0].beyond_eof());
        assert!(pages[1].beyond_eof());
        let charged = fs.usage();
        assert_eq!(charged.data_capacity, 8192);
        assert_eq!(fs.allocate_to(&file, 4097, false), Err(Error::Busy));
        pages[0].page.as_ref().unwrap().write(4095, b"x");
        drop(pages);

        fs.write_at(&file, 4096, b"z").unwrap();
        assert_eq!(fs.usage(), charged);
        let mut end = [0xff; 2];
        assert_eq!(fs.read_at(&file, 4095, &mut end).unwrap(), 2);
        assert_eq!(&end, b"\0z");
        fs.remove(&root, b"file", Kind::File).unwrap();
        assert_eq!(fs.usage(), charged);
        drop(file);
        assert_eq!(fs.usage().data_capacity, 0);
    }

    #[test]
    fn subpage_quota_rejects_writes_and_eof_guard_clones() {
        let mut fs = RamFs::new(
            Limits {
                nodes: 4,
                data_capacity: 8,
                file_bytes: 16,
            },
            Timestamp::default(),
        )
        .unwrap();
        let root = fs.root();
        let f = fs.create(&root, b"x", Kind::File, 0o600).unwrap();
        let before = fs.usage();
        assert_eq!(fs.write_at(&f, 0, b"abc"), Err(Error::NoSpace));
        assert_eq!(fs.usage(), before);
        let eof = f.shared_pages(4096, 4096, true).unwrap();
        let inherited = eof[0].clone();
        drop(eof);
        assert_eq!(fs.truncate(&f, 1), Err(Error::Busy));
        drop(inherited);
        assert_eq!(fs.truncate(&f, 1), Err(Error::NoSpace));
    }
    #[test]
    fn shared_unmapped_length_change_zeroes_the_retained_page() {
        let mut fs = fs();
        let root = fs.root();
        let f = fs.create(&root, b"x", Kind::File, 0o600).unwrap();
        fs.write_at(&f, 0, b"abcd").unwrap();
        let p = f.shared_pages(0, 4096, true).unwrap();
        assert_eq!(unsafe { p[0].identity_address() }.0 % 4096, 0);
        assert_eq!(fs.truncate(&f, 4), Ok(()));
        drop(p);
        fs.truncate(&f, 2).unwrap();
        fs.truncate(&f, 4).unwrap();
        let mut b = [0; 4];
        fs.read_at(&f, 0, &mut b).unwrap();
        assert_eq!(&b, b"ab\0\0");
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
    fn quota_failure_preserves_pages_and_truncate_releases_them() {
        let mut fs = RamFs::new(
            Limits {
                nodes: 3,
                data_capacity: FRAME_SIZE,
                file_bytes: FRAME_SIZE * 2,
            },
            Timestamp::default(),
        )
        .unwrap();
        let root = fs.root();
        let file = fs.create(&root, b"file", Kind::File, 0o600).unwrap();
        fs.write_at(&file, 0, b"12345678").unwrap();
        let before = fs.usage();
        assert_eq!(
            fs.write_at(&file, FRAME_SIZE as u64, b"x"),
            Err(Error::NoSpace)
        );
        assert_eq!(fs.usage(), before);
        assert_eq!(fs.metadata(&file).unwrap().size, 8);
        fs.truncate(&file, 0).unwrap();
        assert_eq!(fs.usage().data_capacity, 0);
        fs.remove(&root, b"file", Kind::File).unwrap();
        assert_eq!(fs.usage().nodes, before.nodes);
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
    #[test]
    fn symlink_hard_link_and_fifo_semantics() {
        let mut fs = fs();
        let root = fs.root();
        let file = fs.create(&root, b"orig", Kind::File, 0o644).unwrap();
        assert_eq!(fs.metadata(&file).unwrap().links, 1);
        fs.link(&root, b"hard", &file).unwrap();
        assert_eq!(fs.metadata(&file).unwrap().links, 2);
        assert_eq!(fs.link(&root, b"dirlink", &root), Err(Error::Permission));
        fs.remove(&root, b"orig", Kind::File).unwrap();
        assert_eq!(fs.metadata(&file).unwrap().links, 1);
        fs.remove(&root, b"hard", Kind::File).unwrap();
        assert_eq!(fs.metadata(&file).unwrap().links, 0);

        let link = fs.create_symlink(&root, b"sym", b"target/path").unwrap();
        assert_eq!(fs.read_link(&link).unwrap(), b"target/path");
        assert_eq!(fs.metadata(&link).unwrap().mode & 0o170000, 0o120000);
        assert_eq!(fs.metadata(&link).unwrap().size, 11);
        fs.remove(&root, b"sym", Kind::File).unwrap();
        assert_eq!(fs.metadata(&link).unwrap().links, 0);

        let fifo = fs.create(&root, b"pipe", Kind::Fifo, 0o600).unwrap();
        assert_eq!(fs.metadata(&fifo).unwrap().mode & 0o170000, 0o010000);
        fs.remove(&root, b"pipe", Kind::File).unwrap();
    }
}
