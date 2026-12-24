//! A bounded reader of the format of ext4.
//!
//! The module reads the format of a file system of ext4. It reads only: it
//! has no interface to write, to flush and to repair anything. Every value of
//! the disk is read byte by byte in the order of the little endian, so that
//! the bytes of the disk are never taken for a structure of the host, and
//! every offset and every length is computed with checked arithmetic. A
//! broken disk produces an error and never a panic.
//!
//! The scope is narrow on purpose:
//!
//!   * the file system fills a whole device: there is no partition table and
//!     no partition to scan;
//!   * the size of a block is 4096 bytes;
//!   * the file system is clean: a file system that asks for a recovery is
//!     refused instead of being read as if it were consistent;
//!   * only the features that this stage needs and that were checked are
//!     accepted; every other feature is refused;
//!   * a directory is read from the extents of its inode: an inode with a
//!     block map, an index of the extents, an uninitialized extent or a hole
//!     is refused instead of being read as ordinary data.
//!   * regular files may have logical holes: these are zero-filled only
//!     after validating the complete inline extent list and request range.
//!
//! The checksums of the metadata are not verified. A file system with the
//! feature `metadata_csum` is read, but nothing in this module proves that
//! the metadata of the disk is intact.
//!
//! # The sources of the format
//!
//! The image of the competition holds no header of the format of ext4: the
//! header `/usr/include/linux/ext4.h` of the image holds the calls of the
//! ioctl of the file system and not the structures of the disk, and the
//! headers of `e2fsprogs` are not installed. The definitions that this
//! module follows are therefore taken from the local copy of the format that
//! the project already has:
//!
//!   * `../ax-pci/vendor/rsext4/src/superblock.rs` (the crate `rsext4`
//!     0.1.0-pre.0, the commit
//!     `4723849db438d33204d47a18e15436465f2eb8f8`), the blocks
//!     `EXT4_FEATURE_COMPAT_*` at the lines 408 to 421,
//!     `EXT4_FEATURE_INCOMPAT_*` at the lines 424 to 438 and
//!     `EXT4_FEATURE_RO_COMPAT_*` at the lines 443 to 458. The same files
//!     are copied into the temporary directory of the experiment of the
//!     candidate, `tests-artifacts/fs-candidate/vendor/rsext4`. The library
//!     is not part of the vendor of the project and the kernel does not
//!     depend on it. Only the definitions that this module uses are taken
//!     from there, and the numbers of the bits are the ones of the table of
//!     the documentation of the file system of the kernel of Linux;
//!   * `vendor/rsext4/src/entries.rs`, the structures `Ext4DirEntry` (the
//!     lines 14 to 21) and `Ext4DirEntryTail` (the lines 85 to 90), for the
//!     layout of a record of a directory and for the length of the record of
//!     the checksums;
//!   * `vendor/rsext4/src/extents_tree.rs`, the lines 19 to 24 and 103 to
//!     121, for the fields of the header of the extents.
//!
//! The values of the superblock were checked against the tool of the image
//! itself: the script that runs the probe prints the raw bytes of the
//! superblock and compares the values that the kernel parsed with the values
//! that `dumpe2fs` reports for the same image.
//!
//! The bits of the features were checked by removing one feature at a time
//! and by reading the words of the superblock of the file system that the
//! tool of the image wrote. That measurement covered the bits of the
//! features `filetype`, `64bit`, `flex_bg` and of the checksums of the
//! metadata. The bit of the feature `extents` was not measured that way,
//! because the tool refuses to remove that feature; its number comes from the
//! definitions that were checked. Every other bit of the features is
//! refused by this module, so that a bit that was never measured is never
//! read.

use super::metadata::{Metadata, Timestamp};
use alloc::vec::Vec;

/// The size of a block of the file system.
pub const BLOCK_SIZE: usize = 4096;

/// The number of the sectors of a block.
///
/// The driver of the platform reads one sector at a time, so a block of the
/// file system is eight sectors of it.
pub const SECTORS_PER_BLOCK: u64 = 8;

/// The offset of the superblock inside of the first block of the device.
const SUPERBLOCK_OFFSET: usize = 1024;

/// The size of the superblock.
const SUPERBLOCK_SIZE: usize = 1024;

/// The magic value of the superblock of ext4.
const SUPER_MAGIC: u16 = 0xEF53;

/// The state of a file system that was closed properly.
const STATE_VALID: u16 = 0x0001;

/// The state of a file system that has to be recovered.
const STATE_ERROR: u16 = 0x0002;

// The features that this reader accepts.
//
// The numbers are the ones of the block `EXT4_FEATURE_INCOMPAT_*` of
// `vendor/rsext4/src/superblock.rs` and of the table of the documentation of
// the file system of the kernel of Linux.
//
// Only the four features that this stage needs and that were checked are
// accepted. Every other bit of the word is refused, including the bits of
// the features that were not measured: the reader does not know what they
// change, so it does not read a file system that has them.
//
// The feature `has_journal` is a bit of the compatible features and not a
// bit of the incompatible ones: a file system with a journal is a file
// system of this stage, and the reader never touches the journal.
const INCOMPAT_FILETYPE: u32 = 0x0002;
const INCOMPAT_RECOVER: u32 = 0x0004;
const INCOMPAT_EXTENTS: u32 = 0x0040;
const INCOMPAT_64BIT: u32 = 0x0080;
const INCOMPAT_FLEX_BG: u32 = 0x0200;

/// The incompatible features that this reader accepts.
const ACCEPTED_INCOMPAT: u32 =
    INCOMPAT_FILETYPE | INCOMPAT_EXTENTS | INCOMPAT_64BIT | INCOMPAT_FLEX_BG;

/// The read only feature of the checksums of the metadata.
///
/// The feature is accepted, but the checksums are not verified.
const RO_COMPAT_METADATA_CSUM: u32 = 0x0400;

/// The flag of an inode that uses extents.
const FLAGS_EXTENTS: u32 = 0x0008_0000;

/// The flag of an inode that uses the index of the hash tree of a directory.
///
/// The flag marks the index of the hash tree of a directory. It is a
/// different thing than the depth of the tree of the extents, and it may be
/// set together with the flag of the extents.
const FLAGS_INDEX: u32 = 0x0000_1000;

/// The magic value of the header of the extents.
const EXTENT_MAGIC: u16 = 0xF30A;

/// The number of the extents that fit into the block of an inode.
const EXTENT_MAX: u16 = 4;

/// The length of the header of the extents.
const EXTENT_HEADER_LEN: usize = 12;

/// The length of one extent.
const EXTENT_LEN: usize = 12;

/// The length of an extent that is not initialized.
///
/// The length of an extent is sixteen bits wide. A length that is not larger
/// than `0x8000` is the length of an extent that is initialized, so the
/// value `0x8000` itself is an extent of 32768 blocks that is initialized. A
/// length that is larger than `0x8000` marks an extent that is not
/// initialized, and its length is the length without that mark.
const EXTENT_INIT_MAX: u16 = 0x8000;

/// The mode of a directory.
const MODE_DIRECTORY: u16 = 0o040000;

/// The mask of the mode of a file.
const MODE_MASK: u16 = 0o170000;

/// The number of the blocks of a directory that this reader reads.
const MAX_DIRECTORY_BLOCKS: u64 = 16;

/// The number of the bytes of the header of a record of a directory.
const DIR_ENTRY_HEADER_LEN: usize = 8;

/// The length of the record of the checksums at the end of a directory.
const DIR_ENTRY_TAIL_LEN: u16 = 12;

/// The type of the record of the checksums at the end of a directory.
const DIR_ENTRY_TAIL_TYPE: u8 = 0xDE;

/// The longest name of a record of a directory.
const DIR_NAME_MAX: usize = 255;

/// The types of a file that a record of a directory may hold.
///
/// The values are the ones of `EXT4_FT_*`: a regular file, a directory, a
/// character device, a block device, a named pipe, a socket and a symbolic
/// link. The type zero is the unknown type, and the value `0xDE` belongs to
/// the record of the checksums. The type of the record only says what the
/// directory holds: the type of the inode itself is read with the inode.
const FILE_TYPE_MIN: u8 = 0;
const FILE_TYPE_MAX: u8 = 7;

/// Why a read of the format failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FsError {
    ReadOnly,
    CrossDevice,
    AlreadyExists,
    DirectoryNotEmpty,
    NoSpace,
    FileTooLarge,
    Busy,
    InvalidName,
    Loop,
    Permission,
    /// The device could not be read.
    IoError,
    /// A block of the file system lies outside of the device.
    OutsideDevice,
    /// The memory of the kernel is not enough for the result.
    NoMemory,
    /// The magic value of the superblock is not the one of ext4.
    BadMagic(u16),
    /// The file system is not clean and has to be recovered.
    NotClean(u16),
    /// The file system asks for a recovery.
    NeedsRecovery,
    /// A feature of the file system is not supported by this reader.
    UnsupportedFeature(u32),
    /// A part of the format is not supported by this reader.
    Unsupported(&'static str),
    /// The values of the file system do not fit the device or the file system.
    OutOfBounds(&'static str),
    /// The arithmetic of the values of the disk did not fit.
    Overflow,
    /// The structure of the disk is broken.
    Corrupt(&'static str),
    /// The directory is bigger than the bound of this reader.
    TooLarge,
    /// The path is not a path that this reader accepts.
    InvalidPath(&'static str),
    /// No file of a directory has the name that the path names.
    NotFound,
    /// A part of the path is not a directory.
    NotDirectory,
    /// The file is a directory and holds no bytes of its own.
    IsDirectory,
    /// The request is bigger than the bound of this reader.
    RequestTooLarge,
    /// The file belongs to another volume.
    ForeignNode,
    /// The identities of the volumes are used up.
    Exhausted,
}

impl core::fmt::Display for FsError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::ReadOnly => write!(formatter, "the mount is read-only"),
            Self::CrossDevice => write!(formatter, "the operation crosses a mount boundary"),
            Self::AlreadyExists => write!(formatter, "the entry already exists"),
            Self::DirectoryNotEmpty => write!(formatter, "the directory is not empty"),
            Self::NoSpace => write!(formatter, "the filesystem quota is exhausted"),
            Self::FileTooLarge => write!(formatter, "the file exceeds its size bound"),
            Self::Busy => write!(formatter, "the filesystem object is borrowed"),
            Self::InvalidName => write!(formatter, "the entry name is invalid"),
            Self::Loop => write!(formatter, "too many levels of symbolic links"),
            Self::Permission => write!(formatter, "the filesystem operation is not permitted"),
            Self::IoError => write!(formatter, "the device could not be read"),
            Self::OutsideDevice => write!(formatter, "a block lies outside of the device"),
            Self::NoMemory => write!(formatter, "the memory of the kernel is not enough"),
            Self::BadMagic(magic) => {
                write!(
                    formatter,
                    "the magic value {magic:#06x} is not the one of ext4"
                )
            }
            Self::NotClean(state) => {
                write!(
                    formatter,
                    "the state of the file system is {state:#06x}, not clean"
                )
            }
            Self::NeedsRecovery => {
                write!(
                    formatter,
                    "the file system asks for a recovery and is not clean"
                )
            }
            Self::UnsupportedFeature(bits) => {
                write!(formatter, "the feature {bits:#010x} is not supported")
            }
            Self::Unsupported(what) => write!(formatter, "{what} is not supported"),
            Self::OutOfBounds(what) => write!(formatter, "{what} lies outside of the device"),
            Self::Overflow => write!(formatter, "the arithmetic of the disk did not fit"),
            Self::Corrupt(what) => write!(formatter, "the disk is broken: {what}"),
            Self::TooLarge => write!(formatter, "the directory is too big for this reader"),
            Self::InvalidPath(what) => write!(formatter, "the path is not accepted: {what}"),
            Self::NotFound => write!(formatter, "no file of the directory has that name"),
            Self::NotDirectory => write!(formatter, "a part of the path is not a directory"),
            Self::IsDirectory => write!(formatter, "the file is a directory"),
            Self::RequestTooLarge => write!(formatter, "the request is too big for this reader"),
            Self::ForeignNode => write!(formatter, "the file belongs to another volume"),
            Self::Exhausted => write!(formatter, "the identities of the volumes are used up"),
        }
    }
}

