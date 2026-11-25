//! The probe of the files of a file system of ext4.
//!
//! The probe takes the block device of the platform over, opens the volume of
//! the file system that the device holds and reads a file of it through the
//! generic path lookup and the generic read of a regular file. It reads only:
//! the driver has no interface to write, and the probe never asks for a
//! sector that lies outside of the device.
//!
//! The bytes of the file are printed as the bytes of the disk, so that the
//! host can compare them with the file that the host put into the image. The
//! probe knows nothing about the bytes that it is going to read: it prints
//! what the volume gives it.
//!
//! The device of the platform is found here again instead of being shared with
//! the probe of the root directory: the two probes take the device over, so
//! that only one of them is built into a kernel.

use core::fmt;

use virtio_drivers::device::blk::SECTOR_SIZE;

use gensokyo::boot::BootInfo;
use gensokyo::fs::ext4_file::{Node, ReadOnlyVolume};
use gensokyo::fs::ext4_ro::{BlockRead, FsError, Superblock, BLOCK_SIZE, SECTORS_PER_BLOCK};
#[cfg(target_arch = "riscv64")]
use gensokyo::mm::paging::PageError;

use crate::arch::block::{BlockDevice, BlockError};
#[cfg(target_arch = "riscv64")]
use crate::arch::virtio;
use crate::paging::KernelPaging;

/// The directory of the image that the probe reads.
const DIRECTORY: &[u8] = b"/subdir";

/// The file of the image that the probe reads.
const FILE: &[u8] = b"/subdir/data.bin";

/// The empty file of the image.
const EMPTY: &[u8] = b"/subdir/empty.bin";

/// The directory in the directory of the image.
const NESTED: &[u8] = b"/subdir/nested";

/// The file in the nested directory of the image.
const INNER: &[u8] = b"/subdir/nested/inner.bin";

/// The symbolic link of the image.
const LINK: &[u8] = b"/subdir/link";

/// The number of the bytes that one read of the probe asks for.
const READ_SIZE: usize = BLOCK_SIZE;

/// The byte that fills the buffer of a read before the read.
const FILL: u8 = 0xA5;

/// Why the probe did not succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeFailure {
    /// The window of a slot could not be mapped.
    #[cfg(target_arch = "riscv64")]
    MappingFailed {
        /// The address of the slot.
        address: usize,
    },
    /// A slot answered with a magic value that is not the magic value of the
    /// transport.
    #[cfg(target_arch = "riscv64")]
    UnexpectedMagic {
        /// The address of the slot.
        address: usize,
        /// The value that the slot answered with.
        magic: u32,
    },
    /// More than one slot holds a block device.
    MoreThanOneBlock,
    /// A slot holds a device of a transport that this kernel does not drive.
    #[cfg(target_arch = "riscv64")]
    UnsupportedTransport {
        /// The address of the slot.
        address: usize,
        /// The version of the transport that the device reported.
        version: u32,
    },
    /// The device could not be taken over.
    OpenFailed {
        /// The reason of the failure.
        error: BlockError,
    },
    /// There is no block device behind a slot of the platform.
    NoDevice,
    /// The format of the file system could not be read.
    Format(FsError),
}

impl fmt::Display for ProbeFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            #[cfg(target_arch = "riscv64")]
            Self::MappingFailed { address } => {
                write!(
                    formatter,
                    "the window of the slot at {address:#x} could not be mapped"
                )
            }
            #[cfg(target_arch = "riscv64")]
            Self::UnexpectedMagic { address, magic } => write!(
                formatter,
                "the slot at {address:#x} answered with the magic value {magic:#x}"
            ),
            Self::MoreThanOneBlock => write!(
                formatter,
                "more than one slot of the platform holds a block device"
            ),
            #[cfg(target_arch = "riscv64")]
            Self::UnsupportedTransport { address, version } => write!(
                formatter,
                "the slot at {address:#x} holds a device of the transport version {version}"
            ),
            Self::OpenFailed { error } => {
                write!(formatter, "the device could not be taken over: {error:?}")
            }
            Self::NoDevice => {
                write!(formatter, "no block device behind a slot of the platform")
            }
            Self::Format(error) => write!(formatter, "the format could not be read: {error}"),
        }
    }
}

/// The block device of the platform, seen as a device of blocks.
///
/// The driver of the platform reads one sector at a time, so a block of the
/// file system is eight requests of the driver.
struct SectorDevice {
    /// The driver of the platform.
    device: BlockDevice,
}

