//! The bounded lookup of a path and the bounded read of a regular file.
//!
//! The volume owns the device and the superblock that were checked when it
//! was opened. A caller never names a group of the file system and never
//! brings an inode of its own: the volume reads every inode that it uses from
//! the device that it owns. There is no global file system, no table of the
//! open files and no lock: the volume is a value that a caller owns.
//!
//! The paths are the bytes of the disk and are never decoded as text. Only
//! absolute paths are accepted. Every component of a path is looked up in the
//! directory that the path names, so that a component that is not a directory
//! is reported instead of being removed from the path.
//!
//! The reader is bounded on purpose:
//!
//!   * a path is at most `MAX_PATH` bytes long, a name of a component is at
//!     most `MAX_NAME` bytes long and a path has at most `MAX_COMPONENTS`
//!     components;
//!   * one read returns at most `MAX_READ` bytes and the caller lends the
//!     buffer, so that the memory of the kernel never grows with the size of
//!     a file;
//!   * a symbolic link is never followed and a file that is neither a
//!     regular file nor a directory is refused;
//!   * validated logical holes of regular files read as zero, while an
//!     uninitialized extent, an index and invalid extent metadata are still
//!     refused. Directory holes never become fabricated directory records.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::fs::ext4_ro::{
    extent_layout, locate_file_blocks, locate_single_file_block, lookup_directory_entry,
    read_directory, read_inode, read_superblock, BlockRead, DirEntry, ExtentLayout, FsError, Inode,
    Superblock, BLOCK_SIZE,
};

/// The longest path that this reader accepts.
pub const MAX_PATH: usize = 4096;

/// The longest name of one component of a path.
pub const MAX_NAME: usize = 255;

/// The greatest number of the components of a path.
pub const MAX_COMPONENTS: usize = 32;

/// The greatest number of the bytes that one read may return.
pub const MAX_READ: usize = crate::fs::ext4_ro::MAX_FILE_READ_BYTES;

/// The number of the inode of the root directory.
pub const ROOT_INODE: u32 = 2;

/// The mask of the mode of a file.
const MODE_MASK: u16 = 0o170000;

/// The mode of a regular file.
const MODE_REGULAR: u16 = 0o100000;

/// The mode of a directory.
const MODE_DIRECTORY: u16 = 0o040000;

/// The mode of a symbolic link.
const MODE_SYMBOLIC_LINK: u16 = 0o120000;

/// The name of the entry that names the directory itself.
const NAME_DOT: &[u8] = b".";

/// The name of the entry that names the parent of the directory.
const NAME_DOT_DOT: &[u8] = b"..";

/// The counter of the identities of the volumes.
///
/// The counter hands out one identity after another and never hands out an
/// identity twice: when it is used up, it refuses instead of wrapping around
/// and giving an identity to a second volume. The counter is a number and not
/// a file system: it holds no state of any volume and no state of any file.
struct IdentityCounter {
    /// The identity that the next volume will get.
    next: AtomicUsize,
    /// The identity that is refused.
    limit: usize,
}

impl IdentityCounter {
    /// A counter that starts at the first identity.
    const fn new(limit: usize) -> Self {
        IdentityCounter {
            next: AtomicUsize::new(1),
            limit,
        }
    }

    /// The next identity, or an error when the counter is used up.
    fn take(&self) -> Result<usize, FsError> {
        self.next
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                if current < self.limit {
                    current.checked_add(1)
                } else {
                    None
                }
            })
            .map_err(|_| FsError::Exhausted)
    }
}

/// The identities of the volumes of the kernel.
///
/// The counter is a global, but it is only a counter: it holds no file
/// system, no file and no state of a volume.
// Reserve the upper half of anonymous minors for writable memory mounts.
static VOLUME_IDENTITIES: IdentityCounter = IdentityCounter::new(1 << 19);

pub(super) fn take_volume_identity() -> Result<u64, FsError> {
    VOLUME_IDENTITIES.take().map(|id| id as u64)
}

/// A file that a path of a volume names.
///
/// The node holds the number of the inode and the values that the inode had
/// when it was read. The reader of a file reads the inode again, so that a
/// node never carries the contents of an inode into a read.
///
/// The node holds the identity of the volume that read the inode. A node of
/// another volume is refused, so that a number of an inode of one volume is
/// never read in another volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Node {
    /// The identity of the volume that read the inode.
    owner: usize,
    /// The number of the inode of the file.
    number: u32,
    /// The mode of the file.
    mode: u16,
    /// The size of the file.
    size: u64,
}

impl Node {
    /// The identity of the immutable volume that owns this inode.
    pub fn owner(&self) -> usize {
        self.owner
    }

    /// The number of the inode of the file.
    pub fn number(&self) -> u32 {
        self.number
    }

    /// The mode of the file.
    pub fn mode(&self) -> u16 {
        self.mode
    }

    /// The size of the file.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Whether the file is a directory.
    pub fn is_directory(&self) -> bool {
        self.mode & MODE_MASK == MODE_DIRECTORY
    }

    /// Whether the file is a regular file.
    pub fn is_regular(&self) -> bool {
        self.mode & MODE_MASK == MODE_REGULAR
    }

    /// Whether the file is a symbolic link.
    pub fn is_symbolic_link(&self) -> bool {
        self.mode & MODE_MASK == MODE_SYMBOLIC_LINK
    }
}

const DENTRY_CACHE_SLOTS: usize = 128;
const DENTRY_MAX_NAME: usize = 48;
const META_CACHE_SLOTS: usize = 32;
#[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
const INODE_CACHE_SLOTS: usize = 8;

#[derive(Clone, Copy)]
struct DentrySlot {
    owner: usize,
    dir_ino: u32,
    name_len: u8,
    /// 0 = empty, 1 = positive (`node` valid), 2 = negative (`NotFound`).
    state: u8,
    name: [u8; DENTRY_MAX_NAME],
    node: Node,
}

impl DentrySlot {
    const EMPTY: Self = Self {
        owner: 0,
        dir_ino: 0,
        name_len: 0,
        state: 0,
        name: [0; DENTRY_MAX_NAME],
        node: Node {
            owner: 0,
            number: 0,
            mode: 0,
            size: 0,
        },
    };
}

#[derive(Clone, Copy)]
struct MetaSlot {
    owner: usize,
    ino: u32,
    meta: super::metadata::Metadata,
}

#[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
#[derive(Clone, Copy)]
struct InodeSlot {
    owner: usize,
    ino: u32,
    inode: Inode,
}

#[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
struct KernelExt4Cache {
    dentries: core::cell::UnsafeCell<[DentrySlot; DENTRY_CACHE_SLOTS]>,
    metas: core::cell::UnsafeCell<[Option<MetaSlot>; META_CACHE_SLOTS]>,
    inodes: core::cell::UnsafeCell<[Option<InodeSlot>; INODE_CACHE_SLOTS]>,
}

// SAFETY: accessed solely on the single hart in S/PLV0 with interrupts masked;
// every entry is tagged with the monotonic `ReadOnlyVolume::identity` (`>= 1`),
// preventing aliasing across volumes while keeping kernel heap peak untouched.
#[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
unsafe impl Sync for KernelExt4Cache {}

#[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
static KERNEL_EXT4_CACHE: KernelExt4Cache = KernelExt4Cache {
    dentries: core::cell::UnsafeCell::new([DentrySlot::EMPTY; DENTRY_CACHE_SLOTS]),
    metas: core::cell::UnsafeCell::new([None; META_CACHE_SLOTS]),
    inodes: core::cell::UnsafeCell::new([None; INODE_CACHE_SLOTS]),
};