/// A device of blocks that this reader can read.
pub trait BlockRead {
    /// Optional access to the validated primary partitions of the backing disk.
    fn partition_disk(&mut self) -> Option<&mut dyn super::partition::PartitionDisk> {
        None
    }

    /// The number of the blocks of the device.
    /// Name of the block backend in the root mount table.
    fn root_source(&self) -> &'static [u8] {
        b"ext4"
    }

    fn block_count(&self) -> u64;

    /// Read one block of the device into the buffer.
    ///
    /// The buffer is exactly one block long. A block outside of the device is
    /// refused by the reader itself, before the request is built.
    fn read_block(&mut self, block: u64, out: &mut [u8; BLOCK_SIZE]) -> Result<(), FsError>;
}

/// The bytes of a structure of the disk, read as little endian values.
///
/// The reader never reads outside of the bytes that it holds: a value that
/// does not fit is an error and never a panic.
struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    /// The reader of a structure of the disk.
    fn new(bytes: &'a [u8]) -> Reader<'a> {
        Reader { bytes }
    }

    /// The value of two bytes at the offset.
    fn u16(&self, offset: usize) -> Result<u16, FsError> {
        let pair = self
            .bytes
            .get(offset..offset + 2)
            .ok_or(FsError::Corrupt("a value of the disk"))?;
        Ok(u16::from_le_bytes([pair[0], pair[1]]))
    }

    /// The value of four bytes at the offset.
    fn u32(&self, offset: usize) -> Result<u32, FsError> {
        let four = self
            .bytes
            .get(offset..offset + 4)
            .ok_or(FsError::Corrupt("a value of the disk"))?;
        Ok(u32::from_le_bytes([four[0], four[1], four[2], four[3]]))
    }

    /// The bytes at the offset.
    fn slice(&self, offset: usize, length: usize) -> Result<&'a [u8], FsError> {
        self.bytes
            .get(offset..offset + length)
            .ok_or(FsError::Corrupt("a structure of the disk"))
    }
}

/// The superblock of a file system.
///
/// The fields of the superblock are private, so that no caller can build a
/// superblock with a size of an inode, a size of a group descriptor or a
/// number of blocks per group that would break the functions that read the
/// file system. Every value of it was checked when it was read.
#[derive(Clone, Copy, Debug)]
pub struct Superblock {
    creator_os: u32,
    magic: u16,
    inodes_count: u32,
    blocks_count: u64,
    free_blocks_count: u64,
    free_inodes_count: u32,
    first_data_block: u32,
    log_block_size: u32,
    blocks_per_group: u32,
    inodes_per_group: u32,
    inode_size: u16,
    desc_size: u16,
    state: u16,
    rev_level: u32,
    feature_compat: u32,
    feature_incompat: u32,
    feature_ro_compat: u32,
    group_count: u32,
}

impl Superblock {
    /// The magic value of the superblock.
    pub fn magic(&self) -> u16 {
        self.magic
    }

    /// The number of the inodes of the file system.
    pub fn inodes_count(&self) -> u32 {
        self.inodes_count
    }

    /// The number of the blocks of the file system.
    pub fn blocks_count(&self) -> u64 {
        self.blocks_count
    }

    /// On-disk availability counters are checked when exposed by statfs.
    pub(super) fn free_counts(&self) -> Result<(u64, u32), FsError> {
        if self.free_blocks_count > self.blocks_count || self.free_inodes_count > self.inodes_count
        {
            return Err(FsError::Corrupt("ext4 free allocation counters"));
        }
        Ok((self.free_blocks_count, self.free_inodes_count))
    }

    /// The first block of the file system.
    pub fn first_data_block(&self) -> u32 {
        self.first_data_block
    }

    /// The size of a block as a power of two.
    pub fn log_block_size(&self) -> u32 {
        self.log_block_size
    }

    /// The size of a block of the file system.
    pub fn block_size(&self) -> u64 {
        1024u64 << self.log_block_size
    }

    /// The number of the blocks of a group.
    pub fn blocks_per_group(&self) -> u32 {
        self.blocks_per_group
    }

    /// The number of the inodes of a group.
    pub fn inodes_per_group(&self) -> u32 {
        self.inodes_per_group
    }

    /// The size of an inode.
    pub fn inode_size(&self) -> u16 {
        self.inode_size
    }

    /// The size of a group descriptor.
    pub fn desc_size(&self) -> u16 {
        self.desc_size
    }

    /// The state of the file system.
    pub fn state(&self) -> u16 {
        self.state
    }

    /// The revision of the file system.
    pub fn rev_level(&self) -> u32 {
        self.rev_level
    }

    /// The compatible features of the file system.
    pub fn feature_compat(&self) -> u32 {
        self.feature_compat
    }

    /// The incompatible features of the file system.
    pub fn feature_incompat(&self) -> u32 {
        self.feature_incompat
    }

    /// The read only compatible features of the file system.
    pub fn feature_ro_compat(&self) -> u32 {
        self.feature_ro_compat
    }

    /// The number of the groups of the file system.
    pub fn group_count(&self) -> u32 {
        self.group_count
    }

    /// Whether the file system declares the checksums of its metadata.
    ///
    /// The reader does not verify them, so the answer only tells what the
    /// file system claims about itself.
    pub fn declares_metadata_csum(&self) -> bool {
        self.feature_ro_compat & RO_COMPAT_METADATA_CSUM != 0
    }
}

/// The descriptor of a group of blocks.
///
/// The fields of the descriptor are private, so that no caller can build a
/// descriptor that points outside of the file system.
#[derive(Clone, Copy, Debug)]
pub struct GroupDescriptor {
    group: u32,
    inode_table: u64,
    free_blocks: u16,
    free_inodes: u16,
}

impl GroupDescriptor {
    /// The number of the group that the descriptor belongs to.
    pub fn group(&self) -> u32 {
        self.group
    }

    /// The first block of the table of the inodes of the group.
    pub fn inode_table(&self) -> u64 {
        self.inode_table
    }

    /// The number of the free blocks of the group.
    pub fn free_blocks(&self) -> u16 {
        self.free_blocks
    }

    /// The number of the free inodes of the group.
    pub fn free_inodes(&self) -> u16 {
        self.free_inodes
    }
}

/// An inode of a file system.
///
/// The fields of the inode are private, so that no caller can build an inode
/// with a layout that the reader never checked.
#[derive(Clone, Copy, Debug)]
pub struct Inode {
    number: u32,
    mode: u16,
    size: u64,
    flags: u32,
    extents: [u8; 60],
    metadata: Result<Metadata, FsError>,
}

impl Inode {
    /// Extra Linux metadata can be refused independently of content reading.
    /// A non-Linux creator or corrupt extra-time field is never guessed.
    pub fn metadata(&self) -> Result<Metadata, FsError> {
        self.metadata
    }
    /// The number of the inode.
    pub fn number(&self) -> u32 {
        self.number
    }

    /// The mode of the inode.
    pub fn mode(&self) -> u16 {
        self.mode
    }

    /// The size of the file in bytes.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The flags of the inode.
    pub fn flags(&self) -> u32 {
        self.flags
    }

    /// Whether the inode is a directory.
    pub fn is_directory(&self) -> bool {
        self.mode & MODE_MASK == MODE_DIRECTORY
    }
}

/// An entry of a directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    inode: u32,
    file_type: u8,
    name: Vec<u8>,
}

