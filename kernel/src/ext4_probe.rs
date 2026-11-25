//! The probe of the format of ext4.
//!
//! The probe takes the block device of the platform over, reads the superblock
//! of the file system that the device holds, finds the inode of the root
//! directory and prints the entries of that directory. It reads only: the
//! driver has no interface to write, and the probe never asks for a sector
//! that lies outside of the device.
//!
//! The names of the entries are printed as the bytes of the disk, so that the
//! host can compare them with the enumeration of the same image. The probe
//! knows nothing about the names that it is going to see.

use core::fmt;

use virtio_drivers::device::blk::SECTOR_SIZE;

use gensokyo::boot::BootInfo;
use gensokyo::fs::ext4_ro::{
    extent_layout, read_directory, read_group_descriptor, read_inode, read_superblock, BlockRead,
    DirEntry, FsError, GroupDescriptor, Inode, Superblock, BLOCK_SIZE, SECTORS_PER_BLOCK,
};
#[cfg(target_arch = "riscv64")]
use gensokyo::mm::paging::PageError;

use crate::arch::block::{BlockDevice, BlockError};
#[cfg(target_arch = "riscv64")]
use crate::arch::virtio;
use crate::paging::KernelPaging;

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
            Self::MoreThanOneBlock => {
                write!(
                    formatter,
                    "more than one slot of the platform holds a block device"
                )
            }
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
/// file system is eight requests of the driver. The requests are not larger
/// than the ones of the other probes.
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
    crate::println!("Gensokyo: ext4 probe: the block device is at {address:#x}");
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
        "Gensokyo: ext4 probe: the block device is at pci {bus:02x}:{dev:02x}.{func} (bar{bar}={pa:#x} size={size:#x})"
    );
    Ok(device)
}

/// Report the superblock of the file system.
fn report_superblock(superblock: &Superblock) {
    crate::println!(
        "Gensokyo: ext4 probe: the superblock: magic=0x{:04x} block_size={} blocks={} inodes={} first_data_block={} blocks_per_group={} inodes_per_group={} inode_size={} desc_size={} state={} groups={}",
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
        "Gensokyo: ext4 probe: the features: compat=0x{:08x} incompat=0x{:08x} ro_compat=0x{:08x} metadata_csum={} integrity_verified=0",
        superblock.feature_compat(),
        superblock.feature_incompat(),
        superblock.feature_ro_compat(),
        u8::from(superblock.declares_metadata_csum()),
    );
}

/// Report the descriptor of the first group.
fn report_group(group: &GroupDescriptor) {
    crate::println!(
        "Gensokyo: ext4 probe: the group 0: inode_table={} free_blocks={} free_inodes={}",
        group.inode_table(),
        group.free_blocks(),
        group.free_inodes(),
    );
}

/// Report the inode of the root directory.
fn report_inode(number: u32, inode: &Inode) {
    crate::println!(
        "Gensokyo: ext4 probe: the root inode: number={number} mode=0x{:04x} is_directory={} size={} flags=0x{:08x}",
        inode.mode(),
        u8::from(inode.is_directory()),
        inode.size(),
        inode.flags(),
    );
}

/// Report one entry of the directory.
fn report_entry(index: usize, entry: &DirEntry) {
    crate::println!(
        "Gensokyo: ext4 probe: the entry {index}: inode={} type={} name={}",
        entry.inode(),
        entry.file_type(),
        hexadecimal(entry.name()),
    );
}

/// Read the format of the file system of the block device of the platform.
pub fn run(kernel: &mut KernelPaging<'_, '_>, info: &BootInfo) -> Result<(), ProbeFailure> {
    let device = open_platform_device(kernel, info)?;
    crate::println!(
        "Gensokyo: ext4 probe: the capacity is {} sector(s), the device is {}",
        device.capacity(),
        if device.readonly() {
            "read only"
        } else {
            "writable"
        }
    );

    let mut device = SectorDevice { device };
    let superblock = read_superblock(&mut device).map_err(ProbeFailure::Format)?;
    report_superblock(&superblock);
    let group = read_group_descriptor(&mut device, &superblock, 0).map_err(ProbeFailure::Format)?;
    report_group(&group);
    let inode = read_inode(&mut device, &superblock, 2).map_err(ProbeFailure::Format)?;
    report_inode(2, &inode);
    let layout = extent_layout(&mut device, &superblock, &inode).map_err(ProbeFailure::Format)?;
    crate::println!(
        "Gensokyo: ext4 probe: the extents of the root inode: count={} depth={} blocks={}",
        layout.count,
        layout.depth,
        layout.blocks
    );
    let entries = read_directory(&mut device, &superblock, &inode).map_err(ProbeFailure::Format)?;
    crate::println!(
        "Gensokyo: ext4 probe: the root directory holds {} entr(y|ies)",
        entries.len()
    );
    for (index, entry) in entries.iter().enumerate() {
        report_entry(index, entry);
    }
    crate::println!(
        "Gensokyo: ext4 probe: the device received {} request(s)",
        device.device.submitted()
    );
    Ok(())
}
