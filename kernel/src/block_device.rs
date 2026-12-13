//! The block device of the platform as a device of blocks.
//!
//! The module finds the block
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

struct AuxDisk {
    device: BlockDevice,
    partition: Partition,
}

type RootLayout = (u64, u64, [Option<Partition>; 4]);

fn probe_root_layout(device: &mut BlockDevice) -> Result<Option<RootLayout>, FsError> {
    let capacity = device.capacity();
    if capacity < SECTORS_PER_BLOCK {
        return Ok(None);
    }
    let mut sector = [0; SECTOR_SIZE];
    device
        .read_sector(2, &mut sector)
        .map_err(|_| FsError::IoError)?;
    if sector[56..58] == [0x53, 0xef] {
        return Ok(Some((0, capacity, [None; 4])));
    }
    device
        .read_sector(0, &mut sector)
        .map_err(|_| FsError::IoError)?;
    let Ok(partitions) = parse_mbr(&sector, capacity) else {
        return Ok(None);
    };
    let Some(root) = partitions[0].filter(|p| p.kind == 0x83) else {
        return Ok(None);
    };
    Ok(Some((root.start, root.len, partitions)))
}

fn probe_aux_fat(device: &mut BlockDevice) -> Result<Option<Partition>, FsError> {
    let capacity = device.capacity();
    if capacity == 0 {
        return Ok(None);
    }
    let mut sector = [0; SECTOR_SIZE];
    device
        .read_sector(0, &mut sector)
        .map_err(|_| FsError::IoError)?;
    if let Ok(partitions) = parse_mbr(&sector, capacity) {
        if let Some(fat) = partitions
            .into_iter()
            .flatten()
            .find(|p| matches!(p.kind, 0x0b | 0x0c | 0x1b | 0x1c))
        {
            return Ok(Some(fat));
        }
    }
    if sector[510..512] == [0x55, 0xaa] {
        return Ok(Some(Partition {
            kind: 0x0c,
            start: 0,
            len: capacity,
        }));
    }
    Ok(None)
}

/// Direct-mapped read-only block cache capacity (4096 × 4 KiB = 16 MiB).
/// The root ext4 image is strictly read-only, so cached blocks never go stale.
/// All-zero initialization keeps storage in `.bss` (NOBITS, 0 bytes on disk
/// and 0 bytes of the 16 MiB kernel heap). Tags store `block + 1` (`0` = empty).
const BLOCK_CACHE_SLOTS: usize = 4096;

struct BlockCacheBody {
    tags: [u64; BLOCK_CACHE_SLOTS],
    data: [[u8; BLOCK_SIZE]; BLOCK_CACHE_SLOTS],
}

struct StaticBlockCache(core::cell::UnsafeCell<BlockCacheBody>);
// SAFETY: exclusive ownership is gated by `BLOCK_CACHE_IN_USE` on the sole hart.
unsafe impl Sync for StaticBlockCache {}

static BLOCK_CACHE_IN_USE: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
static BLOCK_CACHE_DATA: StaticBlockCache =
    StaticBlockCache(core::cell::UnsafeCell::new(BlockCacheBody {
        tags: [0; BLOCK_CACHE_SLOTS],
        data: [[0u8; BLOCK_SIZE]; BLOCK_CACHE_SLOTS],
    }));

/// The block device of the platform, seen as a device of blocks.
///
/// A filesystem block occupies eight contiguous sectors in one request.
/// Partition-sector reads use the same driver and retain sector granularity.
/// When a second VirtIO block device is attached alongside a whole-disk ext4
/// root, its FAT32 volume is exposed through slot 2 (`/dev/vda2`) without
/// affecting primary-disk MBR layouts.
pub struct SectorDevice {
    device: BlockDevice,
    root_start: u64,
    root_len: u64,
    partitions: [Option<Partition>; 4],
    aux: Option<AuxDisk>,
    cache_owned: bool,
}

impl Drop for SectorDevice {
    fn drop(&mut self) {
        if self.cache_owned {
            BLOCK_CACHE_IN_USE.store(false, core::sync::atomic::Ordering::Release);
        }
    }
}