impl BlockRead for SectorDevice {
    fn block_count(&self) -> u64 {
        self.device.capacity() / SECTORS_PER_BLOCK
    }

    fn read_block(&mut self, block: u64, out: &mut [u8; BLOCK_SIZE]) -> Result<(), FsError> {
        let first = block
            .checked_mul(SECTORS_PER_BLOCK)
            .ok_or(FsError::Overflow)?;
        for index in 0..SECTORS_PER_BLOCK {
            let sector = first + index;
            let start = index as usize * SECTOR_SIZE;
            self.device
                .read_sector(sector, &mut out[start..start + SECTOR_SIZE])
                .map_err(|_| FsError::IoError)?;
        }
        Ok(())
    }
}

/// The bytes of a buffer as a string of hexadecimal digits.
fn hexadecimal(bytes: &[u8]) -> alloc::string::String {
    use alloc::format;
    use alloc::string::String;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

/// A short and stable name of an error of the format.
fn error_code(error: FsError) -> alloc::string::String {
    use alloc::format;
    use alloc::string::String;
    match error {
        FsError::NotFound => String::from("not found"),
        FsError::NotDirectory => String::from("not a directory"),
        FsError::IsDirectory => String::from("is a directory"),
        FsError::InvalidPath(what) => format!("invalid path: {what}"),
        FsError::Unsupported(what) => format!("unsupported: {what}"),
        other => format!("{other}"),
    }
}

/// Find the block device behind a slot of the platform.
#[cfg(target_arch = "riscv64")]
fn find_device(kernel: &mut KernelPaging<'_, '_>, info: &BootInfo) -> Result<usize, ProbeFailure> {
    let mut address = None;
    for candidate in info.virtio_mmio.as_slice() {
        if !virtio::is_platform_slot(candidate.address, candidate.size) {
            continue;
        }
        match kernel.map_device(candidate.address, candidate.size) {
            Ok(()) => {}
            Err(PageError::AlreadyMapped) => {}
            Err(_) => {
                return Err(ProbeFailure::MappingFailed {
                    address: candidate.address,
                })
            }
        }
        // SAFETY: the slot was just mapped as a device window of the kernel
        // half, so the four registers are mapped, aligned and belong to the
        // device.
        let identity = unsafe { virtio::read_identity(candidate.address) };
        if identity.magic != virtio::MAGIC {
            return Err(ProbeFailure::UnexpectedMagic {
                address: candidate.address,
                magic: identity.magic,
            });
        }
        if !identity.present() || !identity.is_block() {
            continue;
        }
        if identity.version != virtio::VERSION_LEGACY {
            return Err(ProbeFailure::UnsupportedTransport {
                address: candidate.address,
                version: identity.version,
            });
        }
        if address.is_some() {
            return Err(ProbeFailure::MoreThanOneBlock);
        }
        address = Some(candidate.address);
    }
    address.ok_or(ProbeFailure::NoDevice)
}

#[cfg(target_arch = "riscv64")]
fn open_platform_device(
    kernel: &mut KernelPaging<'_, '_>,
    info: &BootInfo,
) -> Result<BlockDevice, ProbeFailure> {
    let address = find_device(kernel, info)?;
    crate::println!("Gensokyo: ext4 file probe: the block device is at {address:#x}");
    // SAFETY: the slot is mapped as a device window of the kernel half, and
    // the device behind it answered with the identity of a block device of
    // the legacy transport.
    unsafe { BlockDevice::open(address) }.map_err(|error| ProbeFailure::OpenFailed { error })
}

#[cfg(target_arch = "loongarch64")]
fn open_platform_device(
    kernel: &mut KernelPaging<'_, '_>,
    info: &BootInfo,
) -> Result<BlockDevice, ProbeFailure> {
    let device = BlockDevice::open(kernel, info).map_err(|error| match error {
        BlockError::NoDevice => ProbeFailure::NoDevice,
        BlockError::MoreThanOneBlock => ProbeFailure::MoreThanOneBlock,
        other => ProbeFailure::OpenFailed { error: other },
    })?;
    let (bus, dev, func) = device.bdf();
    let (bar, pa, size) = device.primary_bar();
    crate::println!(
        "Gensokyo: ext4 file probe: the block device is at pci {bus:02x}:{dev:02x}.{func} (bar{bar}={pa:#x} size={size:#x})"
    );
    Ok(device)
}

/// Report the superblock of the file system.
fn report_superblock(superblock: &Superblock) {
    crate::println!(
        "Gensokyo: ext4 file probe: the superblock: magic=0x{:04x} block_size={} blocks={} inodes={} first_data_block={} blocks_per_group={} inodes_per_group={} inode_size={} desc_size={} state={} groups={}",
        superblock.magic(),
        superblock.block_size(),
        superblock.blocks_count(),
        superblock.inodes_count(),
        superblock.first_data_block(),
        superblock.blocks_per_group(),
        superblock.inodes_per_group(),
        superblock.inode_size(),
        superblock.desc_size(),
        superblock.state(),
        superblock.group_count(),
    );
    crate::println!(
        "Gensokyo: ext4 file probe: the features: compat=0x{:08x} incompat=0x{:08x} ro_compat=0x{:08x} metadata_csum={} integrity_verified=0",
        superblock.feature_compat(),
        superblock.feature_incompat(),
        superblock.feature_ro_compat(),
        u8::from(superblock.declares_metadata_csum()),
    );
}

/// Read the bytes of a file at an offset and report them.
///
/// The buffer is filled with a byte that the read must not touch behind the
/// bytes that it returns, so that the report proves that the reader leaves
/// the rest of the buffer alone.
fn read_and_report(
    volume: &mut ReadOnlyVolume<SectorDevice>,
    node: &Node,
    offset: u64,
    length: usize,
    label: &str,
    index: Option<usize>,
) -> Result<usize, FsError> {
    let mut buffer = [FILL; READ_SIZE];
    let read = volume.read_at(node, offset, &mut buffer[..length])?;
    let unchanged = buffer[read..].iter().all(|byte| *byte == FILL);
    let remainder = if unchanged { "unchanged" } else { "changed" };
    match index {
        Some(index) => crate::println!(
            "Gensokyo: ext4 file probe: chunk {index}: offset={offset} length={read} remainder={remainder} hex={}",
            hexadecimal(&buffer[..read])
        ),
        None => crate::println!(
            "Gensokyo: ext4 file probe: {label}: offset={offset} length={read} remainder={remainder} hex={}",
            hexadecimal(&buffer[..read])
        ),
    }
    Ok(read)
}

/// Report the error of a lookup or of a read.
fn report_error(label: &str, error: FsError) {
    crate::println!(
        "Gensokyo: ext4 file probe: {label}: error={}",
        error_code(error)
    );
}

/// Read the files of the file system of the block device of the platform.
pub fn run(kernel: &mut KernelPaging<'_, '_>, info: &BootInfo) -> Result<(), ProbeFailure> {
    let device = open_platform_device(kernel, info)?;
    crate::println!(
        "Gensokyo: ext4 file probe: the capacity is {} sector(s), the device is {}",
        device.capacity(),
        if device.readonly() {
            "read only"
        } else {
            "writable"
        }
    );

    let mut volume = ReadOnlyVolume::open(SectorDevice { device }).map_err(ProbeFailure::Format)?;
    report_superblock(volume.superblock());

    // The root directory and the extents of its inode.
    let root = volume.root().map_err(ProbeFailure::Format)?;
    crate::println!(
        "Gensokyo: ext4 file probe: the root inode: number={} mode=0x{:04x} is_directory={} size={}",
        root.number(),
        root.mode(),
        u8::from(root.is_directory()),
        root.size()
    );
    let layout = volume.extent_layout(&root).map_err(ProbeFailure::Format)?;
    crate::println!(
        "Gensokyo: ext4 file probe: the extents of the root inode: count={} depth={} blocks={}",
        layout.count,
        layout.depth,
        layout.blocks
    );

    // The directory of the file.
    let directory = volume.lookup(DIRECTORY).map_err(ProbeFailure::Format)?;
    crate::println!(
        "Gensokyo: ext4 file probe: the directory /subdir: inode={} mode=0x{:04x} size={}",
        directory.number(),
        directory.mode(),
        directory.size()
    );

    // The file itself, read from the first byte to the end.
    let file = volume.lookup(FILE).map_err(ProbeFailure::Format)?;
    crate::println!(
        "Gensokyo: ext4 file probe: the file /subdir/data.bin: inode={} mode=0x{:04x} size={}",
        file.number(),
        file.mode(),
        file.size()
    );
    let mut offset = 0u64;
    let mut index = 0usize;
    while offset < file.size() {
        let read = read_and_report(&mut volume, &file, offset, READ_SIZE, "chunk", Some(index))
            .map_err(ProbeFailure::Format)?;
        if read == 0 {
            break;
        }
        offset += read as u64;
        index += 1;
    }

    // A read that crosses the end of a block.
    let read = read_and_report(&mut volume, &file, 4095, 16, "the crossing", None)
        .map_err(ProbeFailure::Format)?;
    if read != 16 {
        return Err(ProbeFailure::Format(FsError::Corrupt(
            "a read that crosses a block",
        )));
    }

    // A read at the end of the file and a read behind the end of the file.
    let tail = file.size().saturating_sub(10);
    let read = read_and_report(&mut volume, &file, tail, 64, "the tail", None)
        .map_err(ProbeFailure::Format)?;
    if read != 10 {
        return Err(ProbeFailure::Format(FsError::Corrupt(
            "a read at the end of a file",
        )));
    }
    read_and_report(&mut volume, &file, file.size(), 64, "the end", None)
        .map_err(ProbeFailure::Format)?;
    read_and_report(
        &mut volume,
        &file,
        file.size() + 4096,
        64,
        "the past the end",
        None,
    )
    .map_err(ProbeFailure::Format)?;

    // The directory in the directory of the file, and the file in it.
    let nested = volume.lookup(NESTED).map_err(ProbeFailure::Format)?;
    crate::println!(
        "Gensokyo: ext4 file probe: the nested directory /subdir/nested: inode={} mode=0x{:04x} size={}",
        nested.number(),
        nested.mode(),
        nested.size()
    );
    let inner = volume.lookup(INNER).map_err(ProbeFailure::Format)?;
    crate::println!(
        "Gensokyo: ext4 file probe: the file /subdir/nested/inner.bin: inode={} mode=0x{:04x} size={}",
        inner.number(),
        inner.mode(),
        inner.size()
    );

    // The parent of the directory of the file, named by a path.
    let up = volume
        .lookup(b"/subdir/nested/../data.bin")
        .map_err(ProbeFailure::Format)?;
    crate::println!(
        "Gensokyo: ext4 file probe: the file /subdir/nested/../data.bin: inode={} mode=0x{:04x} size={}",
        up.number(),
        up.mode(),
        up.size()
    );

    // The current directory in the middle of a path.
    let dot = volume
        .lookup(b"/subdir/./data.bin")
        .map_err(ProbeFailure::Format)?;
    crate::println!(
        "Gensokyo: ext4 file probe: the file /subdir/./data.bin: inode={} mode=0x{:04x} size={}",
        dot.number(),
        dot.mode(),
        dot.size()
    );

    // The empty file.
    let empty = volume.lookup(EMPTY).map_err(ProbeFailure::Format)?;
    crate::println!(
        "Gensokyo: ext4 file probe: the empty file: inode={} mode=0x{:04x} size={}",
        empty.number(),
        empty.mode(),
        empty.size()
    );
    read_and_report(&mut volume, &empty, 0, 64, "the empty file", None)
        .map_err(ProbeFailure::Format)?;

    // The paths and the reads that have to fail.
    match volume.lookup(b"/missing") {
        Ok(_) => {
            return Err(ProbeFailure::Format(FsError::NotFound));
        }
        Err(error) => report_error("the missing path", error),
    }
    match volume.lookup(b"/subdir/data.bin/.") {
        Ok(_) => {
            return Err(ProbeFailure::Format(FsError::NotDirectory));
        }
        Err(error) => report_error("a regular file as a directory with a dot", error),
    }
    match volume.lookup(b"/subdir/data.bin/child") {
        Ok(_) => {
            return Err(ProbeFailure::Format(FsError::NotDirectory));
        }
        Err(error) => report_error("a regular file as a directory", error),
    }
    match volume.lookup(b"/subdir/data.bin/") {
        Ok(_) => {
            return Err(ProbeFailure::Format(FsError::NotDirectory));
        }
        Err(error) => report_error("a separator at the end of a file", error),
    }
    match volume.lookup(LINK) {
        Ok(_) => {
            return Err(ProbeFailure::Format(FsError::Unsupported(
                "a symbolic link",
            )));
        }
        Err(error) => report_error("the symbolic link", error),
    }
    let mut buffer = [FILL; 64];
    match volume.read_at(&directory, 0, &mut buffer) {
        Ok(_) => {
            return Err(ProbeFailure::Format(FsError::IsDirectory));
        }
        Err(error) => report_error("the directory as a file", error),
    }
    let parent = volume.lookup(b"/..").map_err(ProbeFailure::Format)?;
    crate::println!(
        "Gensokyo: ext4 file probe: the parent of the root: inode={}",
        parent.number()
    );

    crate::println!(
        "Gensokyo: ext4 file probe: the device received {} request(s)",
        volume.device().device.submitted()
    );
    Ok(())
}