impl DirEntry {
    pub(crate) fn bound_entry(inode: u32, name: &[u8], file_type: u8) -> Result<Self, FsError> {
        if inode == 0
            || name.is_empty()
            || name.len() > 255
            || name.iter().any(|&b| b == 0 || b == b'/')
        {
            return Err(FsError::InvalidPath("binding name"));
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(name.len())
            .map_err(|_| FsError::NoMemory)?;
        bytes.extend_from_slice(name);
        Ok(Self {
            inode,
            file_type,
            name: bytes,
        })
    }
    /// The number of the inode of the entry.
    pub fn inode(&self) -> u32 {
        self.inode
    }

    /// The type of the file of the entry.
    pub fn file_type(&self) -> u8 {
        self.file_type
    }

    /// The name of the entry, as the bytes of the disk.
    pub fn name(&self) -> &[u8] {
        &self.name
    }
}

/// Read the superblock of the file system and check it.
///
/// The reader refuses a file system that is not clean, that asks for a
/// recovery and that uses a feature that it does not accept.
pub fn read_superblock<D: BlockRead>(device: &mut D) -> Result<Superblock, FsError> {
    let mut block = [0u8; BLOCK_SIZE];
    device.read_block(0, &mut block)?;
    let raw = Reader::new(&block[SUPERBLOCK_OFFSET..SUPERBLOCK_OFFSET + SUPERBLOCK_SIZE]);

    let magic = raw.u16(0x38)?;
    if magic != SUPER_MAGIC {
        return Err(FsError::BadMagic(magic));
    }
    let state = raw.u16(0x3A)?;
    if state != STATE_VALID {
        return Err(if state == STATE_ERROR {
            FsError::NeedsRecovery
        } else {
            FsError::NotClean(state)
        });
    }
    let feature_incompat = raw.u32(0x60)?;
    if feature_incompat & INCOMPAT_RECOVER != 0 {
        return Err(FsError::NeedsRecovery);
    }
    if feature_incompat & !ACCEPTED_INCOMPAT != 0 {
        // Every feature that this reader does not know is refused.
        return Err(FsError::UnsupportedFeature(
            feature_incompat & !ACCEPTED_INCOMPAT,
        ));
    }
    if feature_incompat & INCOMPAT_FILETYPE == 0 {
        // Without this feature the records of a directory have no type of
        // file, and their layout is another one.
        return Err(FsError::Unsupported(
            "a directory record without the type of the file",
        ));
    }

    let log_block_size = raw.u32(0x18)?;
    if log_block_size != 2 {
        // The reader reads blocks of 4096 bytes. A file system with another
        // size of a block would need another set of offsets.
        return Err(FsError::Unsupported("a block size of 4096 bytes"));
    }
    let rev_level = raw.u32(0x4C)?;
    if rev_level > 1 {
        return Err(FsError::Unsupported("a revision of the file system"));
    }
    let first_data_block = raw.u32(0x14)?;
    if first_data_block != 0 {
        // With a block of 4096 bytes the first block of the file system is the
        // block that holds the superblock.
        return Err(FsError::OutOfBounds("the first data block"));
    }
    let blocks_per_group = raw.u32(0x20)?;
    let inodes_per_group = raw.u32(0x28)?;
    if blocks_per_group == 0 || inodes_per_group == 0 {
        return Err(FsError::Corrupt("the size of a group of the file system"));
    }
    let inode_size = raw.u16(0x58)?;
    if !(128..=BLOCK_SIZE as u16).contains(&inode_size) || !inode_size.is_power_of_two() {
        return Err(FsError::Unsupported("the size of an inode"));
    }
    let inodes_count = raw.u32(0x00)?;
    if inodes_count == 0 {
        return Err(FsError::Corrupt(
            "the number of the inodes of the file system",
        ));
    }
    let blocks_lo = raw.u32(0x04)?;
    let blocks_hi = if feature_incompat & INCOMPAT_64BIT != 0 {
        raw.u32(0x150)?
    } else {
        0
    };
    let blocks_count = ((blocks_hi as u64) << 32) | blocks_lo as u64;
    if blocks_count == 0 {
        return Err(FsError::Corrupt(
            "the number of the blocks of the file system",
        ));
    }
    let desc_size = {
        let size = raw.u16(0xFE)?;
        if size == 0 {
            32
        } else {
            size
        }
    };
    if desc_size != 32 && desc_size != 64 {
        return Err(FsError::Unsupported("the size of a group descriptor"));
    }
    // The size of a group descriptor of 64 bytes belongs to the feature of
    // the 64 bit layout, and the other size belongs to the layout without it.
    if feature_incompat & INCOMPAT_64BIT != 0 {
        if desc_size != 64 {
            return Err(FsError::Unsupported("the size of a group descriptor"));
        }
    } else if desc_size != 32 {
        return Err(FsError::Unsupported("the size of a group descriptor"));
    }

    // The file system has to fit into the device that holds it.
    if blocks_count > device.block_count() {
        return Err(FsError::OutOfBounds("the file system"));
    }

    // The number of the groups is computed and not saturated: a file system
    // with more groups than the counter can hold is refused.
    let groups = blocks_count.div_ceil(blocks_per_group as u64);
    let group_count = u32::try_from(groups).map_err(|_| FsError::Overflow)?;
    if group_count == 0 {
        return Err(FsError::Corrupt(
            "the number of the groups of the file system",
        ));
    }
    // The groups have to hold all of the inodes of the file system.
    let inodes = (group_count as u64)
        .checked_mul(inodes_per_group as u64)
        .ok_or(FsError::Overflow)?;
    if inodes < inodes_count as u64 {
        return Err(FsError::Corrupt("the number of the inodes of the groups"));
    }

    // The table of the group descriptors has to lie inside of the file system
    // and inside of the device.
    let table = first_data_block as u64 + 1;
    let table_bytes = (group_count as u64)
        .checked_mul(desc_size as u64)
        .ok_or(FsError::Overflow)?;
    let table_blocks = table_bytes.div_ceil(BLOCK_SIZE as u64);
    let table_end = table.checked_add(table_blocks).ok_or(FsError::Overflow)?;
    if table_end > blocks_count || table_end > device.block_count() {
        return Err(FsError::OutOfBounds("the table of the groups"));
    }

    let free_hi = if feature_incompat & INCOMPAT_64BIT != 0 {
        raw.u32(0x158)?
    } else {
        0
    };
    let free_blocks_count = (u64::from(free_hi) << 32) | u64::from(raw.u32(0x0c)?);
    let free_inodes_count = raw.u32(0x10)?;
    Ok(Superblock {
        creator_os: raw.u32(0x48)?,
        magic,
        inodes_count,
        blocks_count,
        free_blocks_count,
        free_inodes_count,
        first_data_block,
        log_block_size,
        blocks_per_group,
        inodes_per_group,
        inode_size,
        desc_size,
        state,
        rev_level,
        feature_compat: raw.u32(0x5C)?,
        feature_incompat,
        feature_ro_compat: raw.u32(0x64)?,
        group_count,
    })
}

/// Read the descriptor of a group of blocks.
pub fn read_group_descriptor<D: BlockRead>(
    device: &mut D,
    superblock: &Superblock,
    group: u32,
) -> Result<GroupDescriptor, FsError> {
    if group >= superblock.group_count {
        return Err(FsError::OutOfBounds("the group"));
    }
    // The table of the descriptors follows the first block of the file system.
    let table = superblock.first_data_block as u64 + 1;
    let offset = (group as u64)
        .checked_mul(superblock.desc_size as u64)
        .ok_or(FsError::Overflow)?;
    let block = table
        .checked_add(offset / BLOCK_SIZE as u64)
        .ok_or(FsError::Overflow)?;
    let inside = (offset % BLOCK_SIZE as u64) as usize;
    if block >= device.block_count() {
        return Err(FsError::OutsideDevice);
    }
    if inside + superblock.desc_size as usize > BLOCK_SIZE {
        return Err(FsError::Corrupt("a group descriptor that crosses a block"));
    }
    let mut buffer = [0u8; BLOCK_SIZE];
    device.read_block(block, &mut buffer)?;
    let raw = Reader::new(&buffer[inside..inside + superblock.desc_size as usize]);

    let inode_table_lo = raw.u32(0x08)? as u64;
    let inode_table_hi = if superblock.desc_size >= 64 {
        raw.u32(0x28)? as u64
    } else {
        0
    };
    let inode_table = (inode_table_hi << 32) | inode_table_lo;
    if inode_table == 0 {
        // The table of the inodes never starts at the block that holds the
        // superblock.
        return Err(FsError::OutOfBounds("the table of the inodes"));
    }
    // The whole table of the inodes of the group has to lie inside of the file
    // system and inside of the device.
    let table_bytes = (superblock.inodes_per_group as u64)
        .checked_mul(superblock.inode_size as u64)
        .ok_or(FsError::Overflow)?;
    let table_blocks = table_bytes.div_ceil(BLOCK_SIZE as u64);
    let table_end = inode_table
        .checked_add(table_blocks)
        .ok_or(FsError::Overflow)?;
    if table_end > superblock.blocks_count || table_end > device.block_count() {
        return Err(FsError::OutOfBounds("the table of the inodes"));
    }

    Ok(GroupDescriptor {
        group,
        inode_table,
        free_blocks: raw.u16(0x0C)?,
        free_inodes: raw.u16(0x0E)?,
    })
}

/// Read an inode of a file system.
///
/// The group of the inode is derived from its number, and the descriptor of
/// that group is read, so that a caller cannot read an inode of another
/// group. The number of the inode has to be one that the file system has.
#[inline(never)]
pub fn read_inode<D: BlockRead>(
    device: &mut D,
    superblock: &Superblock,
    number: u32,
) -> Result<Inode, FsError> {
    if number == 0 || number > superblock.inodes_count {
        return Err(FsError::OutOfBounds("the inode"));
    }
    let group = (number - 1) / superblock.inodes_per_group;
    let descriptor = read_group_descriptor(device, superblock, group)?;
    let index = (number - 1) % superblock.inodes_per_group;
    let byte_offset = (index as u64)
        .checked_mul(superblock.inode_size as u64)
        .ok_or(FsError::Overflow)?;
    let block = descriptor
        .inode_table
        .checked_add(byte_offset / BLOCK_SIZE as u64)
        .ok_or(FsError::Overflow)?;
    let inside = (byte_offset % BLOCK_SIZE as u64) as usize;
    if block >= device.block_count() || block >= superblock.blocks_count {
        return Err(FsError::OutsideDevice);
    }
    if inside + superblock.inode_size as usize > BLOCK_SIZE {
        return Err(FsError::Corrupt("an inode that crosses a block"));
    }
    let mut buffer = [0u8; BLOCK_SIZE];
    device.read_block(block, &mut buffer)?;
    let raw = Reader::new(&buffer[inside..inside + superblock.inode_size as usize]);

    let mut extents = [0u8; 60];
    extents.copy_from_slice(raw.slice(0x28, 60)?);
    Ok(Inode {
        metadata: inode_metadata(&raw, superblock, number),
        number,
        mode: raw.u16(0x00)?,
        size: inode_size(&raw)?,
        flags: raw.u32(0x20)?,
        extents,
    })
}

// Linux v6.12 fs/ext4/ext4.h/inode.c: UID/GID high words, i_blocks units and
// extra timestamp epoch/nsec fields. Only field semantics are used here;
// parsing is independent bytewise Rust, not imported filesystem code.
fn inode_size(raw: &Reader<'_>) -> Result<u64, FsError> {
    let low = u64::from(raw.u32(4)?);
    // LARGEDIR is not in the accepted feature set. Without it, Linux uses
    // the high size word only for regular files, not as directory size.
    Ok(if raw.u16(0)? & MODE_MASK == 0o100000 {
        low | (u64::from(raw.u32(0x6c)?) << 32)
    } else {
        low
    })
}

fn inode_metadata(
    raw: &Reader<'_>,
    superblock: &Superblock,
    number: u32,
) -> Result<Metadata, FsError> {
    if superblock.creator_os != 0 {
        return Err(FsError::Unsupported("non-Linux inode metadata"));
    }
    let extra = if superblock.inode_size > 128 {
        raw.u16(0x80)? as usize
    } else {
        0
    };
    if extra > superblock.inode_size as usize - 128 {
        return Err(FsError::Corrupt("inode extra size"));
    }
    let time = |base: usize, tail: usize| -> Result<Timestamp, FsError> {
        let extension = if tail + 4 <= 128 + extra {
            raw.u32(tail)?
        } else {
            0
        };
        let nanoseconds = extension >> 2;
        if nanoseconds >= 1_000_000_000 {
            return Err(FsError::Corrupt("inode nanoseconds"));
        }
        Ok(Timestamp {
            seconds: i64::from(raw.u32(base)? as i32) + (i64::from(extension & 3) << 32),
            nanoseconds,
        })
    };
    let huge_feature = superblock.feature_ro_compat & 8 != 0;
    let huge_inode = raw.u32(0x20)? & 0x40000 != 0;
    if huge_inode && !huge_feature {
        return Err(FsError::Corrupt("huge inode without feature"));
    }
    let mut blocks = u64::from(raw.u32(0x1c)?);
    if huge_feature {
        blocks |= u64::from(raw.u16(0x74)?) << 32;
    }
    if huge_inode {
        blocks = blocks
            .checked_mul(BLOCK_SIZE as u64 / 512)
            .ok_or(FsError::Overflow)?;
    }
    Ok(Metadata {
        inode: u64::from(number),
        mode: u32::from(raw.u16(0)?),
        rdev: 0,
        links: u32::from(raw.u16(0x1a)?),
        uid: u32::from(raw.u16(2)?) | (u32::from(raw.u16(0x78)?) << 16),
        gid: u32::from(raw.u16(0x18)?) | (u32::from(raw.u16(0x7a)?) << 16),
        size: inode_size(raw)?,
        block_size: BLOCK_SIZE as u32,
        blocks_512: blocks,
        atime: time(8, 0x8c)?,
        mtime: time(0x10, 0x88)?,
        ctime: time(0xc, 0x84)?,
    })
}

/// One extent of an inode.
#[derive(Clone, Copy, Debug)]
struct Extent {
    /// The first logical block of the file.
    logical: u32,
    /// The number of the blocks of the extent.
    length: u16,
    /// The first physical block of the extent.
    physical: u64,
}

/// The extents of an inode.
///
/// The extents live in a fixed array, so that reading them never asks the
/// memory of the kernel for more space.
struct Extents {
    /// The number of the extents that were read.
    count: usize,
    /// The extents themselves.
    items: [Extent; EXTENT_MAX as usize],
}

/// Bound a single regular-file read, including an unaligned first block.
pub(crate) const MAX_FILE_READ_BYTES: usize = 64 * 1024;
const MAX_FILE_READ_BLOCKS: u64 = (MAX_FILE_READ_BYTES / BLOCK_SIZE + 1) as u64;

/// Read the extents of an inode.
///
/// Only inline depth-zero extents are read; indexed trees are refused.
fn read_extents(inode: &Inode, blocks_count: u64, device_blocks: u64) -> Result<Extents, FsError> {
    if inode.flags & FLAGS_INDEX != 0 {
        // The inode uses the index of the hash tree of a directory. This has
        // nothing to do with the depth of the tree of the extents.
        return Err(FsError::Unsupported(
            "a directory with the index of the hash tree",
        ));
    }
    if inode.flags & FLAGS_EXTENTS == 0 {
        return Err(FsError::Unsupported("an inode without extents"));
    }
    let raw = Reader::new(&inode.extents);
    if raw.u16(0)? != EXTENT_MAGIC {
        return Err(FsError::Corrupt("the header of the extents"));
    }
    let entries = raw.u16(2)?;
    let max = raw.u16(4)?;
    let depth = raw.u16(6)?;
    if depth != 0 {
        // The tree of the extents has an index node. This is another thing
        // than the map of blocks of the flag above.
        return Err(FsError::Unsupported("an index of the extents"));
    }
    // The header has to fit into the block of the inode, and the number of
    // the extents has to fit into the space that the header announces.
    if max == 0 || max > EXTENT_MAX {
        return Err(FsError::Corrupt("the maximum of the extents"));
    }
    if entries > max {
        return Err(FsError::Corrupt("the number of the extents"));
    }

    let mut extents = Extents {
        count: 0,
        items: [Extent {
            logical: 0,
            length: 0,
            physical: 0,
        }; EXTENT_MAX as usize],
    };
    for index in 0..entries as usize {
        let start = EXTENT_HEADER_LEN + index * EXTENT_LEN;
        let entry = Reader::new(raw.slice(start, EXTENT_LEN)?);
        extents.items[index] = decode_extent(entry, blocks_count, device_blocks)?;
        extents.count += 1;
    }

    // Gaps are legal for regular files; overlap or unsorted logical ranges
    // are not holes and must never be reinterpreted as zero-filled data.
    let mut next_logical = 0u64;
    for extent in &extents.items[..extents.count] {
        if (extent.logical as u64) < next_logical {
            return Err(FsError::Corrupt("overlapping or unordered extents"));
        }
        // The on-disk logical block arithmetic is 32-bit. Widening before
        // checking would admit an end at 2^32 that wraps in that domain.
        next_logical = u64::from(extent.logical.checked_add(u32::from(extent.length)).ok_or(
            FsError::Corrupt("extent outside logical block address range"),
        )?);
    }
    Ok(extents)
}

/// Validate one initialized extent used by inline and directory-leaf maps.
fn decode_extent(
    entry: Reader<'_>,
    blocks_count: u64,
    device_blocks: u64,
) -> Result<Extent, FsError> {
    let logical = entry.u32(0)?;
    let raw_length = entry.u16(4)?;
    let start_hi = entry.u16(6)? as u64;
    let start_lo = entry.u32(8)? as u64;
    // A length that is larger than the mark is an extent that is not
    // initialized. The mark itself is the length of 32768 blocks that is
    // initialized.
    let (length, uninitialized) = if raw_length > EXTENT_INIT_MAX {
        (raw_length - EXTENT_INIT_MAX, true)
    } else {
        (raw_length, false)
    };
    if uninitialized {
        return Err(FsError::Unsupported("an extent that is not initialized"));
    }
    if length == 0 {
        return Err(FsError::Corrupt("the length of an extent"));
    }
    let physical = (start_hi << 32) | start_lo;
    if physical == 0 {
        return Err(FsError::Corrupt("physical block zero in an extent"));
    }
    let end = physical
        .checked_add(length as u64)
        .ok_or(FsError::Overflow)?;
    if end > blocks_count || end > device_blocks {
        return Err(FsError::OutOfBounds("an extent"));
    }
    Ok(Extent {
        logical,
        length,
        physical,
    })
}

/// Map a bounded range of a regular file. None means a validated logical
/// hole and Some names an initialized physical block. All extent metadata
/// is checked before any map is returned; unsupported trees/unwritten
/// extents, corrupt ranges and I/O errors are never converted to holes.
/// Zero-allocation single-block variant of [`locate_file_blocks`] for 4 KiB
/// page-aligned reads (such as `mmap(MAP_PRIVATE)` and `execve`).
pub(crate) fn locate_single_file_block(
    inode: &Inode,
    blocks_count: u64,
    device_blocks: u64,
    logical: u64,
) -> Result<Option<u64>, FsError> {
    if inode.mode & 0o170000 != 0o100000 {
        return Err(FsError::Unsupported("non-regular file block mapping"));
    }
    let extents = read_extents(inode, blocks_count, device_blocks)?;
    let end = logical.checked_add(1).ok_or(FsError::Overflow)?;
    let file_blocks =
        inode.size / BLOCK_SIZE as u64 + u64::from(inode.size % BLOCK_SIZE as u64 != 0);
    if file_blocks > u64::from(u32::MAX) {
        return Err(FsError::TooLarge);
    }
    if end > file_blocks {
        return Err(FsError::OutOfBounds("file block request"));
    }
    for extent in &extents.items[..extents.count] {
        let extent_first = extent.logical as u64;
        let extent_end = extent_first + extent.length as u64;
        if extent_end <= logical {
            continue;
        }
        if extent_first > logical {
            break;
        }
        let physical = extent
            .physical
            .checked_add(logical - extent_first)
            .ok_or(FsError::Overflow)?;
        return Ok(Some(physical));
    }
    Ok(None)
}

pub(crate) fn locate_file_blocks(
    inode: &Inode,
    blocks_count: u64,
    device_blocks: u64,
    first_logical: u64,
    count: u64,
) -> Result<Vec<Option<u64>>, FsError> {
    if inode.mode & 0o170000 != 0o100000 {
        return Err(FsError::Unsupported("non-regular file block mapping"));
    }
    if count > MAX_FILE_READ_BLOCKS {
        return Err(FsError::RequestTooLarge);
    }
    let extents = read_extents(inode, blocks_count, device_blocks)?;
    let end = first_logical.checked_add(count).ok_or(FsError::Overflow)?;
    // Division before rounding avoids overflowing i_size + BLOCK_SIZE - 1.
    let file_blocks =
        inode.size / BLOCK_SIZE as u64 + u64::from(inode.size % BLOCK_SIZE as u64 != 0);
    if file_blocks > u64::from(u32::MAX) {
        return Err(FsError::TooLarge);
    }
    if end > file_blocks {
        return Err(FsError::OutOfBounds("file block request"));
    }
    let mut blocks = Vec::new();
    blocks
        .try_reserve(count as usize)
        .map_err(|_| FsError::NoMemory)?;
    blocks.resize(count as usize, None);
    for extent in &extents.items[..extents.count] {
        let extent_first = extent.logical as u64;
        let extent_end = extent_first + extent.length as u64;
        if extent_end <= first_logical {
            continue;
        }
        if extent_first >= end {
            break;
        }
        let from = core::cmp::max(extent_first, first_logical);
        let to = core::cmp::min(extent_end, end);
        for logical in from..to {
            let physical = extent
                .physical
                .checked_add(logical - extent_first)
                .ok_or(FsError::Overflow)?;
            blocks[(logical - first_logical) as usize] = Some(physical);
        }
    }
    Ok(blocks)
}

fn dense_directory(extents: &Extents) -> Result<u64, FsError> {
    let mut covered = 0u64;
    for extent in &extents.items[..extents.count] {
        if extent.logical as u64 != covered {
            return Err(FsError::Unsupported("a hole in a directory"));
        }
        covered += extent.length as u64;
    }
    Ok(covered)
}

/// The layout of the extents of an inode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtentLayout {
    /// The number of the extents that were read.
    pub count: u8,
    /// The depth of the tree of the extents.
    ///
    /// Only the depth zero is read: a tree with an index is refused.
    pub depth: u16,
    /// The number of the blocks that the extents hold.
    pub blocks: u64,
}

