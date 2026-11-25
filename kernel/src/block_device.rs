//! The block device of the platform as a device of blocks.
//!
//! The driver of the platform reads one sector at a time, so a block of the
//! file system is eight requests of the driver. The module finds the block
//! device behind a slot of the platform and adapts it to the reader of the
//! file system.
//!
//! The module belongs to the entry that reads a program from a disk. The
//! probes of the file system carry their own copy of the same helper, because
//! each of them was written before this module existed; the copy was not
//! merged, so that a change here does not touch a probe that was verified
//! earlier.

use core::fmt;

use virtio_drivers::device::blk::SECTOR_SIZE;

use gensokyo::boot::BootInfo;
use gensokyo::fs::ext4_ro::{BlockRead, FsError, BLOCK_SIZE, SECTORS_PER_BLOCK};
use gensokyo::fs::partition::{parse_mbr, Partition, PartitionDisk, Sector};
#[cfg(target_arch = "riscv64")]
use gensokyo::mm::paging::PageError;

use crate::arch::block::{BlockDevice, BlockError};
#[cfg(target_arch = "riscv64")]
use crate::arch::virtio;
use crate::paging::KernelPaging;

/// Why the device of the platform could not be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceFailure {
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
    /// More than one slot or function holds a block device.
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
    /// There is no block device on the platform.
    NoDevice,
    /// The format of the file system could not be read.
    Format(FsError),
}

impl fmt::Display for DeviceFailure {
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
                "more than one block device was found on the platform"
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
                write!(formatter, "no block device found on the platform")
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
pub struct SectorDevice {
    device: BlockDevice,
    root_start: u64,
    root_len: u64,
    partitions: [Option<Partition>; 4],
}

impl SectorDevice {
    /// Root convention: whole-disk ext4 or ext4 in primary MBR slot one.
    /// A whole-disk ext4 has no separately usable partition ranges.
    pub fn new(mut device: BlockDevice) -> Result<Self, FsError> {
        let capacity = device.capacity();
        if capacity < SECTORS_PER_BLOCK {
            return Err(FsError::OutsideDevice);
        }
        let mut sector = [0; SECTOR_SIZE];
        device
            .read_sector(2, &mut sector)
            .map_err(|_| FsError::IoError)?;
        let (root_start, root_len, partitions) = if sector[56..58] == [0x53, 0xef] {
            (0, capacity, [None; 4])
        } else {
            device
                .read_sector(0, &mut sector)
                .map_err(|_| FsError::IoError)?;
            let partitions = parse_mbr(&sector, capacity)?;
            let root = partitions[0]
                .filter(|p| p.kind == 0x83)
                .ok_or(FsError::NotFound)?;
            (root.start, root.len, partitions)
        };
        Ok(Self {
            device,
            root_start,
            root_len,
            partitions,
        })
    }

    /// The number of the requests that the driver of the platform received.
    pub fn submitted(&self) -> usize {
        self.device.submitted()
    }
}

impl BlockRead for SectorDevice {
    fn partition_disk(&mut self) -> Option<&mut dyn PartitionDisk> {
        Some(self)
    }

    fn block_count(&self) -> u64 {
        self.root_len / SECTORS_PER_BLOCK
    }

    fn read_block(&mut self, block: u64, out: &mut [u8; BLOCK_SIZE]) -> Result<(), FsError> {
        if block >= self.block_count() {
            return Err(FsError::OutsideDevice);
        }
        let first = self.root_start + block * SECTORS_PER_BLOCK;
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

impl PartitionDisk for SectorDevice {
    fn partition(&self, index: usize) -> Option<Partition> {
        self.partitions.get(index).copied().flatten()
    }

    fn read_sector(&mut self, lba: u64, out: &mut Sector) -> Result<(), FsError> {
        if lba >= self.device.capacity() {
            return Err(FsError::OutsideDevice);
        }
        self.device
            .read_sector(lba, out)
            .map_err(|_| FsError::IoError)
    }
}

/// Find the block device behind a slot of the platform.
#[cfg(target_arch = "riscv64")]
pub fn find_device(
    kernel: &mut KernelPaging<'_, '_>,
    info: &BootInfo,
) -> Result<usize, DeviceFailure> {
    let mut address = None;
    for candidate in info.virtio_mmio.as_slice() {
        if !virtio::is_platform_slot(candidate.address, candidate.size) {
            continue;
        }
        match kernel.map_device(candidate.address, candidate.size) {
            Ok(()) => {}
            Err(PageError::AlreadyMapped) => {}
            Err(_) => {
                return Err(DeviceFailure::MappingFailed {
                    address: candidate.address,
                })
            }
        }
        // SAFETY: the slot was just mapped as a device window of the kernel
        // half, so the four registers are mapped, aligned and belong to the
        // device.
        let identity = unsafe { virtio::read_identity(candidate.address) };
        if identity.magic != virtio::MAGIC {
            return Err(DeviceFailure::UnexpectedMagic {
                address: candidate.address,
                magic: identity.magic,
            });
        }
        if !identity.present() || !identity.is_block() {
            continue;
        }
        if identity.version != virtio::VERSION_LEGACY {
            return Err(DeviceFailure::UnsupportedTransport {
                address: candidate.address,
                version: identity.version,
            });
        }
        if address.is_some() {
            return Err(DeviceFailure::MoreThanOneBlock);
        }
        address = Some(candidate.address);
    }
    address.ok_or(DeviceFailure::NoDevice)
}

/// Discover and claim the platform block device via MMIO slots (`riscv64`) or
/// PCIe ECAM modern virtio-blk (`loongarch64`).
pub fn open_block_device(
    kernel: &mut KernelPaging<'_, '_>,
    info: &BootInfo,
    label: &str,
) -> Result<BlockDevice, DeviceFailure> {
    #[cfg(target_arch = "riscv64")]
    {
        let address = find_device(kernel, info)?;
        crate::println!("Gensokyo: {label}: the block device is at {address:#x}");
        // SAFETY: `find_device` mapped the candidate as a device window and
        // confirmed the legacy VirtIO block identity.
        unsafe { BlockDevice::open(address) }.map_err(|error| DeviceFailure::OpenFailed { error })
    }
    #[cfg(target_arch = "loongarch64")]
    {
        let device = BlockDevice::open(kernel, info).map_err(|error| match error {
            BlockError::NoDevice => DeviceFailure::NoDevice,
            BlockError::MoreThanOneBlock => DeviceFailure::MoreThanOneBlock,
            other => DeviceFailure::OpenFailed { error: other },
        })?;
        let (bus, dev, func) = device.bdf();
        let (bar, pa, size) = device.primary_bar();
        crate::println!(
            "Gensokyo: {label}: the block device is at pci {bus:02x}:{dev:02x}.{func} (bar{bar}={pa:#x} size={size:#x})"
        );
        Ok(device)
    }
}