impl SectorDevice {
    /// Root convention: whole-disk ext4 or ext4 in primary MBR slot one.
    /// When a second block device is attached, identify the ext4 root by
    /// on-disk magic/MBR regardless of bus enumeration order and retain the
    /// peer disk as an optional FAT32 auxiliary mount source.
    pub fn new_with_aux(
        mut first: BlockDevice,
        second: Option<BlockDevice>,
    ) -> Result<Self, FsError> {
        let (device, root_start, root_len, partitions, aux) = match second {
            None => {
                let capacity = first.capacity();
                if capacity < SECTORS_PER_BLOCK {
                    return Err(FsError::OutsideDevice);
                }
                let mut sector = [0; SECTOR_SIZE];
                first
                    .read_sector(2, &mut sector)
                    .map_err(|_| FsError::IoError)?;
                let (root_start, root_len, partitions) = if sector[56..58] == [0x53, 0xef] {
                    (0, capacity, [None; 4])
                } else {
                    first
                        .read_sector(0, &mut sector)
                        .map_err(|_| FsError::IoError)?;
                    let partitions = parse_mbr(&sector, capacity)?;
                    let root = partitions[0]
                        .filter(|p| p.kind == 0x83)
                        .ok_or(FsError::NotFound)?;
                    (root.start, root.len, partitions)
                };
                (first, root_start, root_len, partitions, None)
            }
            Some(mut second) => {
                let (root_dev, (root_start, root_len, partitions), mut aux_dev) =
                    if let Some(layout) = probe_root_layout(&mut first)? {
                        (first, layout, second)
                    } else if let Some(layout) = probe_root_layout(&mut second)? {
                        (second, layout, first)
                    } else {
                        return Err(FsError::NotFound);
                    };
                let aux = probe_aux_fat(&mut aux_dev)?.map(|partition| AuxDisk {
                    device: aux_dev,
                    partition,
                });
                (root_dev, root_start, root_len, partitions, aux)
            }
        };
        let cache_owned = BLOCK_CACHE_IN_USE
            .compare_exchange(
                false,
                true,
                core::sync::atomic::Ordering::AcqRel,
                core::sync::atomic::Ordering::Acquire,
            )
            .is_ok();
        if cache_owned {
            // SAFETY: exclusive ownership just acquired on the sole hart.
            unsafe {
                (*BLOCK_CACHE_DATA.0.get()).tags.fill(0);
            }
        }
        Ok(Self {
            device,
            root_start,
            root_len,
            partitions,
            aux,
            cache_owned,
        })
    }

    /// The number of the requests that the driver of the platform received.
    pub fn submitted(&self) -> usize {
        self.device.submitted()
    }
}

impl BlockRead for SectorDevice {
    fn root_source(&self) -> &'static [u8] {
        if self.root_start == 0 {
            b"/dev/vda"
        } else {
            b"/dev/vda1"
        }
    }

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
        if self.cache_owned {
            let slot = (block as usize) & (BLOCK_CACHE_SLOTS - 1);
            let tag = block.wrapping_add(1);
            // SAFETY: `self.cache_owned` guarantees exclusive ownership of
            // `BLOCK_CACHE_DATA` on the sole hart with SIE=0.
            let cache = unsafe { &mut *BLOCK_CACHE_DATA.0.get() };
            if tag != 0 && cache.tags[slot] == tag {
                gensokyo::mm::phys::fast_copy_slice(out, &cache.data[slot]);
                return Ok(());
            }
            let first = self.root_start + block * SECTORS_PER_BLOCK;
            self.device
                .read_block(first, out)
                .map_err(|_| FsError::IoError)?;
            if tag != 0 {
                gensokyo::mm::phys::fast_copy_slice(&mut cache.data[slot], out);
                cache.tags[slot] = tag;
            }
            return Ok(());
        }
        let first = self.root_start + block * SECTORS_PER_BLOCK;
        self.device
            .read_block(first, out)
            .map_err(|_| FsError::IoError)
    }
}