/// Read the layout of the extents of an inode.
///
/// The layout tells how many blocks the file of the inode holds. It reads no
/// block of the device.
pub fn extent_layout<D: BlockRead>(
    device: &mut D,
    superblock: &Superblock,
    inode: &Inode,
) -> Result<ExtentLayout, FsError> {
    let extents = read_extents(inode, superblock.blocks_count, device.block_count())?;
    if inode.is_directory() {
        dense_directory(&extents)?;
    }
    let mut blocks = 0u64;
    for extent in &extents.items[..extents.count] {
        blocks += extent.length as u64;
    }
    Ok(ExtentLayout {
        count: extents.count as u8,
        depth: 0,
        blocks,
    })
}

/// Read the entries of a directory.
///
/// The directory has to be a directory that uses extents. Every record is
/// checked before it is returned, so that a broken directory produces an
/// error and never a name that was read out of the middle of the disk.
pub fn read_directory<D: BlockRead>(
    device: &mut D,
    superblock: &Superblock,
    inode: &Inode,
) -> Result<Vec<DirEntry>, FsError> {
    if !inode.is_directory() {
        return Err(FsError::Corrupt("the inode of a directory"));
    }
    if inode.size == 0 {
        return Ok(Vec::new());
    }
    if inode.size % BLOCK_SIZE as u64 != 0 {
        return Err(FsError::Corrupt("the size of a directory"));
    }
    let blocks = inode.size / BLOCK_SIZE as u64;
    if blocks > MAX_DIRECTORY_BLOCKS {
        return Err(FsError::TooLarge);
    }
    let extents = read_extents(inode, superblock.blocks_count, device.block_count())?;
    let covered = dense_directory(&extents)?;
    if covered < blocks {
        return Err(FsError::Corrupt("the extents of a directory"));
    }

    let mut entries = Vec::new();
    entries.try_reserve(16).map_err(|_| FsError::NoMemory)?;
    for extent in &extents.items[..extents.count] {
        for index in 0..extent.length as u64 {
            let logical = extent.logical as u64 + index;
            if logical >= blocks {
                break;
            }
            let physical = extent
                .physical
                .checked_add(index)
                .ok_or(FsError::Overflow)?;
            if physical >= device.block_count() || physical >= superblock.blocks_count {
                return Err(FsError::OutsideDevice);
            }
            let mut buffer = [0u8; BLOCK_SIZE];
            device.read_block(physical, &mut buffer)?;
            read_entries_of_block(
                &buffer,
                superblock.inodes_count,
                superblock.declares_metadata_csum(),
                &mut entries,
            )?;
        }
    }
    Ok(entries)
}

/// Bounded lookup in an indexed directory. It visits only the leaves listed
/// by a one-level HTree and retains no per-entry names. Directory listing and
/// ordinary file extents retain their existing policy.
const MAX_INDEXED_LOOKUP_BLOCKS: usize = 64;

fn checked_extent_entries(raw: &Reader<'_>, capacity: usize, depth: u16) -> Result<usize, FsError> {
    let count = usize::from(raw.u16(2)?);
    let max = usize::from(raw.u16(4)?);
    if raw.u16(0)? != EXTENT_MAGIC
        || raw.u16(6)? != depth
        || count == 0
        || count > max
        || max > capacity
    {
        return Err(FsError::Corrupt("indexed directory extent header"));
    }
    Ok(count)
}

fn append_directory_extents(
    raw: &Reader<'_>,
    count: usize,
    volume_blocks: u64,
    device_blocks: u64,
    map: &mut [u64],
    next: &mut usize,
) -> Result<(), FsError> {
    for i in 0..count {
        let record = Reader::new(raw.slice(EXTENT_HEADER_LEN + i * EXTENT_LEN, EXTENT_LEN)?);
        let extent = decode_extent(record, volume_blocks, device_blocks)?;
        let end = next
            .checked_add(usize::from(extent.length))
            .ok_or(FsError::Overflow)?;
        if extent.logical as usize != *next || end > map.len() {
            return Err(FsError::Corrupt("indexed directory extent coverage"));
        }
        for (i, physical) in
            (extent.physical..extent.physical + u64::from(extent.length)).enumerate()
        {
            if map[..*next + i].contains(&physical) {
                return Err(FsError::Corrupt("aliased indexed directory block"));
            }
            map[*next + i] = physical;
        }
        *next = end;
    }
    Ok(())
}

fn indexed_directory_layout<D: BlockRead>(
    device: &mut D,
    superblock: &Superblock,
    inode: &Inode,
    buffer: &mut [u8; BLOCK_SIZE],
    map: &mut [u64],
) -> Result<(), FsError> {
    if inode.flags & FLAGS_EXTENTS == 0 {
        return Err(FsError::Unsupported("indexed directory without extents"));
    }
    let root = Reader::new(&inode.extents);
    let depth = root.u16(6)?;
    if depth > 1 {
        return Err(FsError::Unsupported("indexed directory extent depth"));
    }
    let entries = checked_extent_entries(&root, EXTENT_MAX as usize, depth)?;
    let (volume_blocks, device_blocks) = (superblock.blocks_count, device.block_count());
    let mut next = 0;
    let mut index_blocks = [0; EXTENT_MAX as usize];
    if depth == 0 {
        append_directory_extents(&root, entries, volume_blocks, device_blocks, map, &mut next)?;
    } else {
        for i in 0..entries {
            let index = Reader::new(root.slice(EXTENT_HEADER_LEN + i * EXTENT_LEN, EXTENT_LEN)?);
            let physical = (u64::from(index.u16(8)?) << 32) | u64::from(index.u32(4)?);
            if index.u32(0)? as usize != next
                || physical == 0
                || physical >= volume_blocks
                || physical >= device_blocks
                || index_blocks[..i].contains(&physical)
            {
                return Err(FsError::Corrupt("indexed directory extent index"));
            }
            index_blocks[i] = physical;
            device.read_block(physical, buffer)?;
            let leaf = Reader::new(buffer);
            let count =
                checked_extent_entries(&leaf, (BLOCK_SIZE - EXTENT_HEADER_LEN) / EXTENT_LEN, 0)?;
            append_directory_extents(&leaf, count, volume_blocks, device_blocks, map, &mut next)?;
        }
    }
    if next != map.len() || map.iter().any(|b| index_blocks[..entries].contains(b)) {
        return Err(FsError::Corrupt("incomplete or aliased indexed directory"));
    }
    Ok(())
}