#[inline]
fn dentry_slot_index(dir_ino: u32, name: &[u8]) -> usize {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ u64::from(dir_ino);
    for &b in name {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    (h as usize) & (DENTRY_CACHE_SLOTS - 1)
}

/// A file system that is read and never written.
///
/// The volume owns the device and the superblock that was checked when the
/// volume was opened. Every read of the volume goes through these two, so
/// that the geometry of the file system is the one that was validated and
/// not the one that a caller names. Because the volume is strictly immutable,
/// bounded positive/negative dentry and inode-metadata caches avoid repeated
/// directory scans on hot `openat`/`stat`/`unlinkat` lookups.
pub struct ReadOnlyVolume<D> {
    /// The identity of the volume.
    identity: usize,
    /// The device that holds the file system.
    device: D,
    /// The superblock that was checked when the volume was opened.
    superblock: Superblock,
    root_cache: Option<Node>,
    #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
    dentry_cache: alloc::boxed::Box<[DentrySlot]>,
    #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
    meta_cache: alloc::boxed::Box<[Option<MetaSlot>]>,
}

impl<D: BlockRead> ReadOnlyVolume<D> {
    #[inline]
    fn meta_lookup(&self, ino: u32) -> Option<super::metadata::Metadata> {
        let slot = (ino as usize) & (META_CACHE_SLOTS - 1);
        #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
        let entry = {
            // SAFETY: sole hart in non-interruptible kernel mode; no concurrent borrows.
            unsafe { (*KERNEL_EXT4_CACHE.metas.get())[slot] }
        };
        #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
        let entry = self.meta_cache.get(slot).copied().flatten();
        entry
            .filter(|e| e.owner == self.identity && e.ino == ino)
            .map(|e| e.meta)
    }

    #[inline]
    fn meta_store(&mut self, ino: u32, meta: super::metadata::Metadata) {
        let slot = (ino as usize) & (META_CACHE_SLOTS - 1);
        let entry = Some(MetaSlot {
            owner: self.identity,
            ino,
            meta,
        });
        #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
        {
            // SAFETY: sole hart in non-interruptible kernel mode; exclusive `&mut self`.
            unsafe { (*KERNEL_EXT4_CACHE.metas.get())[slot] = entry };
        }
        #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
        if let Some(cell) = self.meta_cache.get_mut(slot) {
            *cell = entry;
        }
    }

    #[inline]
    fn dentry_lookup(
        &self,
        idx: usize,
        dir_ino: u32,
        name: &[u8],
    ) -> Option<Result<Node, FsError>> {
        #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
        let entry = {
            // SAFETY: sole hart in non-interruptible kernel mode; copied by value.
            unsafe { (*KERNEL_EXT4_CACHE.dentries.get())[idx] }
        };
        #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
        let entry = *self.dentry_cache.get(idx)?;
        if entry.state != 0
            && entry.owner == self.identity
            && entry.dir_ino == dir_ino
            && entry.name_len as usize == name.len()
            && &entry.name[..name.len()] == name
        {
            Some(if entry.state == 1 {
                Ok(entry.node)
            } else {
                Err(FsError::NotFound)
            })
        } else {
            None
        }
    }

    #[inline]
    fn dentry_store(&mut self, idx: usize, dir_ino: u32, name: &[u8], found: Option<Node>) {
        let mut slot = DentrySlot::EMPTY;
        slot.owner = self.identity;
        slot.dir_ino = dir_ino;
        slot.name_len = name.len() as u8;
        slot.name[..name.len()].copy_from_slice(name);
        if let Some(node) = found {
            slot.node = node;
            slot.state = 1;
        } else {
            slot.state = 2;
        }
        #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
        {
            // SAFETY: sole hart in non-interruptible kernel mode; exclusive `&mut self`.
            unsafe { (*KERNEL_EXT4_CACHE.dentries.get())[idx] = slot };
        }
        #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
        if let Some(cell) = self.dentry_cache.get_mut(idx) {
            *cell = slot;
        }
    }

    /// Read immutable inode metadata after validating this node's volume.
    pub fn metadata(&mut self, node: &Node) -> Result<super::metadata::Metadata, FsError> {
        self.check_owner(node)?;
        let ino = node.number();
        if let Some(meta) = self.meta_lookup(ino) {
            return Ok(meta);
        }
        let meta = read_inode(&mut self.device, &self.superblock, ino)?.metadata()?;
        self.meta_store(ino, meta);
        Ok(meta)
    }
    pub(super) fn statfs(&self, node: &Node) -> Result<super::metadata::StatFs, FsError> {
        self.check_owner(node)?;
        let sb = &self.superblock;
        let (free_blocks, free_inodes) = sb.free_counts()?;
        let id =
            super::metadata::anonymous_device(self.identity as u64).ok_or(FsError::Overflow)?;
        Ok(super::metadata::StatFs {
            magic: u64::from(sb.magic()),
            block_size: sb.block_size(),
            // The reader exposes raw superblock geometry, including metadata.
            blocks: sb.blocks_count(),
            free_blocks,
            // This volume cannot allocate blocks even when the image has
            // free sectors. Preserve its free count and advertise read-only.
            available_blocks: 0,
            inodes: u64::from(sb.inodes_count()),
            free_inodes: u64::from(free_inodes),
            id,
            name_max: 255,
            read_only: true,
        })
    }

    /// Open the volume of a device.
    ///
    /// The superblock of the device is read and checked here. A device whose
    /// superblock is not the one of a file system of ext4 that this reader
    /// accepts is refused.
    ///
    /// The volume gets an identity of its own. The identity is a number that
    /// the kernel never hands out twice, so that a file of one volume is
    /// never read in another one.
    pub fn open(mut device: D) -> Result<Self, FsError> {
        let superblock = read_superblock(&mut device)?;
        let identity = VOLUME_IDENTITIES.take()?;
        #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
        let (dentry_cache, meta_cache) = {
            let mut dentries = Vec::new();
            if dentries.try_reserve_exact(DENTRY_CACHE_SLOTS).is_ok() {
                dentries.resize(DENTRY_CACHE_SLOTS, DentrySlot::EMPTY);
            }
            let mut metas = Vec::new();
            if metas.try_reserve_exact(META_CACHE_SLOTS).is_ok() {
                metas.resize(META_CACHE_SLOTS, None);
            }
            (dentries.into_boxed_slice(), metas.into_boxed_slice())
        };
        Ok(ReadOnlyVolume {
            identity,
            device,
            superblock,
            root_cache: None,
            #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
            dentry_cache,
            #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
            meta_cache,
        })
    }

    /// The identity of the volume.
    ///
    /// The identity does not change when the volume is moved.
    pub fn identity(&self) -> usize {
        self.identity
    }

    /// The superblock that was checked when the volume was opened.
    pub fn superblock(&self) -> &Superblock {
        &self.superblock
    }

    /// The device of the volume.
    pub fn device(&self) -> &D {
        &self.device
    }

    pub(super) fn partition_disk(&mut self) -> Option<&mut dyn super::partition::PartitionDisk> {
        self.device.partition_disk()
    }

    /// The node of the root directory of the volume.
    ///
    /// The root of the file system has to be a directory. A file system whose
    /// root is not a directory is broken, and the volume says so here and not
    /// only in a lookup of a path.
    pub fn root(&mut self) -> Result<Node, FsError> {
        if let Some(root) = self.root_cache {
            return Ok(root);
        }
        let node = self.read_node(ROOT_INODE)?;
        if !node.is_directory() {
            return Err(FsError::Corrupt("the root directory"));
        }
        self.root_cache = Some(node);
        Ok(node)
    }

    /// Read a directory of this volume, including its dot entries.
    ///
    /// The node must belong to this volume; a foreign node is refused before
    /// any device access. The inode is re-read and must still be a directory.
    /// The returned names are owned raw bytes. Existing directory format,
    /// size, allocation and I/O errors propagate without a partial listing.
    pub fn read_dir(&mut self, node: &Node) -> Result<Vec<DirEntry>, FsError> {
        self.check_owner(node)?;
        self.entries_of(node)
    }

    /// The layout of the extents of a file.
    ///
    /// The layout is the one of the inode that the volume reads from the
    /// device that it owns, so that the number of the blocks of a file comes
    /// from the disk and not from a caller. A file of another volume is
    /// refused before the device is read.
    pub fn extent_layout(&mut self, node: &Node) -> Result<ExtentLayout, FsError> {
        self.check_owner(node)?;
        let inode = read_inode(&mut self.device, &self.superblock, node.number())?;
        extent_layout(&mut self.device, &self.superblock, &inode)
    }

    /// Find the file that a path names.
    ///
    /// The path has to be absolute and its bytes are the bytes of the disk.
    /// Every component is looked up in the directory that the components
    /// before it name, so that a component that is not a directory is
    /// reported as such. A symbolic link is never followed: a path that
    /// names one is refused.
    ///
    /// Every component needs a directory before it, and that holds for the
    /// components `.` and `..` as well: the path `/file/.` names a component
    /// of a file, and it is refused instead of being read as the file
    /// itself.
    pub fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError> {
        let components = split_path(path)?;
        let mut current = self.root()?;
        for component in components {
            if !current.is_directory() {
                return Err(FsError::NotDirectory);
            }
            if component == NAME_DOT {
                // The directory itself: the current one stays.
                continue;
            }
            if component == NAME_DOT_DOT {
                current = self.parent(&current)?;
                continue;
            }
            current = self.find(&current, component)?;
            check_kind(&current)?;
        }
        // A path that ends with a slash names a directory.
        if ends_with_slash(path) && !current.is_directory() {
            return Err(FsError::NotDirectory);
        }
        Ok(current)
    }

    /// Read the bytes of a file at an offset into the buffer.
    ///
    /// The buffer is lent by the caller and the number of the bytes that were
    /// read is returned. The bytes of the buffer that lie behind the bytes
    /// that were read are not touched.
    ///
    /// A read at the end of the file and a read of an empty file return zero
    /// and leave the buffer alone. A file that is a directory is refused, and
    /// so is a file that is not a regular file.
    ///
    /// If the device fails in the middle of the read, the buffer holds the
    /// bytes that were read before the failure and the error is returned. The
    /// read is not a transaction: the caller has to discard the buffer when
    /// an error is returned.
    #[inline]
    fn read_inode_cached(&mut self, ino: u32) -> Result<Inode, FsError> {
        #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
        {
            let slot = (ino as usize) & (INODE_CACHE_SLOTS - 1);
            // SAFETY: sole hart in non-interruptible kernel mode; copied by value.
            if let Some(hit) = unsafe { (*KERNEL_EXT4_CACHE.inodes.get())[slot] }
                .filter(|e| e.owner == self.identity && e.ino == ino)
            {
                return Ok(hit.inode);
            }
            let inode = read_inode(&mut self.device, &self.superblock, ino)?;
            // SAFETY: sole hart in non-interruptible kernel mode; exclusive `&mut self`.
            unsafe {
                (*KERNEL_EXT4_CACHE.inodes.get())[slot] = Some(InodeSlot {
                    owner: self.identity,
                    ino,
                    inode,
                });
            }
            Ok(inode)
        }
        #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
        read_inode(&mut self.device, &self.superblock, ino)
    }

    pub fn read_at(&mut self, node: &Node, offset: u64, out: &mut [u8]) -> Result<usize, FsError> {
        // A file of another volume is refused before the device is read and
        // before the buffer of the caller is touched.
        self.check_owner(node)?;
        if out.len() > MAX_READ {
            return Err(FsError::RequestTooLarge);
        }
        // Immutable ext4 inode lookup (cached per volume identity on bare-metal).
        let inode = self.read_inode_cached(node.number())?;
        if inode.is_directory() {
            return Err(FsError::IsDirectory);
        }
        if inode.mode() & MODE_MASK != MODE_REGULAR {
            if inode.mode() & MODE_MASK == MODE_SYMBOLIC_LINK {
                return Err(FsError::Unsupported("a symbolic link"));
            }
            return Err(FsError::Unsupported(
                "a file that is neither a regular file nor a directory",
            ));
        }
        let size = inode.size();
        if offset >= size {
            // The end of the file: no byte is read and no byte is written.
            return Ok(0);
        }
        let available = size - offset;
        let length = core::cmp::min(out.len() as u64, available) as usize;
        if length == 0 {
            return Ok(0);
        }
        let end = offset.checked_add(length as u64).ok_or(FsError::Overflow)?;
        let first = offset / BLOCK_SIZE as u64;
        let last = (end - 1) / BLOCK_SIZE as u64;
        let count = last - first + 1;
        if count == 1 {
            let physical = locate_single_file_block(
                &inode,
                self.superblock.blocks_count(),
                self.device.block_count(),
                first,
            )?;
            let inside = (offset % BLOCK_SIZE as u64) as usize;
            if inside == 0 && length == BLOCK_SIZE {
                if let Some(physical) = physical {
                    let block_out: &mut [u8; BLOCK_SIZE] = (&mut out[..BLOCK_SIZE])
                        .try_into()
                        .expect("exact block slice");
                    self.device.read_block(physical, block_out)?;
                } else {
                    // SAFETY: `out[..BLOCK_SIZE]` is valid writable slice of length `BLOCK_SIZE`.
                    unsafe {
                        crate::mm::phys::fast_zero_bytes(out.as_mut_ptr(), BLOCK_SIZE);
                    }
                }
            } else {
                let mut buffer = [0u8; BLOCK_SIZE];
                if let Some(physical) = physical {
                    self.device.read_block(physical, &mut buffer)?;
                }
                crate::mm::phys::fast_copy_slice(
                    &mut out[..length],
                    &buffer[inside..inside + length],
                );
            }
            return Ok(length);
        }
        let blocks = locate_file_blocks(
            &inode,
            self.superblock.blocks_count(),
            self.device.block_count(),
            first,
            count,
        )?;
        let mut done = 0usize;
        while done < length {
            let position = offset.checked_add(done as u64).ok_or(FsError::Overflow)?;
            let logical = position / BLOCK_SIZE as u64;
            let inside = (position % BLOCK_SIZE as u64) as usize;
            let physical = blocks[(logical - first) as usize];
            let take = core::cmp::min(BLOCK_SIZE - inside, length - done);
            if inside == 0 && take == BLOCK_SIZE {
                if let Some(physical) = physical {
                    let block_out: &mut [u8; BLOCK_SIZE] = (&mut out[done..done + BLOCK_SIZE])
                        .try_into()
                        .expect("exact block slice");
                    self.device.read_block(physical, block_out)?;
                } else {
                    // SAFETY: `out[done..done + BLOCK_SIZE]` is valid writable memory.
                    unsafe {
                        crate::mm::phys::fast_zero_bytes(out[done..].as_mut_ptr(), BLOCK_SIZE);
                    }
                }
            } else {
                let mut buffer = [0u8; BLOCK_SIZE];
                if let Some(physical) = physical {
                    self.device.read_block(physical, &mut buffer)?;
                }
                crate::mm::phys::fast_copy_slice(
                    &mut out[done..done + take],
                    &buffer[inside..inside + take],
                );
            }
            done += take;
        }
        Ok(length)
    }

    /// Read the inode of a number and return the file that it names.
    fn read_node(&mut self, number: u32) -> Result<Node, FsError> {
        let inode = read_inode(&mut self.device, &self.superblock, number)?;
        Ok(node_of(self.identity, &inode))
    }

    /// Refuse a file that another volume read.
    ///
    /// The check happens before the device is read, so that a file of another
    /// volume never reaches the disk.
    fn check_owner(&self, node: &Node) -> Result<(), FsError> {
        if node.owner != self.identity {
            return Err(FsError::ForeignNode);
        }
        Ok(())
    }

    /// The entries of the directory that a node names.
    fn entries_of(&mut self, node: &Node) -> Result<Vec<DirEntry>, FsError> {
        let inode = read_inode(&mut self.device, &self.superblock, node.number())?;
        if !inode.is_directory() {
            return Err(FsError::NotDirectory);
        }
        read_directory(&mut self.device, &self.superblock, &inode)
    }

    /// Find the file of a directory that a name names.
    fn find(&mut self, directory: &Node, name: &[u8]) -> Result<Node, FsError> {
        self.check_owner(directory)?;
        let dir_ino = directory.number();
        let cacheable = name.len() <= DENTRY_MAX_NAME;
        let slot = if cacheable {
            let idx = dentry_slot_index(dir_ino, name);
            if let Some(hit) = self.dentry_lookup(idx, dir_ino, name) {
                return hit;
            }
            idx
        } else {
            0
        };
        let dir = read_inode(&mut self.device, &self.superblock, dir_ino)?;
        match lookup_directory_entry(&mut self.device, &self.superblock, &dir, name) {
            Ok(found) => {
                let node = self.read_node(found)?;
                if cacheable {
                    self.dentry_store(slot, dir_ino, name, Some(node));
                }
                Ok(node)
            }
            Err(FsError::NotFound) => {
                if cacheable {
                    self.dentry_store(slot, dir_ino, name, None);
                }
                Err(FsError::NotFound)
            }
            Err(err) => Err(err),
        }
    }

    /// The parent of a directory.
    ///
    /// The parent is the file that the entry `..` of the directory names, so
    /// that the parent of the root directory is the root directory itself.
    /// The parent of a directory has to be a directory: a directory whose
    /// entry `..` names something else is broken.
    fn parent(&mut self, node: &Node) -> Result<Node, FsError> {
        if node.number() == ROOT_INODE {
            return Ok(*node);
        }
        if !node.is_directory() {
            return Err(FsError::NotDirectory);
        }
        let parent = self.find(node, NAME_DOT_DOT).map_err(|error| {
            if error == FsError::NotFound {
                FsError::Corrupt("a directory without its parent")
            } else {
                error
            }
        })?;
        if !parent.is_directory() {
            return Err(FsError::Corrupt("the parent of a directory"));
        }
        Ok(parent)
    }
}

/// The file that an inode names.
fn node_of(owner: usize, inode: &Inode) -> Node {
    Node {
        owner,
        number: inode.number(),
        mode: inode.mode(),
        size: inode.size(),
    }
}

/// Refuse a file that this reader does not read.
fn check_kind(node: &Node) -> Result<(), FsError> {
    if node.is_directory() || node.is_regular() {
        return Ok(());
    }
    if node.is_symbolic_link() {
        return Err(FsError::Unsupported("a symbolic link"));
    }
    Err(FsError::Unsupported(
        "a file that is neither a regular file nor a directory",
    ))
}

/// Whether a path ends with the separator of the directories.
fn ends_with_slash(path: &[u8]) -> bool {
    path.len() > 1 && path[path.len() - 1] == b'/'
}

/// The components of a path.
///
/// The path has to be absolute, has to fit into the bound of the reader and
/// must not hold a zero byte. A separator that follows another separator
/// names no component and is skipped, so that `//a` names the same file as
/// `/a`.
pub(crate) fn split_path(path: &[u8]) -> Result<Vec<&[u8]>, FsError> {
    if path.is_empty() {
        return Err(FsError::InvalidPath("an empty path"));
    }
    if path.len() > MAX_PATH {
        return Err(FsError::InvalidPath("a path that is too long"));
    }
    if path[0] != b'/' {
        return Err(FsError::InvalidPath("a path that is not absolute"));
    }
    if path.contains(&0) {
        return Err(FsError::InvalidPath("a path with a zero byte"));
    }
    let mut components = Vec::new();
    for part in path.split(|byte| *byte == b'/') {
        if part.is_empty() {
            continue;
        }
        if part.len() > MAX_NAME {
            return Err(FsError::InvalidPath("a name that is too long"));
        }
        components.try_reserve(1).map_err(|_| FsError::NoMemory)?;
        components.push(part);
        if components.len() > MAX_COMPONENTS {
            return Err(FsError::InvalidPath("a path with too many components"));
        }
    }
    Ok(components)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn directory_bindings_preserve_logical_parents_types_and_real_nodes() {
        use crate::fs::namespace::{Binding, ReadOnlyNamespace};
        let mut volume = volume(image());
        let source = volume.lookup(b"/sub").unwrap();
        let data = volume.lookup(b"/data.bin").unwrap();
        let root = volume.root().unwrap();
        let bindings = [
            Binding {
                at: b"/alias",
                source: b"/sub",
                file: false,
                optional: false,
            },
            Binding {
                at: b"/sub/nested",
                source: b"/sub",
                file: false,
                optional: false,
            },
            Binding {
                at: b"/absent",
                source: b"/missing",
                file: false,
                optional: true,
            },
        ];
        let mut ns = ReadOnlyNamespace::new(&mut volume, &bindings).unwrap();
        assert_eq!(ns.lookup(b"/alias/child").unwrap(), data);
        assert_eq!(ns.lookup(b"/alias/../data.bin").unwrap(), data);
        assert_eq!(ns.lookup(b"/sub/nested/..").unwrap(), source);
        assert_eq!(ns.lookup(b"/alias/..").unwrap(), root);
        assert_eq!(ns.lookup(b"/alias/child/.."), Err(FsError::NotDirectory));
        assert_eq!(ns.lookup(b"/absent"), Err(FsError::NotFound));
        let entries = ns.read_dir(&root, b"/").unwrap();
        assert!(entries
            .iter()
            .any(|e| e.name() == b"alias" && e.inode() == source.number() && e.file_type() == 2));
        assert!(!entries.iter().any(|e| e.name() == b"absent"));
    }

    #[test]
    fn regular_file_bindings_keep_inode_identity_without_opening_subpaths() {
        use crate::fs::namespace::{Binding, ReadOnlyNamespace};
        let mut volume = volume(image());
        let root = volume.root().unwrap();
        let backing = volume.lookup(b"/data.bin").unwrap();
        let bindings = [Binding {
            at: b"/loader",
            source: b"/data.bin",
            optional: true,
            file: true,
        }];
        let mut ns = ReadOnlyNamespace::new(&mut volume, &bindings).unwrap();
        assert_eq!(ns.lookup(b"/loader").unwrap(), backing);
        assert_eq!(ns.lookup(b"/loader/child"), Err(FsError::NotDirectory));
        assert!(ns.read_dir(&root, b"/").unwrap().iter().any(|e| {
            e.name() == b"loader" && e.inode() == backing.number() && e.file_type() == 1
        }));
    }

    #[test]
    fn optional_bindings_only_ignore_missing_sources_not_wrong_types() {
        use crate::fs::namespace::{Binding, ReadOnlyNamespace};
        let mut volume = volume(image());
        assert!(matches!(
            ReadOnlyNamespace::new(
                &mut volume,
                &[Binding {
                    at: b"/alias",
                    source: b"/data.bin",
                    file: false,
                    optional: true
                }]
            ),
            Err(FsError::NotDirectory)
        ));
        assert!(matches!(
            ReadOnlyNamespace::new(
                &mut volume,
                &[Binding {
                    at: b"/alias",
                    source: b"/missing",
                    file: false,
                    optional: false
                }]
            ),
            Err(FsError::NotFound)
        ));
    }

    /// The number of the blocks of the image of the tests.
    const BLOCKS: u64 = 64;
    /// The block of the superblock.
    const SB_BLOCK: u64 = 0;
    /// The block of the descriptor of the first group.
    const GD_BLOCK: u64 = 1;
    /// The block of the table of the inodes of the first group.
    const ITABLE_BLOCK: u64 = 8;
    /// The block of the data of the root directory.
    const ROOT_BLOCK: u64 = 16;
    /// The block of the data of the directory `sub`.
    const SUB_BLOCK: u64 = 17;
    /// The first block of the data of the file `data.bin`.
    const DATA_BLOCK: u64 = 20;
    /// The block of the data of the file `data.bin` that holds its tail.
    const DATA_TAIL_BLOCK: u64 = 22;

    /// The inode of the root directory.
    const ROOT: u32 = 2;
    /// The inode of the directory `sub`.
    const SUB: u32 = 3;
    /// The inode of the file `data.bin`.
    const DATA: u32 = 4;
    /// The inode of the file `empty.bin`.
    const EMPTY: u32 = 5;
    /// The inode of the symbolic link `link`.
    const LINK: u32 = 6;

    /// The size of the file `data.bin`: three blocks and a part of the last.
    const DATA_SIZE: u64 = 8292;

    /// The features that the image of the tests declares: the types of the
    /// files (`0x2`) and the extents (`0x40`).
    const TEST_FEATURES: u32 = 0x0002 | 0x0040;

    /// A device that holds the bytes of an image in memory.
    struct MemoryDevice {
        data: Vec<u8>,
        /// The block whose read fails.
        failing: Option<u64>,
        /// The number of the blocks that were read.
        reads: usize,
    }

    impl MemoryDevice {
        fn new(data: Vec<u8>) -> MemoryDevice {
            MemoryDevice {
                data,
                failing: None,
                reads: 0,
            }
        }
    }

    impl BlockRead for MemoryDevice {
        fn block_count(&self) -> u64 {
            self.data.len() as u64 / BLOCK_SIZE as u64
        }

        fn read_block(&mut self, block: u64, out: &mut [u8; BLOCK_SIZE]) -> Result<(), FsError> {
            self.reads += 1;
            if block >= self.block_count() {
                return Err(FsError::OutsideDevice);
            }
            if self.failing == Some(block) {
                return Err(FsError::IoError);
            }
            let start = block as usize * BLOCK_SIZE;
            out.copy_from_slice(&self.data[start..start + BLOCK_SIZE]);
            Ok(())
        }
    }

    /// Put a value into the image.
    fn put(image: &mut [u8], block: u64, offset: usize, bytes: &[u8]) {
        let start = block as usize * BLOCK_SIZE + offset;
        image[start..start + bytes.len()].copy_from_slice(bytes);
    }

    /// Write one record of a directory into a block.
    fn write_entry(
        block: &mut [u8; BLOCK_SIZE],
        offset: usize,
        inode: u32,
        name: &[u8],
        file_type: u8,
        rec_len: usize,
    ) {
        block[offset..offset + 4].copy_from_slice(&inode.to_le_bytes());
        block[offset + 4..offset + 6].copy_from_slice(&(rec_len as u16).to_le_bytes());
        block[offset + 6] = name.len() as u8;
        block[offset + 7] = file_type;
        block[offset + 8..offset + 8 + name.len()].copy_from_slice(name);
    }

    /// The length of a record of a directory: the header and the name, rounded
    /// up to a multiple of four.
    fn record_len(name: &[u8]) -> usize {
        let length = 8 + name.len();
        (length + 3) / 4 * 4
    }

    /// Write an inode into the image.
    fn write_inode(
        image: &mut [u8],
        number: u32,
        mode: u16,
        size: u64,
        extents: &[(u32, u16, u64)],
    ) {
        let inode = (number - 1) as usize * 256;
        put(image, ITABLE_BLOCK, inode + 0x00, &mode.to_le_bytes());
        put(
            image,
            ITABLE_BLOCK,
            inode + 0x04,
            &(size as u32).to_le_bytes(),
        );
        put(
            image,
            ITABLE_BLOCK,
            inode + 0x6C,
            &((size >> 32) as u32).to_le_bytes(),
        );
        put(
            image,
            ITABLE_BLOCK,
            inode + 0x20,
            &0x0008_0000u32.to_le_bytes(),
        );
        put(image, ITABLE_BLOCK, inode + 0x28, &0xF30Au16.to_le_bytes());
        put(
            image,
            ITABLE_BLOCK,
            inode + 0x2A,
            &(extents.len() as u16).to_le_bytes(),
        );
        put(image, ITABLE_BLOCK, inode + 0x2C, &4u16.to_le_bytes());
        put(image, ITABLE_BLOCK, inode + 0x2E, &0u16.to_le_bytes());
        for (index, (logical, length, physical)) in extents.iter().enumerate() {
            let start = 0x34 + index * 12;
            put(image, ITABLE_BLOCK, inode + start, &logical.to_le_bytes());
            put(
                image,
                ITABLE_BLOCK,
                inode + start + 4,
                &length.to_le_bytes(),
            );
            put(
                image,
                ITABLE_BLOCK,
                inode + start + 8,
                &(*physical as u32).to_le_bytes(),
            );
        }
    }

    /// The bytes of the file `data.bin` of the image.
    fn data_bytes() -> Vec<u8> {
        let mut bytes = Vec::new();
        for index in 0..DATA_SIZE as usize {
            bytes.push(((index % 251) + ((index / 251) % 251) + 1) as u8);
        }
        bytes
    }

    /// Build an image of ext4 that holds a directory, a file and the other
    /// kinds of files that this reader refuses.
    fn image() -> Vec<u8> {
        let mut image = vec![0u8; BLOCKS as usize * BLOCK_SIZE];

        // The superblock.
        put(&mut image, SB_BLOCK, 1024 + 0x00, &16u32.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x04, &BLOCKS.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x14, &0u32.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x18, &2u32.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x20, &BLOCKS.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x28, &16u32.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x38, &0xEF53u16.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x3A, &1u16.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x4C, &1u32.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x58, &256u16.to_le_bytes());
        put(
            &mut image,
            SB_BLOCK,
            1024 + 0x60,
            &TEST_FEATURES.to_le_bytes(),
        );
        put(&mut image, SB_BLOCK, 1024 + 0xFE, &32u16.to_le_bytes());

        // The descriptor of the first group.
        put(
            &mut image,
            GD_BLOCK,
            0x08,
            &(ITABLE_BLOCK as u32).to_le_bytes(),
        );

        // The inodes.
        write_inode(
            &mut image,
            ROOT,
            0o040755,
            BLOCK_SIZE as u64,
            &[(0, 1, ROOT_BLOCK)],
        );
        write_inode(
            &mut image,
            SUB,
            0o040755,
            BLOCK_SIZE as u64,
            &[(0, 1, SUB_BLOCK)],
        );
        write_inode(
            &mut image,
            DATA,
            0o100644,
            DATA_SIZE,
            &[(0, 2, DATA_BLOCK), (2, 1, DATA_TAIL_BLOCK)],
        );
        write_inode(&mut image, EMPTY, 0o100644, 0, &[]);
        write_inode(&mut image, LINK, 0o120777, 4, &[]);

        // The root directory.
        let mut block = [0u8; BLOCK_SIZE];
        let mut offset = 0usize;
        for (inode, name, file_type) in [
            (ROOT, &b"."[..], 2u8),
            (ROOT, &b".."[..], 2),
            (SUB, b"sub", 2),
            (DATA, b"data.bin", 1),
            (EMPTY, b"empty.bin", 1),
            (LINK, b"link", 7),
        ] {
            write_entry(&mut block, offset, inode, name, file_type, record_len(name));
            offset += record_len(name);
        }
        write_entry(&mut block, offset, 0, b"", 0, BLOCK_SIZE - offset);
        put(&mut image, ROOT_BLOCK, 0, &block);

        // The directory `sub`.
        let mut block = [0u8; BLOCK_SIZE];
        let mut offset = 0usize;
        for (inode, name, file_type) in [
            (SUB, &b"."[..], 2u8),
            (ROOT, &b".."[..], 2),
            (DATA, b"child", 1),
        ] {
            write_entry(&mut block, offset, inode, name, file_type, record_len(name));
            offset += record_len(name);
        }
        write_entry(&mut block, offset, 0, b"", 0, BLOCK_SIZE - offset);
        put(&mut image, SUB_BLOCK, 0, &block);

        // The data of the file.
        let bytes = data_bytes();
        for (index, block_number) in [DATA_BLOCK, DATA_BLOCK + 1, DATA_TAIL_BLOCK]
            .iter()
            .enumerate()
        {
            let start = index * BLOCK_SIZE;
            let end = core::cmp::min(start + BLOCK_SIZE, bytes.len());
            put(&mut image, *block_number, 0, &bytes[start..end]);
        }
        image
    }

    /// An image that holds the same files as the image of the tests and other
    /// bytes in the data of the file.
    fn image_with_other_content() -> Vec<u8> {
        image()
    }

    /// Open the volume of an image.
    fn volume(image: Vec<u8>) -> ReadOnlyVolume<MemoryDevice> {
        ReadOnlyVolume::open(MemoryDevice::new(image)).expect("the volume is opened")
    }

    #[test]
    fn an_absolute_path_names_a_file() {
        let mut volume = volume(image());
        let node = volume.lookup(b"/data.bin").expect("the file is found");
        assert_eq!(node.number(), DATA);
        assert_eq!(node.size(), DATA_SIZE);
        assert!(node.is_regular());
    }

    #[test]
    fn a_path_in_a_directory_names_a_file() {
        let mut volume = volume(image());
        let node = volume.lookup(b"/sub/child").expect("the file is found");
        assert_eq!(node.number(), DATA);
    }

    #[test]
    fn the_root_of_the_volume_is_the_root_directory() {
        let mut volume = volume(image());
        let node = volume.lookup(b"/").expect("the root is found");
        assert_eq!(node.number(), ROOT);
        assert!(node.is_directory());
    }

    #[test]
    fn the_current_directory_is_the_directory_itself() {
        let mut volume = volume(image());
        assert_eq!(volume.lookup(b"/.").expect("the root").number(), ROOT);
        assert_eq!(volume.lookup(b"/sub/.").expect("the sub").number(), SUB);
    }

    #[test]
    fn the_parent_of_a_directory_is_the_directory_that_names_it() {
        let mut volume = volume(image());
        assert_eq!(
            volume.lookup(b"/sub/..").expect("the parent").number(),
            ROOT
        );
    }

    #[test]
    fn the_parent_of_the_root_is_the_root() {
        let mut volume = volume(image());
        assert_eq!(volume.lookup(b"/..").expect("the root").number(), ROOT);
    }

    #[test]
    fn a_separator_that_follows_a_separator_names_no_component() {
        let mut volume = volume(image());
        let node = volume.lookup(b"//sub///child").expect("the file is found");
        assert_eq!(node.number(), DATA);
    }

    #[test]
    fn a_path_that_ends_with_a_separator_names_a_directory() {
        let mut volume = volume(image());
        assert_eq!(volume.lookup(b"/sub/").expect("the sub").number(), SUB);
    }

    #[test]
    fn a_separator_at_the_end_of_a_file_is_refused() {
        let mut volume = volume(image());
        assert_eq!(volume.lookup(b"/data.bin/"), Err(FsError::NotDirectory));
    }

    #[test]
    fn a_path_that_is_not_absolute_is_refused() {
        let mut volume = volume(image());
        assert!(matches!(
            volume.lookup(b"sub"),
            Err(FsError::InvalidPath(_))
        ));
    }

    #[test]
    fn an_empty_path_is_refused() {
        let mut volume = volume(image());
        assert!(matches!(volume.lookup(b""), Err(FsError::InvalidPath(_))));
    }

    #[test]
    fn a_path_with_a_zero_byte_is_refused() {
        let mut volume = volume(image());
        assert!(matches!(
            volume.lookup(b"/da\0ta.bin"),
            Err(FsError::InvalidPath(_))
        ));
    }

    #[test]
    fn a_path_that_is_too_long_is_refused() {
        let mut volume = volume(image());
        let mut path = vec![b'/'; MAX_PATH + 1];
        path[1] = b'a';
        assert!(matches!(volume.lookup(&path), Err(FsError::InvalidPath(_))));
    }

    #[test]
    fn a_path_with_too_many_components_is_refused() {
        let mut volume = volume(image());
        let mut path = Vec::new();
        for _ in 0..=MAX_COMPONENTS {
            path.push(b'/');
            path.push(b'a');
        }
        assert!(matches!(volume.lookup(&path), Err(FsError::InvalidPath(_))));
    }

    #[test]
    fn a_name_that_is_too_long_is_refused() {
        let mut volume = volume(image());
        let mut path = vec![b'/'];
        path.extend(core::iter::repeat(b'a').take(MAX_NAME + 1));
        assert!(matches!(volume.lookup(&path), Err(FsError::InvalidPath(_))));
    }

    #[test]
    fn a_missing_file_is_refused() {
        let mut volume = volume(image());
        assert_eq!(volume.lookup(b"/missing"), Err(FsError::NotFound));
    }

    #[test]
    fn a_regular_file_as_a_directory_is_refused() {
        let mut volume = volume(image());
        assert_eq!(
            volume.lookup(b"/data.bin/child"),
            Err(FsError::NotDirectory)
        );
    }

    #[test]
    fn a_regular_file_as_the_parent_of_a_path_is_refused() {
        let mut volume = volume(image());
        assert_eq!(volume.lookup(b"/data.bin/.."), Err(FsError::NotDirectory));
    }

    #[test]
    fn a_symbolic_link_is_refused() {
        let mut volume = volume(image());
        assert_eq!(
            volume.lookup(b"/link"),
            Err(FsError::Unsupported("a symbolic link"))
        );
    }

    #[test]
    fn a_directory_is_not_read_as_a_file() {
        let mut volume = volume(image());
        let node = volume.lookup(b"/sub").expect("the sub");
        let mut buffer = [0u8; 64];
        assert_eq!(
            volume.read_at(&node, 0, &mut buffer),
            Err(FsError::IsDirectory)
        );
    }

    #[test]
    fn the_bytes_of_a_file_are_read_at_an_offset() {
        let mut volume = volume(image());
        let node = volume.lookup(b"/data.bin").expect("the file");
        let mut buffer = [0u8; 64];
        let read = volume
            .read_at(&node, 0, &mut buffer)
            .expect("the file is read");
        assert_eq!(read, 64);
        assert_eq!(&buffer[..read], &data_bytes()[..read]);
    }

    #[test]
    fn the_bytes_behind_the_read_are_not_touched() {
        let mut volume = volume(image());
        let node = volume.lookup(b"/data.bin").expect("the file");
        let mut buffer = [0xA5u8; 64];
        let read = volume
            .read_at(&node, 0, &mut buffer)
            .expect("the file is read");
        assert_eq!(read, 64);
        assert!(buffer[read..].iter().all(|byte| *byte == 0xA5));
    }

    #[test]
    fn a_read_at_the_end_of_a_file_reads_no_byte() {
        let mut volume = volume(image());
        let node = volume.lookup(b"/data.bin").expect("the file");
        let mut buffer = [0xA5u8; 64];
        assert_eq!(volume.read_at(&node, DATA_SIZE, &mut buffer), Ok(0));
        assert!(buffer.iter().all(|byte| *byte == 0xA5));
        assert_eq!(volume.read_at(&node, DATA_SIZE + 4096, &mut buffer), Ok(0));
    }

    #[test]
    fn a_read_ends_at_the_end_of_the_file() {
        let mut volume = volume(image());
        let node = volume.lookup(b"/data.bin").expect("the file");
        let mut buffer = [0u8; 64];
        let read = volume
            .read_at(&node, DATA_SIZE - 10, &mut buffer)
            .expect("the file is read");
        assert_eq!(read, 10);
        let bytes = data_bytes();
        assert_eq!(&buffer[..read], &bytes[(bytes.len() - 10)..]);
    }

    #[test]
    fn a_read_crosses_the_blocks_of_the_file() {
        let mut volume = volume(image());
        let node = volume.lookup(b"/data.bin").expect("the file");
        let mut buffer = [0u8; 16];
        let read = volume
            .read_at(&node, 4095, &mut buffer)
            .expect("the file is read");
        assert_eq!(read, 16);
        let bytes = data_bytes();
        assert_eq!(&buffer[..read], &bytes[4095..4111]);
    }

    #[test]
    fn a_read_crosses_the_extents_of_the_file() {
        let mut volume = volume(image());
        let node = volume.lookup(b"/data.bin").expect("the file");
        let mut buffer = [0u8; 16];
        let read = volume
            .read_at(&node, 8190, &mut buffer)
            .expect("the file is read");
        assert_eq!(read, 16);
        let bytes = data_bytes();
        assert_eq!(&buffer[..read], &bytes[8190..8206]);
    }

    #[test]
    fn an_empty_file_holds_no_byte() {
        let mut volume = volume(image());
        let node = volume.lookup(b"/empty.bin").expect("the file");
        assert_eq!(node.size(), 0);
        let mut buffer = [0xA5u8; 64];
        assert_eq!(volume.read_at(&node, 0, &mut buffer), Ok(0));
        assert!(buffer.iter().all(|byte| *byte == 0xA5));
    }

    #[test]
    fn a_read_that_is_bigger_than_the_bound_is_refused() {
        let mut volume = volume(image());
        let node = volume.lookup(b"/data.bin").expect("the file");
        let mut buffer = alloc::vec![0u8; MAX_READ + 1];
        assert_eq!(
            volume.read_at(&node, 0, &mut buffer),
            Err(FsError::RequestTooLarge)
        );
    }

    #[test]
    fn a_device_that_fails_is_reported() {
        let mut device = MemoryDevice::new(image());
        device.failing = Some(DATA_BLOCK);
        let mut volume = ReadOnlyVolume::open(device).expect("the volume is opened");
        let node = volume.lookup(b"/data.bin").expect("the file");
        let mut buffer = [0u8; 64];
        assert_eq!(volume.read_at(&node, 0, &mut buffer), Err(FsError::IoError));
    }

    #[test]
    fn a_regular_file_as_a_directory_with_a_dot_is_refused() {
        let mut volume = volume(image());
        assert_eq!(volume.lookup(b"/data.bin/."), Err(FsError::NotDirectory));
        assert_eq!(volume.lookup(b"/data.bin/./.."), Err(FsError::NotDirectory));
    }

    #[test]
    fn a_root_that_is_not_a_directory_is_refused() {
        let mut image = image();
        // The inode of the root is a regular file.
        write_inode(
            &mut image,
            ROOT,
            0o100644,
            BLOCK_SIZE as u64,
            &[(0, 1, ROOT_BLOCK)],
        );
        let mut volume = volume(image);
        assert!(matches!(volume.root(), Err(FsError::Corrupt(_))));
        assert!(matches!(volume.lookup(b"/"), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_file_of_another_volume_is_refused() {
        let mut first = volume(image());
        // The second volume holds the same numbers of the inodes and other
        // bytes, so that a node of the first volume would read the wrong
        // bytes if it were not refused.
        let mut other = image_with_other_content();
        put(&mut other, DATA_BLOCK, 0, &[0x5Au8; BLOCK_SIZE]);
        let mut second = volume(other);
        assert_ne!(first.identity(), second.identity());

        let node = first.lookup(b"/data.bin").expect("the file");
        let mut buffer = [0xA5u8; 64];
        let before = second.device().reads;
        assert_eq!(
            second.read_at(&node, 0, &mut buffer),
            Err(FsError::ForeignNode)
        );
        // The device of the second volume was not read at all and the buffer
        // of the caller was not touched.
        assert_eq!(second.device().reads, before);
        assert!(buffer.iter().all(|byte| *byte == 0xA5));
        assert_eq!(second.extent_layout(&node), Err(FsError::ForeignNode));
        assert_eq!(second.device().reads, before);
        // The volume that read the file still reads it.
        assert_eq!(
            first
                .read_at(&node, 0, &mut buffer)
                .expect("the file is read"),
            64
        );
    }

    #[test]
    fn the_identity_of_a_volume_survives_its_move() {
        let volume = volume(image());
        let identity = volume.identity();
        let moved = volume;
        assert_eq!(moved.identity(), identity);
    }

    #[test]
    fn the_identities_of_the_volumes_are_never_used_twice() {
        let counter = IdentityCounter::new(2);
        assert_eq!(counter.take(), Ok(1));
        assert_eq!(counter.take(), Err(FsError::Exhausted));
        // The counter does not wrap around and does not hand out the first
        // identity a second time.
        assert_eq!(counter.take(), Err(FsError::Exhausted));
    }

    #[test]
    fn a_device_that_fails_in_the_middle_of_a_read_is_reported() {
        let mut device = MemoryDevice::new(image());
        // The second block of the data of the file fails.
        device.failing = Some(DATA_BLOCK + 1);
        let mut volume = ReadOnlyVolume::open(device).expect("the volume is opened");
        let node = volume.lookup(b"/data.bin").expect("the file");
        let mut buffer = [0u8; 2 * BLOCK_SIZE];
        assert_eq!(volume.read_at(&node, 0, &mut buffer), Err(FsError::IoError));
        // The bytes that were read before the failure are in the buffer of
        // the caller, and the bytes behind them are untouched. The error is
        // never a success.
        let bytes = data_bytes();
        assert_eq!(&buffer[..BLOCK_SIZE], &bytes[..BLOCK_SIZE]);
        assert!(buffer[BLOCK_SIZE..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn the_superblock_of_the_volume_is_the_one_of_the_disk() {
        let volume = volume(image());
        assert_eq!(volume.superblock().magic(), 0xEF53);
        assert_eq!(volume.superblock().blocks_count(), BLOCKS);
    }

    #[test]
    fn public_directory_listing_requires_a_local_directory() {
        let mut first = volume(image());
        let root = first.root().unwrap();
        let entries = first.read_dir(&root).unwrap();
        assert!(entries.iter().any(|entry| entry.name() == b"data.bin"));
        let file = first.lookup(b"/data.bin").unwrap();
        assert_eq!(first.read_dir(&file), Err(FsError::NotDirectory));
        let mut second = volume(image());
        let before = second.device().reads;
        assert_eq!(second.read_dir(&root), Err(FsError::ForeignNode));
        assert_eq!(second.device().reads, before);
    }

    #[test]
    fn boot_discovery_uses_magic_and_paths_without_test_names() {
        let mut image = image();
        put(&mut image, DATA_BLOCK, 0, b"\x7fELF");
        let mut volume = volume(image);
        let discovery = crate::boot_programs::discover(&mut volume).unwrap();
        assert_eq!(
            discovery.programs,
            [b"/data.bin".to_vec(), b"/sub/child".to_vec()]
        );
        assert_eq!(discovery.directories, 2);
        assert_eq!(discovery.non_elf, 1); // Empty file is not a program.
        assert_eq!(discovery.refused, 1); // Symlink is not followed.
        assert!(!discovery.limited);
    }

    #[test]
    fn boot_discovery_keeps_io_refusals_and_never_invents_programs() {
        let mut device = MemoryDevice::new(image());
        device.failing = Some(DATA_BLOCK);
        let mut volume = ReadOnlyVolume::open(device).unwrap();
        let discovery = crate::boot_programs::discover(&mut volume).unwrap();
        assert!(discovery.programs.is_empty());
        assert_eq!(discovery.refused, 3); // Two file paths and one symlink.
        assert_eq!(discovery.first_error.as_ref().unwrap().1, FsError::IoError);
        assert_eq!(discovery.directories, 2);
    }

    #[test]
    fn boot_discovery_does_not_revisit_a_directory_alias() {
        let mut image = image();
        // Make the normal subdirectory name point to root, without changing
        // the valid root directory record chain. Inode identity bounds visits.
        let sub_offset = record_len(b".") + record_len(b"..");
        put(&mut image, ROOT_BLOCK, sub_offset, &ROOT.to_le_bytes());
        let mut volume = volume(image);
        let discovery = crate::boot_programs::discover(&mut volume).unwrap();
        assert_eq!(discovery.directories, 1);
        assert!(!discovery.limited);
    }

    #[test]
    fn boot_discovery_reports_the_program_budget_instead_of_full_coverage() {
        let mut image = image();
        put(&mut image, DATA_BLOCK, 0, b"\x7fELF");
        let mut directory = [0u8; BLOCK_SIZE];
        let mut offset = 0;
        for index in 0..=crate::boot_programs::MAX_PROGRAMS {
            let name = alloc::format!("file{index}");
            let length = record_len(name.as_bytes());
            write_entry(&mut directory, offset, DATA, name.as_bytes(), 1, length);
            offset += length;
        }
        write_entry(&mut directory, offset, 0, b"", 0, BLOCK_SIZE - offset);
        put(&mut image, ROOT_BLOCK, 0, &directory);
        let mut volume = volume(image);
        let discovery = crate::boot_programs::discover(&mut volume).unwrap();
        assert_eq!(discovery.programs.len(), crate::boot_programs::MAX_PROGRAMS);
        assert!(discovery.limited);
    }

    #[test]
    fn sparse_file_interior_holes_and_eof_preserve_real_bytes() {
        let mut image = image();
        write_inode(
            &mut image,
            DATA,
            0o100644,
            DATA_SIZE,
            &[(0, 1, DATA_BLOCK), (2, 1, DATA_TAIL_BLOCK)],
        );
        let mut volume = volume(image);
        let node = volume.lookup(b"/data.bin").unwrap();
        let mut output = vec![0xA5; DATA_SIZE as usize + 17];
        assert_eq!(
            volume.read_at(&node, 0, &mut output).unwrap(),
            DATA_SIZE as usize
        );
        let original = data_bytes();
        assert_eq!(&output[..BLOCK_SIZE], &original[..BLOCK_SIZE]);
        assert!(output[BLOCK_SIZE..2 * BLOCK_SIZE].iter().all(|b| *b == 0));
        assert_eq!(
            &output[2 * BLOCK_SIZE..DATA_SIZE as usize],
            &original[2 * BLOCK_SIZE..]
        );
        assert!(output[DATA_SIZE as usize..].iter().all(|b| *b == 0xA5));
    }

    #[test]
    fn sparse_leading_and_trailing_holes_work_for_unaligned_ranges() {
        let mut image = image();
        write_inode(
            &mut image,
            DATA,
            0o100644,
            DATA_SIZE,
            &[(1, 1, DATA_BLOCK + 1)],
        );
        let mut volume = volume(image);
        let node = volume.lookup(b"/data.bin").unwrap();
        let original = data_bytes();
        let mut output = [0xA5; 3];
        assert_eq!(
            volume
                .read_at(&node, BLOCK_SIZE as u64 - 1, &mut output)
                .unwrap(),
            3
        );
        assert_eq!(output, [0, original[BLOCK_SIZE], original[BLOCK_SIZE + 1]]);
        assert_eq!(
            volume
                .read_at(&node, 2 * BLOCK_SIZE as u64 - 1, &mut output)
                .unwrap(),
            3
        );
        assert_eq!(output, [original[2 * BLOCK_SIZE - 1], 0, 0]);
    }

    #[test]
    fn an_all_hole_large_file_does_not_read_physical_data_or_allocate_its_size() {
        let size = 1u64 << 30;
        let mut image = image();
        write_inode(&mut image, DATA, 0o100644, size, &[]);
        let mut device = MemoryDevice::new(image);
        device.failing = Some(DATA_BLOCK);
        let mut volume = ReadOnlyVolume::open(device).unwrap();
        let node = volume.lookup(b"/data.bin").unwrap();
        let mut maximum = vec![0xA5; MAX_READ];
        assert_eq!(
            volume
                .read_at(&node, BLOCK_SIZE as u64 - 1, &mut maximum)
                .unwrap(),
            MAX_READ
        );
        assert!(maximum.iter().all(|b| *b == 0));
        let mut tail = [0xA5; 19];
        assert_eq!(volume.read_at(&node, size - 2, &mut tail).unwrap(), 2);
        assert_eq!(&tail[..2], &[0, 0]);
        assert!(tail[2..].iter().all(|b| *b == 0xA5));
    }

    #[test]
    fn corrupt_sparse_metadata_is_not_replaced_by_zeroes() {
        let layouts: [&[(u32, u16, u64)]; 6] = [
            &[(0, 2, DATA_BLOCK), (1, 1, DATA_TAIL_BLOCK)],
            &[(2, 1, DATA_TAIL_BLOCK), (0, 1, DATA_BLOCK)],
            &[(0, 1, 0)],
            &[(u32::MAX, 2, DATA_BLOCK)],
            &[(u32::MAX, 1, DATA_BLOCK)],
            &[(0, 1, BLOCKS as u64)],
        ];
        for layout in layouts {
            let mut image = image();
            write_inode(&mut image, DATA, 0o100644, DATA_SIZE, layout);
            let mut volume = volume(image);
            let node = volume.lookup(b"/data.bin").unwrap();
            let mut output = [0xA5; 32];
            assert!(volume.read_at(&node, 0, &mut output).is_err());
            assert_eq!(output, [0xA5; 32]);
        }
    }

    #[test]
    fn unwritten_and_deep_extents_still_fail_before_output() {
        for deep in [false, true] {
            let mut image = image();
            if deep {
                let inode = (DATA - 1) as usize * 256;
                put(&mut image, ITABLE_BLOCK, inode + 0x2E, &1u16.to_le_bytes());
            } else {
                write_inode(
                    &mut image,
                    DATA,
                    0o100644,
                    DATA_SIZE,
                    &[(0, 0x8001, DATA_BLOCK)],
                );
            }
            let mut volume = volume(image);
            let node = volume.lookup(b"/data.bin").unwrap();
            let mut output = [0xA5; 32];
            assert!(matches!(
                volume.read_at(&node, 0, &mut output),
                Err(FsError::Unsupported(_))
            ));
            assert_eq!(output, [0xA5; 32]);
        }
    }

    #[test]
    fn directory_holes_remain_errors_for_layout_and_listing() {
        let mut image = image();
        write_inode(
            &mut image,
            ROOT,
            0o040755,
            BLOCK_SIZE as u64,
            &[(1, 1, ROOT_BLOCK)],
        );
        let mut volume = volume(image);
        let node = volume.root().unwrap();
        assert!(matches!(
            volume.extent_layout(&node),
            Err(FsError::Unsupported(_))
        ));
        assert!(matches!(
            volume.read_dir(&node),
            Err(FsError::Unsupported(_))
        ));
    }

    #[test]
    fn boot_directory_selection_does_not_walk_outside_the_chosen_group() {
        let mut image = image();
        put(&mut image, DATA_BLOCK, 0, b"\x7fELF");
        let mut volume = volume(image);
        let root = crate::boot_programs::discover_directory(&mut volume, b"/").unwrap();
        assert_eq!(root.programs, [b"/data.bin".to_vec()]);
        assert_eq!(root.skipped_directories, 1);
        assert!(!root.limited);
        let sub = crate::boot_programs::discover_directory(&mut volume, b"/sub").unwrap();
        assert_eq!(sub.programs, [b"/sub/child".to_vec()]);
        assert!(matches!(
            crate::boot_programs::discover_directory(&mut volume, b"/data.bin"),
            Err(FsError::NotDirectory)
        ));
        assert!(matches!(
            crate::boot_programs::discover_directory(&mut volume, b"/missing"),
            Err(FsError::NotFound)
        ));
    }
}