impl PartitionDisk for SectorDevice {
    fn partition(&self, index: usize) -> Option<Partition> {
        if let Some(part) = self.partitions.get(index).copied().flatten() {
            return Some(part);
        }
        if index == 1 {
            if let Some(aux) = &self.aux {
                let start = self.device.capacity().checked_add(aux.partition.start)?;
                return Some(Partition {
                    kind: aux.partition.kind,
                    start,
                    len: aux.partition.len,
                });
            }
        }
        None
    }

    fn read_sector(&mut self, lba: u64, out: &mut Sector) -> Result<(), FsError> {
        let primary_cap = self.device.capacity();
        if lba < primary_cap {
            return self
                .device
                .read_sector(lba, out)
                .map_err(|_| FsError::IoError);
        }
        if let Some(aux) = &mut self.aux {
            let aux_lba = lba - primary_cap;
            if aux_lba < aux.device.capacity() {
                return aux
                    .device
                    .read_sector(aux_lba, out)
                    .map_err(|_| FsError::IoError);
            }
        }
        Err(FsError::OutsideDevice)
    }
}

/// Find one or two block devices behind platform VirtIO-MMIO slots.
#[cfg(target_arch = "riscv64")]
pub fn find_devices(
    kernel: &mut KernelPaging<'_, '_>,
    info: &BootInfo,
) -> Result<(usize, Option<usize>), DeviceFailure> {
    let mut addresses = [None, None];
    let mut count = 0usize;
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
        if count >= addresses.len() {
            return Err(DeviceFailure::MoreThanOneBlock);
        }
        addresses[count] = Some(candidate.address);
        count += 1;
    }
    let first = addresses[0].ok_or(DeviceFailure::NoDevice)?;
    Ok((first, addresses[1]))
}

/// Discover and claim one or two platform block devices via MMIO slots
/// (`riscv64`) or PCIe ECAM modern virtio-blk (`loongarch64`).
pub fn open_block_devices(
    kernel: &mut KernelPaging<'_, '_>,
    info: &BootInfo,
    label: &str,
) -> Result<(BlockDevice, Option<BlockDevice>), DeviceFailure> {
    #[cfg(target_arch = "riscv64")]
    {
        let (first_addr, second_addr) = find_devices(kernel, info)?;
        crate::println!("Gensokyo: {label}: the block device is at {first_addr:#x}");
        // SAFETY: `find_devices` mapped the candidate as a device window and
        // confirmed the legacy VirtIO block identity.
        let first = unsafe { BlockDevice::open(first_addr) }
            .map_err(|error| DeviceFailure::OpenFailed { error })?;
        let second = match second_addr {
            Some(addr) => {
                crate::println!("Gensokyo: {label}: the auxiliary block device is at {addr:#x}");
                // SAFETY: `find_devices` mapped the candidate as a device
                // window and confirmed the legacy VirtIO block identity.
                Some(
                    unsafe { BlockDevice::open(addr) }
                        .map_err(|error| DeviceFailure::OpenFailed { error })?,
                )
            }
            None => None,
        };
        Ok((first, second))
    }
    #[cfg(target_arch = "loongarch64")]
    {
        let (first, second) = BlockDevice::open_all(kernel, info).map_err(|error| match error {
            BlockError::NoDevice => DeviceFailure::NoDevice,
            BlockError::MoreThanOneBlock => DeviceFailure::MoreThanOneBlock,
            other => DeviceFailure::OpenFailed { error: other },
        })?;
        let (bus, dev, func) = first.bdf();
        let (bar, pa, size) = first.primary_bar();
        crate::println!(
            "Gensokyo: {label}: the block device is at pci {bus:02x}:{dev:02x}.{func} (bar{bar}={pa:#x} size={size:#x})"
        );
        if let Some(aux) = &second {
            let (bus, dev, func) = aux.bdf();
            let (bar, pa, size) = aux.primary_bar();
            crate::println!(
                "Gensokyo: {label}: the auxiliary block device is at pci {bus:02x}:{dev:02x}.{func} (bar{bar}={pa:#x} size={size:#x})"
            );
        }
        Ok((first, second))
    }
}