fn lookup_indexed_directory<D: BlockRead>(
    device: &mut D,
    superblock: &Superblock,
    inode: &Inode,
    name: &[u8],
) -> Result<u32, FsError> {
    let blocks = inode.size / BLOCK_SIZE as u64;
    if inode.size % BLOCK_SIZE as u64 != 0
        || !(2..=MAX_INDEXED_LOOKUP_BLOCKS as u64).contains(&blocks)
    {
        return Err(FsError::Unsupported("indexed directory size"));
    }
    let blocks = blocks as usize;
    let mut storage = [0; MAX_INDEXED_LOOKUP_BLOCKS];
    let map = &mut storage[..blocks];
    let mut buffer = [0; BLOCK_SIZE];
    indexed_directory_layout(device, superblock, inode, &mut buffer, map)?;
    device.read_block(map[0], &mut buffer)?;
    let root = Reader::new(&buffer);
    // Linux ext4 dx_root contains two fake directory entries, then root
    // information and an array of dx_entry pairs. Inspect leaf links instead
    // of calculating a hash or parsing index bytes as ordinary dirents.
    let dot = root.u32(0)?;
    let dotdot = root.u32(12)?;
    if dot != inode.number
        || dotdot == 0
        || dotdot > superblock.inodes_count
        || root.u16(4)? != 12
        || root.u16(16)? as usize != BLOCK_SIZE - 12
        || root.slice(6, 3)? != [1, 2, b'.']
        || root.slice(18, 4)? != [2, 2, b'.', b'.']
        || root.u32(24)? != 0
        || root.slice(29, 1)? != [8]
        || root.slice(31, 1)? != [0]
    {
        return Err(FsError::Corrupt("indexed directory root"));
    }
    if root.slice(30, 1)? != [0] {
        return Err(FsError::Unsupported("multi-level directory hash index"));
    }
    let limit = usize::from(root.u16(32)?);
    let leaves = usize::from(root.u16(34)?);
    let tail = if superblock.declares_metadata_csum() {
        8
    } else {
        0
    };
    if limit != (BLOCK_SIZE - 32 - tail) / 8 || leaves == 0 || leaves > limit || leaves >= blocks {
        return Err(FsError::Corrupt("indexed directory leaf count"));
    }
    let mut selected = [false; MAX_INDEXED_LOOKUP_BLOCKS];
    for i in 0..leaves {
        let logical = root.u32(36 + i * 8)? as usize;
        if logical == 0 || logical >= blocks || selected[logical] {
            return Err(FsError::Corrupt("indexed directory leaf reference"));
        }
        selected[logical] = true;
    }
    if name == b"." {
        return Ok(dot);
    }
    if name == b".." {
        return Ok(dotdot);
    }
    let mut found = None;
    for (logical, &physical) in map.iter().enumerate().skip(1) {
        if !selected[logical] {
            continue;
        }
        device.read_block(physical, &mut buffer)?;
        visit_directory_block(
            &buffer,
            superblock.inodes_count,
            superblock.declares_metadata_csum(),
            |number, _, entry| {
                if entry == name && found.replace(number).is_some() {
                    return Err(FsError::Corrupt("duplicate indexed directory name"));
                }
                Ok(())
            },
        )?;
    }
    found.ok_or(FsError::NotFound)
}

fn lookup_linear_directory<D: BlockRead>(
    device: &mut D,
    superblock: &Superblock,
    inode: &Inode,
    name: &[u8],
) -> Result<u32, FsError> {
    if !inode.is_directory() {
        return Err(FsError::Corrupt("the inode of a directory"));
    }
    if inode.size == 0 {
        return Err(FsError::NotFound);
    }
    if inode.size % BLOCK_SIZE as u64 != 0 {
        return Err(FsError::Corrupt("the size of a directory"));
    }
    let blocks = inode.size / BLOCK_SIZE as u64;
    if blocks > MAX_DIRECTORY_BLOCKS {
        return Err(FsError::TooLarge);
    }
    let extents = read_extents(inode, superblock.blocks_count, device.block_count())?;
    let covered = dense_directory(&extents)?;
    if covered < blocks {
        return Err(FsError::Corrupt("the extents of a directory"));
    }
    let mut found: Option<u32> = None;
    let mut buffer = [0u8; BLOCK_SIZE];
    for extent in &extents.items[..extents.count] {
        for index in 0..extent.length as u64 {
            let logical = extent.logical as u64 + index;
            if logical >= blocks {
                break;
            }
            let physical = extent
                .physical
                .checked_add(index)
                .ok_or(FsError::Overflow)?;
            if physical >= device.block_count() || physical >= superblock.blocks_count {
                return Err(FsError::OutsideDevice);
            }
            device.read_block(physical, &mut buffer)?;
            visit_directory_block(
                &buffer,
                superblock.inodes_count,
                superblock.declares_metadata_csum(),
                |number, _, entry| {
                    if found.is_none() && entry == name {
                        found = Some(number);
                    }
                    Ok(())
                },
            )?;
        }
    }
    found.ok_or(FsError::NotFound)
}

#[inline(never)]
pub(super) fn lookup_directory_entry<D: BlockRead>(
    device: &mut D,
    superblock: &Superblock,
    inode: &Inode,
    name: &[u8],
) -> Result<u32, FsError> {
    if !inode.is_directory() {
        return Err(FsError::NotDirectory);
    }
    if inode.flags & FLAGS_INDEX != 0 {
        lookup_indexed_directory(device, superblock, inode, name)
    } else {
        lookup_linear_directory(device, superblock, inode, name)
    }
}

/// Read the records of one block of a directory.
///
/// The records have to cover the whole block. The record of the checksums at
/// the end of every linear block has no inode and no name, and it is not a
/// file of the directory.
fn read_entries_of_block(
    block: &[u8; BLOCK_SIZE],
    inodes_count: u32,
    checksums: bool,
    entries: &mut Vec<DirEntry>,
) -> Result<(), FsError> {
    visit_directory_block(block, inodes_count, checksums, |inode, file_type, name| {
        let mut owned = Vec::new();
        owned
            .try_reserve(name.len())
            .map_err(|_| FsError::NoMemory)?;
        owned.extend_from_slice(name);
        entries.try_reserve(1).map_err(|_| FsError::NoMemory)?;
        entries.push(DirEntry {
            inode,
            file_type,
            name: owned,
        });
        Ok(())
    })
}

fn visit_directory_block(
    block: &[u8; BLOCK_SIZE],
    inodes_count: u32,
    checksums: bool,
    mut visit: impl FnMut(u32, u8, &[u8]) -> Result<(), FsError>,
) -> Result<(), FsError> {
    let raw = Reader::new(block);
    if checksums {
        // Every block of the data of a directory whose metadata has checksums
        // ends with the record of the checksums: no inode, the length of
        // twelve bytes, no name and the type `0xde`. The record has to lie
        // exactly at the end of the block. The checksums themselves are not
        // verified.
        let tail = raw.slice(
            BLOCK_SIZE - DIR_ENTRY_TAIL_LEN as usize,
            DIR_ENTRY_TAIL_LEN as usize,
        )?;
        if tail[0..4] != [0, 0, 0, 0]
            || tail[4..6] != [DIR_ENTRY_TAIL_LEN as u8, 0]
            || tail[6] != 0
            || tail[7] != DIR_ENTRY_TAIL_TYPE
        {
            return Err(FsError::Corrupt(
                "the record of the checksums at the end of a block",
            ));
        }
    }
    let mut offset = 0usize;
    // The records of the data of the directory end where the record of the
    // checksums begins: a record of the data may never cover the twelve
    // bytes of the record of the checksums, so that the record of the
    // checksums is always the last record of the block.
    let limit = if checksums {
        BLOCK_SIZE - DIR_ENTRY_TAIL_LEN as usize
    } else {
        BLOCK_SIZE
    };
    while offset + DIR_ENTRY_HEADER_LEN <= limit {
        let header = raw.slice(offset, DIR_ENTRY_HEADER_LEN)?;
        let number = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let rec_len = u16::from_le_bytes([header[4], header[5]]) as usize;
        let name_len = header[6] as usize;
        let file_type = header[7];
        if rec_len < DIR_ENTRY_HEADER_LEN {
            return Err(FsError::Corrupt("the length of a record of a directory"));
        }
        if rec_len % 4 != 0 {
            return Err(FsError::Corrupt("the alignment of a record of a directory"));
        }
        let end = offset.checked_add(rec_len).ok_or(FsError::Overflow)?;
        if end > limit {
            if checksums {
                return Err(FsError::Corrupt(
                    "a record of a directory that crosses the record of the checksums",
                ));
            }
            return Err(FsError::Corrupt(
                "a record of a directory that crosses a block",
            ));
        }
        if number == 0 {
            // A record without an inode is not a file of the directory: it
            // is a record that is not used. The record of the checksums lies
            // at the end of the block and is not part of this loop, so every
            // record without an inode that is read here is a record that is
            // not used. The name and the type of such a record are the ones
            // that the disk holds and are not checked here, but its length
            // has to be a length that the format allows, so that a record
            // without a length or a record that crosses the block is refused.
        } else {
            if number > inodes_count {
                return Err(FsError::Corrupt("the inode of a record of a directory"));
            }
            if name_len > rec_len - DIR_ENTRY_HEADER_LEN || name_len > DIR_NAME_MAX {
                return Err(FsError::Corrupt("the name of a record of a directory"));
            }
            if name_len == 0 {
                return Err(FsError::Corrupt("a record of a directory without a name"));
            }
            let name = raw.slice(offset + DIR_ENTRY_HEADER_LEN, name_len)?;
            if name.contains(&0) || name.contains(&b'/') {
                return Err(FsError::Corrupt("the name of a record of a directory"));
            }
            if !(FILE_TYPE_MIN..=FILE_TYPE_MAX).contains(&file_type) {
                return Err(FsError::Corrupt("the type of a record of a directory"));
            }
            visit(number, file_type, name)?;
        }
        offset = end;
    }
    if offset != limit {
        // The records have to cover the whole block, or the part of the block
        // that the record of the checksums does not use.
        return Err(FsError::Corrupt("the records of a directory"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// A device that holds the bytes of an image in memory.
    struct MemoryDevice {
        data: Vec<u8>,
    }

    impl MemoryDevice {
        fn new(data: Vec<u8>) -> MemoryDevice {
            MemoryDevice { data }
        }
    }

    impl BlockRead for MemoryDevice {
        fn block_count(&self) -> u64 {
            self.data.len() as u64 / BLOCK_SIZE as u64
        }

        fn read_block(&mut self, block: u64, out: &mut [u8; BLOCK_SIZE]) -> Result<(), FsError> {
            if block >= self.block_count() {
                return Err(FsError::OutsideDevice);
            }
            let start = block as usize * BLOCK_SIZE;
            out.copy_from_slice(&self.data[start..start + BLOCK_SIZE]);
            Ok(())
        }
    }

    /// The blocks of the image of the tests.
    const BLOCKS: u64 = 64;

    /// The block of the superblock.
    const SB_BLOCK: u64 = 0;
    /// The block of the descriptor of the first group.
    const GD_BLOCK: u64 = 1;
    /// The block of the table of the inodes of the first group.
    const ITABLE_BLOCK: u64 = 8;
    /// The block of the data of the root directory.
    const ROOT_BLOCK: u64 = 16;

    /// The number of the root inode.
    const ROOT_INODE: u32 = 2;

    /// The features that the image of the tests declares.
    const TEST_FEATURES: u32 = INCOMPAT_FILETYPE | INCOMPAT_EXTENTS;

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

    /// Build an image of ext4 that holds a root directory with two entries.
    fn image() -> Vec<u8> {
        let mut image = vec![0u8; BLOCKS as usize * BLOCK_SIZE];

        // The superblock.
        put(&mut image, SB_BLOCK, 1024 + 0x00, &16u32.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x04, &BLOCKS.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x14, &0u32.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x18, &2u32.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x20, &BLOCKS.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x28, &16u32.to_le_bytes());
        put(
            &mut image,
            SB_BLOCK,
            1024 + 0x38,
            &SUPER_MAGIC.to_le_bytes(),
        );
        put(
            &mut image,
            SB_BLOCK,
            1024 + 0x3A,
            &STATE_VALID.to_le_bytes(),
        );
        put(&mut image, SB_BLOCK, 1024 + 0x4C, &1u32.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x58, &256u16.to_le_bytes());
        put(
            &mut image,
            SB_BLOCK,
            1024 + 0x60,
            &TEST_FEATURES.to_le_bytes(),
        );
        put(&mut image, SB_BLOCK, 1024 + 0xFE, &32u16.to_le_bytes());

        // The descriptor of the first group: the table of the inodes is in the
        // block that the tests chose.
        put(
            &mut image,
            GD_BLOCK,
            0x08,
            &(ITABLE_BLOCK as u32).to_le_bytes(),
        );

        // The root inode: a directory with one extent that holds one block.
        let inode = (ROOT_INODE - 1) as usize * 256;
        put(
            &mut image,
            ITABLE_BLOCK,
            inode + 0x00,
            &MODE_DIRECTORY.to_le_bytes(),
        );
        put(
            &mut image,
            ITABLE_BLOCK,
            inode + 0x04,
            &(BLOCK_SIZE as u32).to_le_bytes(),
        );
        put(
            &mut image,
            ITABLE_BLOCK,
            inode + 0x20,
            &FLAGS_EXTENTS.to_le_bytes(),
        );
        // The header of the extents and one extent.
        put(
            &mut image,
            ITABLE_BLOCK,
            inode + 0x28,
            &EXTENT_MAGIC.to_le_bytes(),
        );
        put(&mut image, ITABLE_BLOCK, inode + 0x2A, &1u16.to_le_bytes());
        put(&mut image, ITABLE_BLOCK, inode + 0x2C, &4u16.to_le_bytes());
        put(&mut image, ITABLE_BLOCK, inode + 0x2E, &0u16.to_le_bytes());
        put(&mut image, ITABLE_BLOCK, inode + 0x34, &0u32.to_le_bytes());
        put(&mut image, ITABLE_BLOCK, inode + 0x38, &1u16.to_le_bytes());
        put(
            &mut image,
            ITABLE_BLOCK,
            inode + 0x3C,
            &(ROOT_BLOCK as u32).to_le_bytes(),
        );

        // The directory: the entry of the parent and the entry of a file.
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut block, 12, ROOT_INODE, b"..", 2, 12);
        write_entry(&mut block, 24, 11, b"file", 1, 20);
        // The rest of the block is one free record.
        write_entry(&mut block, 44, 0, b"", 0, BLOCK_SIZE - 44);
        put(&mut image, ROOT_BLOCK, 0, &block);
        image
    }

    /// Read the superblock, the root inode and the directory of an image.
    fn read_root(image: Vec<u8>) -> Result<Vec<DirEntry>, FsError> {
        let mut device = MemoryDevice::new(image);
        let superblock = read_superblock(&mut device)?;
        let inode = read_inode(&mut device, &superblock, ROOT_INODE)?;
        read_directory(&mut device, &superblock, &inode)
    }

    #[test]
    fn indexed_lookup_reads_depth_one_extents_and_checks_leaf_references() {
        let mut bytes = image();
        let mut root = [0; BLOCK_SIZE];
        write_entry(&mut root, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut root, 12, ROOT_INODE, b"..", 2, BLOCK_SIZE - 12);
        root[28] = 1;
        root[29] = 8;
        root[32..34].copy_from_slice(&(((BLOCK_SIZE - 32) / 8) as u16).to_le_bytes());
        root[34..36].copy_from_slice(&1u16.to_le_bytes());
        root[36..40].copy_from_slice(&1u32.to_le_bytes());
        put(&mut bytes, ROOT_BLOCK, 0, &root);
        let mut data = [0; BLOCK_SIZE];
        write_entry(&mut data, 0, 11, b"selected", 1, BLOCK_SIZE);
        put(&mut bytes, ROOT_BLOCK + 1, 0, &data);

        let mut leaf = [0; BLOCK_SIZE];
        leaf[..2].copy_from_slice(&EXTENT_MAGIC.to_le_bytes());
        leaf[2..4].copy_from_slice(&1u16.to_le_bytes());
        leaf[4..6].copy_from_slice(&1u16.to_le_bytes());
        leaf[16..18].copy_from_slice(&2u16.to_le_bytes());
        leaf[20..24].copy_from_slice(&(ROOT_BLOCK as u32).to_le_bytes());
        put(&mut bytes, ROOT_BLOCK + 2, 0, &leaf);
        let mut device = MemoryDevice::new(bytes.clone());
        let sb = read_superblock(&mut device).unwrap();
        let mut inode = read_inode(&mut device, &sb, ROOT_INODE).unwrap();
        inode.flags |= FLAGS_INDEX;
        inode.size = (2 * BLOCK_SIZE) as u64;
        inode.extents[6..8].copy_from_slice(&1u16.to_le_bytes());
        inode.extents[16..20].copy_from_slice(&((ROOT_BLOCK + 2) as u32).to_le_bytes());
        inode.extents[20..24].fill(0);
        assert_eq!(
            lookup_directory_entry(&mut device, &sb, &inode, b"selected"),
            Ok(11)
        );
        assert_eq!(
            lookup_directory_entry(&mut device, &sb, &inode, b".."),
            Ok(ROOT_INODE)
        );
        assert_eq!(
            lookup_directory_entry(&mut device, &sb, &inode, b"absent"),
            Err(FsError::NotFound)
        );

        put(&mut bytes, ROOT_BLOCK, 36, &0u32.to_le_bytes());
        let mut device = MemoryDevice::new(bytes);
        assert_eq!(
            lookup_directory_entry(&mut device, &sb, &inode, b"selected"),
            Err(FsError::Corrupt("indexed directory leaf reference"))
        );
    }

    #[test]
    fn a_clean_image_yields_its_root_directory() {
        let entries = read_root(image()).expect("the image is read");
        let names: Vec<&[u8]> = entries.iter().map(|entry| entry.name()).collect();
        assert_eq!(names, vec![&b"."[..], &b".."[..], &b"file"[..]]);
        assert_eq!(entries[2].inode(), 11);
        assert_eq!(entries[2].file_type(), 1);
        assert_eq!(entries[0].inode(), ROOT_INODE);
    }

    #[test]
    fn statfs_reports_disk_free_counters_and_refuses_out_of_range_values() {
        let mut bytes = image();
        put(&mut bytes, SB_BLOCK, 1024 + 0x0c, &3u32.to_le_bytes());
        put(&mut bytes, SB_BLOCK, 1024 + 0x10, &9u32.to_le_bytes());
        let mut device = MemoryDevice::new(bytes);
        let sb = read_superblock(&mut device).unwrap();
        assert_eq!(sb.free_counts(), Ok((3, 9)));
        let invalid = Superblock {
            free_inodes_count: 17,
            ..sb
        };
        assert_eq!(
            invalid.free_counts(),
            Err(FsError::Corrupt("ext4 free allocation counters"))
        );
    }

    #[test]
    fn the_superblock_keeps_its_geometry_private() {
        let mut device = MemoryDevice::new(image());
        let superblock = read_superblock(&mut device).expect("the superblock is read");
        assert_eq!(superblock.blocks_count(), BLOCKS);
        assert_eq!(superblock.inodes_count(), 16);
        assert_eq!(superblock.inode_size(), 256);
        assert_eq!(superblock.desc_size(), 32);
        assert_eq!(superblock.blocks_per_group(), BLOCKS as u32);
        assert_eq!(superblock.group_count(), 1);
        assert_eq!(superblock.state(), STATE_VALID);
    }

    #[test]
    fn a_wrong_magic_value_is_refused() {
        let mut image = image();
        put(&mut image, SB_BLOCK, 1024 + 0x38, &0x1234u16.to_le_bytes());
        assert_eq!(read_root(image), Err(FsError::BadMagic(0x1234)));
    }

    #[test]
    fn a_dirty_file_system_is_refused() {
        let mut image = image();
        put(
            &mut image,
            SB_BLOCK,
            1024 + 0x3A,
            &STATE_ERROR.to_le_bytes(),
        );
        assert_eq!(read_root(image), Err(FsError::NeedsRecovery));
    }

    #[test]
    fn a_file_system_that_asks_for_a_recovery_is_refused() {
        let mut image = image();
        let features = TEST_FEATURES | INCOMPAT_RECOVER;
        put(&mut image, SB_BLOCK, 1024 + 0x60, &features.to_le_bytes());
        assert_eq!(read_root(image), Err(FsError::NeedsRecovery));
    }

    #[test]
    fn an_unknown_incompatible_feature_is_refused() {
        let mut image = image();
        let features = TEST_FEATURES | 0x0000_4000_0000;
        put(&mut image, SB_BLOCK, 1024 + 0x60, &features.to_le_bytes());
        assert_eq!(
            read_root(image),
            Err(FsError::UnsupportedFeature(0x0000_4000_0000))
        );
    }

    #[test]
    fn a_feature_that_this_stage_does_not_use_is_refused() {
        // The journal of a device, the mapped metadata, the extended
        // attributes, the data of the directories, the seed of the checksums
        // and the folding of the names are all refused.
        for bit in [0x0008u32, 0x0100, 0x0400, 0x1000, 0x2000, 0x0004_0000] {
            let mut image = image();
            let features = TEST_FEATURES | bit;
            put(&mut image, SB_BLOCK, 1024 + 0x60, &features.to_le_bytes());
            assert_eq!(
                read_root(image),
                Err(FsError::UnsupportedFeature(bit)),
                "the feature {bit:#x} was not refused"
            );
        }
    }

    #[test]
    fn a_file_system_without_the_type_of_the_files_is_refused() {
        let mut image = image();
        put(
            &mut image,
            SB_BLOCK,
            1024 + 0x60,
            &(INCOMPAT_EXTENTS).to_le_bytes(),
        );
        assert!(matches!(read_root(image), Err(FsError::Unsupported(_))));
    }

    #[test]
    fn a_block_size_of_a_kilobyte_is_refused() {
        let mut image = image();
        put(&mut image, SB_BLOCK, 1024 + 0x18, &0u32.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Unsupported(_))));
    }

    #[test]
    fn a_size_of_an_inode_of_zero_is_refused() {
        let mut image = image();
        put(&mut image, SB_BLOCK, 1024 + 0x58, &0u16.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Unsupported(_))));
    }

    #[test]
    fn a_size_of_a_group_descriptor_of_one_is_refused() {
        let mut image = image();
        put(&mut image, SB_BLOCK, 1024 + 0xFE, &1u16.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Unsupported(_))));
    }

    #[test]
    fn a_group_without_blocks_is_refused() {
        let mut image = image();
        put(&mut image, SB_BLOCK, 1024 + 0x20, &0u32.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_size_of_a_group_descriptor_of_sixty_four_needs_the_feature_of_the_layout() {
        let mut image = image();
        put(&mut image, SB_BLOCK, 1024 + 0xFE, &64u16.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Unsupported(_))));
    }

    #[test]
    fn a_file_system_that_is_bigger_than_the_device_is_refused() {
        let mut image = image();
        put(
            &mut image,
            SB_BLOCK,
            1024 + 0x04,
            &(BLOCKS * 4).to_le_bytes(),
        );
        assert!(matches!(read_root(image), Err(FsError::OutOfBounds(_))));
    }

    #[test]
    fn a_table_that_lies_outside_of_the_file_system_is_refused() {
        // The file system holds eight blocks, but the table of the inodes
        // starts at the block eight, which is outside of it.
        let mut image = image();
        put(&mut image, SB_BLOCK, 1024 + 0x04, &8u32.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::OutOfBounds(_))));
    }

    #[test]
    fn a_table_of_the_inodes_at_the_first_block_is_refused() {
        let mut image = image();
        put(&mut image, GD_BLOCK, 0x08, &0u32.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::OutOfBounds(_))));
    }

    #[test]
    fn an_inode_outside_of_the_file_system_is_refused() {
        let mut device = MemoryDevice::new(image());
        let superblock = read_superblock(&mut device).expect("the superblock is read");
        assert!(matches!(
            read_inode(&mut device, &superblock, 0),
            Err(FsError::OutOfBounds("the inode"))
        ));
        assert!(matches!(
            read_inode(&mut device, &superblock, superblock.inodes_count() + 1),
            Err(FsError::OutOfBounds("the inode"))
        ));
    }

    #[test]
    fn an_inode_of_another_group_is_read_from_its_own_group() {
        // The image holds two groups of eight blocks each, and the table of
        // the inodes of the second group is in another block.
        let mut image = vec![0u8; BLOCKS as usize * BLOCK_SIZE];
        put(&mut image, SB_BLOCK, 1024 + 0x00, &16u32.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x04, &BLOCKS.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x18, &2u32.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x20, &8u32.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x28, &8u32.to_le_bytes());
        put(
            &mut image,
            SB_BLOCK,
            1024 + 0x38,
            &SUPER_MAGIC.to_le_bytes(),
        );
        put(
            &mut image,
            SB_BLOCK,
            1024 + 0x3A,
            &STATE_VALID.to_le_bytes(),
        );
        put(&mut image, SB_BLOCK, 1024 + 0x4C, &1u32.to_le_bytes());
        put(&mut image, SB_BLOCK, 1024 + 0x58, &256u16.to_le_bytes());
        put(
            &mut image,
            SB_BLOCK,
            1024 + 0x60,
            &TEST_FEATURES.to_le_bytes(),
        );
        put(&mut image, SB_BLOCK, 1024 + 0xFE, &32u16.to_le_bytes());
        // The first group holds the inodes 1 to 8, the second one the inodes
        // 9 to 16. The descriptor of the second group lies behind the one of
        // the first group in the same block.
        put(&mut image, GD_BLOCK, 0x08, &8u32.to_le_bytes());
        put(&mut image, GD_BLOCK, 32 + 0x08, &16u32.to_le_bytes());
        // The inode 12 lies in the second group.
        let inode = (12 - 9) as usize * 256;
        put(&mut image, 16, inode + 0x00, &0o100644u16.to_le_bytes());
        put(&mut image, 16, inode + 0x04, &7u32.to_le_bytes());

        let mut device = MemoryDevice::new(image);
        let superblock = read_superblock(&mut device).expect("the superblock is read");
        assert_eq!(superblock.group_count(), 8);
        let inode = read_inode(&mut device, &superblock, 12).expect("the inode is read");
        assert_eq!(inode.number(), 12);
        assert_eq!(inode.size(), 7);
        assert!(!inode.is_directory());
    }

    #[test]
    fn a_root_that_is_not_a_directory_is_refused() {
        let mut image = image();
        let inode = (ROOT_INODE - 1) as usize * 256;
        put(
            &mut image,
            ITABLE_BLOCK,
            inode + 0x00,
            &0o100644u16.to_le_bytes(),
        );
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_root_without_extents_is_refused() {
        let mut image = image();
        let inode = (ROOT_INODE - 1) as usize * 256;
        put(&mut image, ITABLE_BLOCK, inode + 0x20, &0u32.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Unsupported(_))));
    }

    #[test]
    fn a_root_with_a_map_of_blocks_is_refused() {
        let mut image = image();
        let inode = (ROOT_INODE - 1) as usize * 256;
        put(
            &mut image,
            ITABLE_BLOCK,
            inode + 0x20,
            &(FLAGS_EXTENTS | FLAGS_INDEX).to_le_bytes(),
        );
        assert!(matches!(read_root(image), Err(FsError::Unsupported(_))));
    }

    #[test]
    fn a_broken_header_of_the_extents_is_refused() {
        let mut image = image();
        let inode = (ROOT_INODE - 1) as usize * 256;
        put(&mut image, ITABLE_BLOCK, inode + 0x28, &0u16.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_maximum_of_the_extents_that_does_not_fit_is_refused() {
        let mut image = image();
        let inode = (ROOT_INODE - 1) as usize * 256;
        put(&mut image, ITABLE_BLOCK, inode + 0x2C, &5u16.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn more_extents_than_the_maximum_is_refused() {
        let mut image = image();
        let inode = (ROOT_INODE - 1) as usize * 256;
        put(&mut image, ITABLE_BLOCK, inode + 0x2A, &3u16.to_le_bytes());
        put(&mut image, ITABLE_BLOCK, inode + 0x2C, &2u16.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn an_extent_with_a_depth_is_refused() {
        let mut image = image();
        let inode = (ROOT_INODE - 1) as usize * 256;
        put(&mut image, ITABLE_BLOCK, inode + 0x2E, &1u16.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Unsupported(_))));
    }

    #[test]
    fn an_extent_that_is_not_initialized_is_refused() {
        let mut image = image();
        let inode = (ROOT_INODE - 1) as usize * 256;
        // A length that is larger than the mark is an extent that is not
        // initialized.
        put(
            &mut image,
            ITABLE_BLOCK,
            inode + 0x38,
            &(EXTENT_INIT_MAX + 1).to_le_bytes(),
        );
        assert!(matches!(read_root(image), Err(FsError::Unsupported(_))));
    }

    #[test]
    fn the_mark_of_the_length_is_an_initialized_extent() {
        let mut image = image();
        let inode = (ROOT_INODE - 1) as usize * 256;
        // The value of the mark itself is an extent of 32768 blocks that is
        // initialized. The extent does not fit into the file system, so the
        // reader refuses it for the size and not for the mark.
        put(
            &mut image,
            ITABLE_BLOCK,
            inode + 0x38,
            &EXTENT_INIT_MAX.to_le_bytes(),
        );
        assert!(matches!(read_root(image), Err(FsError::OutOfBounds(_))));
    }

    #[test]
    fn an_extent_outside_of_the_file_system_is_refused() {
        let mut image = image();
        let inode = (ROOT_INODE - 1) as usize * 256;
        put(
            &mut image,
            ITABLE_BLOCK,
            inode + 0x3C,
            &(BLOCKS as u32 + 16).to_le_bytes(),
        );
        assert!(matches!(read_root(image), Err(FsError::OutOfBounds(_))));
    }

    #[test]
    fn a_hole_in_the_directory_is_refused() {
        let mut image = image();
        let inode = (ROOT_INODE - 1) as usize * 256;
        // The extent starts at the second logical block: the first one is a
        // hole.
        put(&mut image, ITABLE_BLOCK, inode + 0x34, &1u32.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Unsupported(_))));
    }

    #[test]
    fn a_record_without_a_length_is_refused() {
        let mut image = image();
        put(&mut image, ROOT_BLOCK, 24 + 4, &0u16.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_record_that_crosses_a_block_is_refused() {
        let mut image = image();
        put(&mut image, ROOT_BLOCK, 24 + 4, &4090u16.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_record_with_a_long_name_is_refused() {
        let mut image = image();
        put(&mut image, ROOT_BLOCK, 24 + 6, &[200u8]);
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_record_that_does_not_cover_the_block_is_refused() {
        let mut image = image();
        // The last record of the block ends before the end of the block.
        put(&mut image, ROOT_BLOCK, 44 + 4, &16u16.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn an_empty_tail_is_refused() {
        let mut image = image();
        // The tail of the block is empty: no record holds a length.
        for offset in 44..BLOCK_SIZE {
            put(&mut image, ROOT_BLOCK, offset, &[0u8]);
        }
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    /// Declare the checksums of the metadata in an image.
    fn with_checksums(image: &mut Vec<u8>) {
        put(
            image,
            SB_BLOCK,
            1024 + 0x64,
            &RO_COMPAT_METADATA_CSUM.to_le_bytes(),
        );
    }

    #[test]
    fn the_record_of_the_checksums_is_not_a_file() {
        let mut image = image();
        with_checksums(&mut image);
        // The tail of the last block is the record of the checksums: it has
        // no inode, no name and the type `0xde`.
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut block, 12, ROOT_INODE, b"..", 2, 12);
        write_entry(&mut block, 24, 11, b"file", 1, BLOCK_SIZE - 24 - 12);
        write_entry(&mut block, BLOCK_SIZE - 12, 0, b"", DIR_ENTRY_TAIL_TYPE, 12);
        put(&mut image, ROOT_BLOCK, 0, &block);
        let entries = read_root(image).expect("the image is read");
        let names: Vec<&[u8]> = entries.iter().map(|entry| entry.name()).collect();
        assert_eq!(names, vec![&b"."[..], &b".."[..], &b"file"[..]]);
    }

    #[test]
    fn a_free_record_at_the_end_of_a_directory_with_checksums_is_refused() {
        let mut image = image();
        with_checksums(&mut image);
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut block, 12, ROOT_INODE, b"..", 2, 12);
        write_entry(&mut block, 24, 11, b"file", 1, BLOCK_SIZE - 24 - 12);
        // The last block of a directory with checksums ends with the record
        // of the checksums and not with a free record.
        write_entry(&mut block, BLOCK_SIZE - 12, 0, b"", 0, 12);
        put(&mut image, ROOT_BLOCK, 0, &block);
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn the_record_of_the_checksums_without_the_checksums_is_an_unused_record() {
        let mut image = image();
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut block, 12, ROOT_INODE, b"..", 2, 12);
        write_entry(&mut block, 24, 11, b"file", 1, BLOCK_SIZE - 24 - 12);
        // The directory has no checksums, so the record is only a record that
        // is not used. It is skipped and it is not a file.
        write_entry(&mut block, BLOCK_SIZE - 12, 0, b"", DIR_ENTRY_TAIL_TYPE, 12);
        put(&mut image, ROOT_BLOCK, 0, &block);
        let entries = read_root(image).expect("the image is read");
        let names: Vec<&[u8]> = entries.iter().map(|entry| entry.name()).collect();
        assert_eq!(names, vec![&b"."[..], &b".."[..], &b"file"[..]]);
    }

    /// Build an image whose root directory holds two blocks.
    fn two_block_image() -> Vec<u8> {
        let mut image = image();
        with_checksums(&mut image);
        // The root inode holds two blocks.
        let inode = (ROOT_INODE - 1) as usize * 256;
        put(
            &mut image,
            ITABLE_BLOCK,
            inode + 0x04,
            &((2 * BLOCK_SIZE) as u32).to_le_bytes(),
        );
        // The extent holds the two blocks.
        put(&mut image, ITABLE_BLOCK, inode + 0x38, &2u16.to_le_bytes());
        // Every block of the directory ends with the record of the checksums.
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut block, 12, ROOT_INODE, b"..", 2, 12);
        write_entry(&mut block, 24, 11, b"first", 1, BLOCK_SIZE - 24 - 12);
        write_entry(&mut block, BLOCK_SIZE - 12, 0, b"", DIR_ENTRY_TAIL_TYPE, 12);
        put(&mut image, ROOT_BLOCK, 0, &block);
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, 12, b"second", 1, BLOCK_SIZE - 12);
        write_entry(&mut block, BLOCK_SIZE - 12, 0, b"", DIR_ENTRY_TAIL_TYPE, 12);
        put(&mut image, ROOT_BLOCK + 1, 0, &block);
        image
    }

    #[test]
    fn every_block_of_a_directory_with_checksums_ends_with_the_record() {
        let entries = read_root(two_block_image()).expect("the image is read");
        let names: Vec<&[u8]> = entries.iter().map(|entry| entry.name()).collect();
        assert_eq!(
            names,
            vec![&b"."[..], &b".."[..], &b"first"[..], &b"second"[..]]
        );
    }

    #[test]
    fn the_layout_of_the_extents_of_the_root_is_reported() {
        let mut device = MemoryDevice::new(two_block_image());
        let superblock = read_superblock(&mut device).expect("the superblock is read");
        let inode = read_inode(&mut device, &superblock, ROOT_INODE).expect("the inode is read");
        let layout = extent_layout(&mut device, &superblock, &inode).expect("the layout is read");
        assert_eq!(layout.count, 1);
        assert_eq!(layout.depth, 0);
        assert_eq!(layout.blocks, 2);
    }

    #[test]
    fn a_record_of_the_checksums_that_is_not_at_the_end_of_the_block_is_refused() {
        let mut image = two_block_image();
        // The last twelve bytes of the block hold something else than the
        // record of the checksums.
        put(
            &mut image,
            ROOT_BLOCK + 1,
            BLOCK_SIZE - 12,
            &1u32.to_le_bytes(),
        );
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_record_of_the_checksums_with_a_wrong_type_is_refused() {
        let mut image = two_block_image();
        // The type of the record of the checksums is not the one of the
        // format.
        put(&mut image, ROOT_BLOCK + 1, BLOCK_SIZE - 5, &[0u8]);
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn an_unused_record_with_an_old_name_and_type_is_skipped() {
        let mut image = image();
        with_checksums(&mut image);
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut block, 12, ROOT_INODE, b"..", 2, 12);
        write_entry(&mut block, 24, 11, b"file", 1, 20);
        // A record that is not used lies inside of the block and keeps the
        // name and the type that the disk holds.
        write_entry(&mut block, 44, 0, b"old", 7, BLOCK_SIZE - 44 - 12);
        write_entry(&mut block, BLOCK_SIZE - 12, 0, b"", DIR_ENTRY_TAIL_TYPE, 12);
        put(&mut image, ROOT_BLOCK, 0, &block);
        let entries = read_root(image).expect("the image is read");
        let names: Vec<&[u8]> = entries.iter().map(|entry| entry.name()).collect();
        assert_eq!(names, vec![&b"."[..], &b".."[..], &b"file"[..]]);
    }

    #[test]
    fn an_unused_record_without_a_length_is_refused() {
        let mut image = image();
        with_checksums(&mut image);
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut block, 12, ROOT_INODE, b"..", 2, 12);
        write_entry(&mut block, 24, 11, b"file", 1, 20);
        // The record that is not used has no length.
        put(&mut image, ROOT_BLOCK, 44 + 4, &0u16.to_le_bytes());
        put(&mut image, ROOT_BLOCK, 0, &block);
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn an_unused_record_that_crosses_the_block_is_refused() {
        let mut image = image();
        with_checksums(&mut image);
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut block, 12, ROOT_INODE, b"..", 2, 12);
        write_entry(&mut block, 24, 11, b"file", 1, 20);
        // The record that is not used reaches over the end of the block.
        write_entry(&mut block, 44, 0, b"", 0, BLOCK_SIZE - 40);
        write_entry(&mut block, BLOCK_SIZE - 12, 0, b"", DIR_ENTRY_TAIL_TYPE, 12);
        put(&mut image, ROOT_BLOCK, 0, &block);
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_record_that_crosses_the_record_of_the_checksums_is_refused() {
        let mut image = image();
        with_checksums(&mut image);
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut block, 12, ROOT_INODE, b"..", 2, 12);
        // The record of the file reaches over the twelve bytes of the record
        // of the checksums.
        write_entry(&mut block, 24, 11, b"file", 1, BLOCK_SIZE - 24);
        write_entry(&mut block, BLOCK_SIZE - 12, 0, b"", DIR_ENTRY_TAIL_TYPE, 12);
        put(&mut image, ROOT_BLOCK, 0, &block);
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn an_unused_record_that_crosses_the_record_of_the_checksums_is_refused() {
        let mut image = image();
        with_checksums(&mut image);
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut block, 12, ROOT_INODE, b"..", 2, 12);
        write_entry(&mut block, 24, 11, b"file", 1, 20);
        // The record that is not used reaches over the twelve bytes of the
        // record of the checksums.
        write_entry(&mut block, 44, 0, b"", 0, BLOCK_SIZE - 44);
        write_entry(&mut block, BLOCK_SIZE - 12, 0, b"", DIR_ENTRY_TAIL_TYPE, 12);
        put(&mut image, ROOT_BLOCK, 0, &block);
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_directory_with_checksums_that_stops_before_the_record_of_the_checksums_is_refused() {
        let mut image = image();
        with_checksums(&mut image);
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut block, 12, ROOT_INODE, b"..", 2, 12);
        write_entry(&mut block, 24, 11, b"file", 1, 20);
        // The records of the data stop before the record of the checksums.
        write_entry(&mut block, 44, 0, b"", 0, 20);
        write_entry(&mut block, BLOCK_SIZE - 12, 0, b"", DIR_ENTRY_TAIL_TYPE, 12);
        put(&mut image, ROOT_BLOCK, 0, &block);
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_file_of_an_unknown_type_is_accepted() {
        let mut image = image();
        with_checksums(&mut image);
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut block, 12, ROOT_INODE, b"..", 2, 12);
        // The type of the file is unknown.
        write_entry(&mut block, 24, 11, b"file", 0, BLOCK_SIZE - 24 - 12);
        write_entry(&mut block, BLOCK_SIZE - 12, 0, b"", DIR_ENTRY_TAIL_TYPE, 12);
        put(&mut image, ROOT_BLOCK, 0, &block);
        let entries = read_root(image).expect("the image is read");
        assert_eq!(entries[2].file_type(), 0);
    }

    #[test]
    fn a_record_with_an_inode_outside_of_the_file_system_is_refused() {
        let mut image = image();
        put(&mut image, ROOT_BLOCK, 24, &999u32.to_le_bytes());
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_record_without_a_name_is_refused() {
        let mut image = image();
        put(&mut image, ROOT_BLOCK, 24 + 6, &[0u8]);
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_name_with_a_slash_is_refused() {
        let mut image = image();
        put(&mut image, ROOT_BLOCK, 24 + 8, &[b'/']);
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_name_with_a_zero_is_refused() {
        let mut image = image();
        put(&mut image, ROOT_BLOCK, 24 + 8, &[0u8]);
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn a_type_of_a_file_that_is_not_known_is_refused() {
        let mut image = image();
        put(&mut image, ROOT_BLOCK, 24 + 7, &[9u8]);
        assert!(matches!(read_root(image), Err(FsError::Corrupt(_))));
    }

    #[test]
    fn only_regular_files_use_high_size_without_largedir() {
        let mut raw = [0u8; 128];
        raw[..2].copy_from_slice(&0o040755u16.to_le_bytes());
        raw[4..8].copy_from_slice(&4096u32.to_le_bytes());
        raw[0x6c..0x70].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(inode_size(&Reader::new(&raw)).unwrap(), 4096);
        raw[..2].copy_from_slice(&0o100644u16.to_le_bytes());
        assert_eq!(inode_size(&Reader::new(&raw)).unwrap(), (3u64 << 32) | 4096);
    }

    #[test]
    fn metadata_keeps_high_ids_sector_units_and_extra_time_epochs() {
        let mut device = MemoryDevice { data: image() };
        let mut sb = read_superblock(&mut device).unwrap();
        sb.feature_ro_compat |= 8;
        let mut raw = [0u8; 256];
        let mut set =
            |offset: usize, bytes: &[u8]| raw[offset..offset + bytes.len()].copy_from_slice(bytes);
        set(0, &0o100640u16.to_le_bytes());
        set(2, &1u16.to_le_bytes());
        set(0x78, &2u16.to_le_bytes());
        set(0x18, &3u16.to_le_bytes());
        set(0x7a, &4u16.to_le_bytes());
        set(0x1a, &7u16.to_le_bytes());
        set(4, &123u32.to_le_bytes());
        set(0x1c, &9u32.to_le_bytes());
        set(0x74, &1u16.to_le_bytes());
        set(0x20, &0x40000u32.to_le_bytes());
        set(0x80, &16u16.to_le_bytes());
        set(8, &0x80000001u32.to_le_bytes());
        set(0x8c, &((444444444u32 << 2) | 1).to_le_bytes());
        set(0x10, &u32::MAX.to_le_bytes());
        let meta = inode_metadata(&Reader::new(&raw), &sb, 12).unwrap();
        assert_eq!((meta.inode, meta.mode, meta.links), (12, 0o100640, 7));
        assert_eq!((meta.uid, meta.gid, meta.size), (131073, 262147, 123));
        assert_eq!(meta.blocks_512, ((1u64 << 32) | 9) * 8);
        assert_eq!(
            meta.atime,
            Timestamp {
                seconds: 2147483649,
                nanoseconds: 444444444
            }
        );
        assert_eq!(meta.mtime.seconds, -1);
        // The same high word is reserved without the feature; a huge flag
        // without its feature is refused rather than changing sector units.
        sb.feature_ro_compat &= !8;
        assert!(matches!(
            inode_metadata(&Reader::new(&raw), &sb, 12),
            Err(FsError::Corrupt(_))
        ));
        raw[0x20..0x24].fill(0);
        assert_eq!(
            inode_metadata(&Reader::new(&raw), &sb, 12)
                .unwrap()
                .blocks_512,
            9
        );
    }

    #[test]
    fn metadata_rejects_bad_extension_but_ignores_unadvertised_tail_bytes() {
        let mut device = MemoryDevice { data: image() };
        let mut sb = read_superblock(&mut device).unwrap();
        let mut raw = [0u8; 256];
        raw[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        raw[0x8c..0x90].copy_from_slice(&u32::MAX.to_le_bytes());
        let meta = inode_metadata(&Reader::new(&raw), &sb, 2).unwrap();
        assert_eq!(
            meta.atime,
            Timestamp {
                seconds: -1,
                nanoseconds: 0
            }
        );
        raw[0x80..0x82].copy_from_slice(&16u16.to_le_bytes());
        assert!(matches!(
            inode_metadata(&Reader::new(&raw), &sb, 2),
            Err(FsError::Corrupt(_))
        ));
        raw[0x80..0x82].copy_from_slice(&129u16.to_le_bytes());
        assert!(matches!(
            inode_metadata(&Reader::new(&raw), &sb, 2),
            Err(FsError::Corrupt(_))
        ));
        raw[0x80..0x82].fill(0);
        sb.creator_os = 1;
        assert!(matches!(
            inode_metadata(&Reader::new(&raw), &sb, 2),
            Err(FsError::Unsupported(_))
        ));
        sb.creator_os = 0;
        sb.inode_size = 128;
        assert_eq!(
            inode_metadata(&Reader::new(&raw[..128]), &sb, 2)
                .unwrap()
                .atime
                .seconds,
            -1
        );
    }

    #[test]
    fn a_free_record_is_skipped() {
        let mut image = image();
        // The entry of the file becomes a free record that fills the rest of
        // the block.
        let mut block = [0u8; BLOCK_SIZE];
        write_entry(&mut block, 0, ROOT_INODE, b".", 2, 12);
        write_entry(&mut block, 12, ROOT_INODE, b"..", 2, 12);
        write_entry(&mut block, 24, 0, b"", 0, BLOCK_SIZE - 24);
        put(&mut image, ROOT_BLOCK, 0, &block);
        let entries = read_root(image).expect("the image is read");
        let names: Vec<&[u8]> = entries.iter().map(|entry| entry.name()).collect();
        assert_eq!(names, vec![&b"."[..], &b".."[..]]);
    }
}
