//! Bounded boot memory maps. No heap, device access, or address translation here.

mod fdt;
#[cfg(feature = "smp-boot")]
pub mod topology;

pub use fdt::parse as parse_dtb;

pub const MAX_RAM_REGIONS: usize = 16;
pub const MAX_RESERVED_REGIONS: usize = 64;
pub const MAX_USABLE_REGIONS: usize = 96;
pub const MAX_DTB_SIZE: usize = 2 * 1024 * 1024;

/// The number of memory mapped VirtIO slots that the device tree may describe.
///
/// The bound is small on purpose: the platform this kernel supports has eight
/// slots, and a device tree that describes more is not a device tree of that
/// platform.
pub const MAX_VIRTIO_MMIO_SLOTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootError {
    Malformed(&'static str),
    Unsupported(&'static str),
    Capacity,
    Overflow,
    NoMemory,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Region {
    pub start: usize,
    pub end: usize,
}

impl Region {
    pub fn from_size(start: usize, size: usize) -> Result<Self, BootError> {
        Ok(Self {
            start,
            end: start.checked_add(size).ok_or(BootError::Overflow)?,
        })
    }

    pub fn contains(self, address: usize) -> bool {
        self.start <= address && address < self.end
    }

    pub fn overlaps(self, other: Self) -> bool {
        self.start < other.end && other.start < self.end
    }
}

/// A memory mapped VirtIO slot that the device tree describes.
///
/// The slot is only a candidate: the reader of the device tree does not know
/// whether a device sits behind it, and it does not decide whether the
/// platform of this kernel supports the address at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtioMmioSlot {
    /// The physical address of the slot.
    pub address: usize,
    /// The size of the slot in bytes.
    pub size: usize,
}

/// The memory mapped VirtIO slots that the device tree describes.
///
/// The list is bounded and keeps its order, so the caller can report which
/// slot of the platform a candidate belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtioMmioSlots {
    entries: [VirtioMmioSlot; MAX_VIRTIO_MMIO_SLOTS],
    len: usize,
}

impl Default for VirtioMmioSlots {
    fn default() -> Self {
        Self {
            entries: [VirtioMmioSlot {
                address: 0,
                size: 0,
            }; MAX_VIRTIO_MMIO_SLOTS],
            len: 0,
        }
    }
}

impl VirtioMmioSlots {
    /// Add a candidate to the list.
    ///
    /// A list that is already full is refused: the device tree of the
    /// platform has eight slots, and more candidates mean that the tree is
    /// not the tree of that platform.
    pub fn push(&mut self, slot: VirtioMmioSlot) -> Result<(), BootError> {
        if self.len == MAX_VIRTIO_MMIO_SLOTS {
            return Err(BootError::Capacity);
        }
        self.entries[self.len] = slot;
        self.len += 1;
        Ok(())
    }

    /// The candidates in the order of the device tree.
    pub fn as_slice(&self) -> &[VirtioMmioSlot] {
        &self.entries[..self.len]
    }

    /// The number of candidates.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the device tree described no candidate at all.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Regions<const N: usize> {
    entries: [Region; N],
    len: usize,
}

impl<const N: usize> Default for Regions<N> {
    fn default() -> Self {
        Self {
            entries: [Region { start: 0, end: 0 }; N],
            len: 0,
        }
    }
}

impl<const N: usize> Regions<N> {
    pub fn push(&mut self, region: Region) -> Result<(), BootError> {
        if region.start > region.end {
            return Err(BootError::Malformed("reversed region"));
        }
        if region.start == region.end {
            return Ok(());
        }
        if self.len == N {
            return Err(BootError::Capacity);
        }
        self.entries[self.len] = region;
        self.len += 1;
        Ok(())
    }

    pub fn as_slice(&self) -> &[Region] {
        &self.entries[..self.len]
    }

    /// Sort and merge neighbors. Overlapping RAM is rejected; reservations union.
    pub fn normalize(&mut self, allow_overlap: bool) -> Result<(), BootError> {
        self.entries[..self.len].sort_unstable_by_key(|r| r.start);
        let mut written = 0;
        for index in 0..self.len {
            let next = self.entries[index];
            if written != 0 {
                let previous = &mut self.entries[written - 1];
                if next.start < previous.end && !allow_overlap {
                    return Err(BootError::Malformed("overlapping RAM"));
                }
                if next.start <= previous.end {
                    previous.end = previous.end.max(next.end);
                    continue;
                }
            }
            self.entries[written] = next;
            written += 1;
        }
        self.len = written;
        Ok(())
    }

    pub fn total_bytes(&self) -> Result<usize, BootError> {
        self.as_slice().iter().try_fold(0usize, |total, r| {
            total
                .checked_add(r.end - r.start)
                .ok_or(BootError::Overflow)
        })
    }
}

/// A memory window translated by a PCIe host bridge `ranges` entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciWindow {
    /// Starting address in PCI bus address space.
    pub pci_start: u64,
    /// Starting physical address in CPU address space.
    pub cpu_start: usize,
    /// Window size in bytes.
    pub size: usize,
}

impl PciWindow {
    /// The CPU physical region covered by this PCI window.
    pub fn cpu_region(self) -> Result<Region, BootError> {
        Region::from_size(self.cpu_start, self.size)
    }
}

/// Bounded descriptor for a `pci-host-ecam-generic` host bridge from DTB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciHostBridge {
    /// Physical ECAM configuration window.
    pub ecam: Region,
    /// First PCI bus number covered by `ecam`.
    pub bus_start: u8,
    /// Last PCI bus number covered by `ecam` (inclusive).
    pub bus_end: u8,
    /// Optional 32-bit non-prefetchable/prefetchable MMIO window.
    pub mmio32: Option<PciWindow>,
    /// Optional 64-bit MMIO window.
    pub mmio64: Option<PciWindow>,
    /// Whether the DTB node declared `dma-coherent`.
    pub dma_coherent: bool,
}

#[derive(Debug)]
pub struct BootInfo {
    #[cfg(feature = "smp-boot")]
    pub cpus: topology::Cpus,
    /// Opaque, non-cloneable boot seed. Debug output never prints its bytes.
    pub entropy: Option<crate::random::Seed>,
    pub ram: Regions<MAX_RAM_REGIONS>,
    pub reserved: Regions<MAX_RESERVED_REGIONS>,
    pub dtb: Region,
    pub initrd: Option<Region>,
    /// The frequency of the time base of the machine in ticks per second.
    ///
    /// The value comes from the `timebase-frequency` property of the `cpus`
    /// node of the device tree. A machine without that property has no time
    /// base that the kernel could use, so the field is empty and the rest of
    /// the boot is not affected by it.
    pub timebase: Option<u64>,
    /// The memory mapped VirtIO slots that the device tree describes.
    ///
    /// The list holds candidates only. A candidate that the device tree
    /// describes in a way that this kernel does not support is left out
    /// instead of being guessed, and a candidate that overlaps the memory of
    /// the machine is left out as well, so that a device is never read
    /// through a mapping of the random access memory.
    pub virtio_mmio: VirtioMmioSlots,
    /// Optional root-level `pci-host-ecam-generic` host bridge validated against
    /// RAM and reserved regions.
    pub pci_host: Option<PciHostBridge>,
    /// QEMU virt advertised its fixed Goldfish RTC window (RV64).
    pub goldfish_rtc: bool,
    /// Uniform `riscv,cboz-block-size` (in bytes) advertised across CPU nodes
    /// in the DTB, when present and consistent.
    pub cboz_block_size: Option<u32>,
    /// True when every CPU node in the DTB consistently advertises the RISC-V
    /// `Zbb` basic bit-manipulation extension (`orc.b`, etc.).
    pub has_zbb: bool,
    /// True when every CPU node in the DTB consistently advertises the RISC-V
    /// `Sstc` supervisor timer compare extension (`stimecmp`, CSR `0x14d`).
    pub has_sstc: bool,
}

impl BootInfo {
    pub fn reserve(&mut self, region: Region) -> Result<(), BootError> {
        self.reserved.push(region)?;
        self.reserved.normalize(true)
    }

    pub fn finish(&mut self) -> Result<(), BootError> {
        self.ram.normalize(false)?;
        self.reserved.normalize(true)?;
        if self.ram.as_slice().is_empty() {
            return Err(BootError::NoMemory);
        }
        Ok(())
    }

    /// Whether any discovered RAM or reserved region overlaps `region`.
    pub fn overlaps_memory_or_reserved(&self, region: Region) -> bool {
        self.ram.as_slice().iter().any(|ram| ram.overlaps(region))
            || self
                .reserved
                .as_slice()
                .iter()
                .any(|reserved| reserved.overlaps(region))
    }

    /// Return whole granules in RAM minus every reservation; never bridge holes.
    pub fn usable(&self, granule: usize) -> Result<Regions<MAX_USABLE_REGIONS>, BootError> {
        if !granule.is_power_of_two() {
            return Err(BootError::Malformed("invalid allocation granule"));
        }
        // Do not make callers rely on an implicit prior normalization step.
        let mut ram_regions = self.ram;
        let mut reservations = self.reserved;
        ram_regions.normalize(false)?;
        reservations.normalize(true)?;
        let mut result = Regions::default();
        for ram in ram_regions.as_slice() {
            let mut cursor = ram.start;
            for reserved in reservations.as_slice() {
                if reserved.end <= cursor {
                    continue;
                }
                if reserved.start >= ram.end {
                    break;
                }
                push_aligned(&mut result, cursor, reserved.start.min(ram.end), granule)?;
                cursor = cursor.max(reserved.end).min(ram.end);
            }
            push_aligned(&mut result, cursor, ram.end, granule)?;
        }
        Ok(result)
    }
}

fn push_aligned<const N: usize>(
    result: &mut Regions<N>,
    start: usize,
    end: usize,
    granule: usize,
) -> Result<(), BootError> {
    let start = align_up(start, granule)?;
    let end = end & !(granule - 1);
    if start < end {
        result.push(Region { start, end })?;
    }
    Ok(())
}

pub fn align_up(value: usize, alignment: usize) -> Result<usize, BootError> {
    if !alignment.is_power_of_two() {
        return Err(BootError::Malformed("invalid alignment"));
    }
    value
        .checked_add(alignment - 1)
        .map(|v| v & !(alignment - 1))
        .ok_or(BootError::Overflow)
}

/// Read a firmware-provided DTB, then parse a checked bounded slice.
///
/// # Safety
/// `address` must identify a readable, stable physical mapping containing a valid
/// 40-byte header and the complete blob it describes. No untrusted user pointer
/// may be passed here. Integer checks cannot establish physical readability.
pub unsafe fn from_dtb_address(address: usize) -> Result<BootInfo, BootError> {
    if address == 0 || address & 7 != 0 {
        return Err(BootError::Malformed("unaligned/null DTB"));
    }
    address.checked_add(40).ok_or(BootError::Overflow)?;
    let mut header = [0u8; 40];
    // SAFETY: caller guarantees the header is readable and immutable.
    for (index, byte) in header.iter_mut().enumerate() {
        *byte = unsafe { ((address + index) as *const u8).read_volatile() };
    }
    if header[..4] != [0xd0, 0x0d, 0xfe, 0xed] {
        return Err(BootError::Malformed("DTB magic"));
    }
    let size = u32::from_be_bytes(header[4..8].try_into().unwrap()) as usize;
    if !(40..=MAX_DTB_SIZE).contains(&size) {
        return Err(BootError::Malformed("DTB size"));
    }
    address.checked_add(size).ok_or(BootError::Overflow)?;
    // SAFETY: the firmware contract covers the whole blob; size is bounded.
    let bytes = unsafe { core::slice::from_raw_parts(address as *const u8, size) };
    parse_dtb(bytes, address)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtracts_unaligned_and_overlapping_reservations_without_bridging_holes() {
        let mut info = BootInfo {
            entropy: None,
            ram: Regions::default(),
            reserved: Regions::default(),
            #[cfg(feature = "smp-boot")]
            cpus: topology::Cpus::default(),
            dtb: Region::default(),
            initrd: None,
            timebase: None,
            virtio_mmio: VirtioMmioSlots::default(),
            pci_host: None,
            goldfish_rtc: false,
            cboz_block_size: None,
            has_zbb: false,
            has_sstc: false,
        };
        info.ram
            .push(Region {
                start: 0,
                end: 0x10000,
            })
            .unwrap();
        info.ram
            .push(Region {
                start: 0x80000000,
                end: 0x80004000,
            })
            .unwrap();
        info.reserve(Region {
            start: 0,
            end: 0x1001,
        })
        .unwrap();
        info.reserve(Region {
            start: 0x1800,
            end: 0x3001,
        })
        .unwrap();
        info.reserve(Region {
            start: 0xf001,
            end: 0x80001001,
        })
        .unwrap();
        info.finish().unwrap();
        assert_eq!(
            info.usable(4096).unwrap().as_slice(),
            &[
                Region {
                    start: 0x4000,
                    end: 0xf000
                },
                Region {
                    start: 0x80002000,
                    end: 0x80004000
                },
            ]
        );
    }

    #[test]
    fn rejects_overflow_capacity_and_overlapping_ram() {
        assert_eq!(Region::from_size(usize::MAX, 1), Err(BootError::Overflow));
        assert_eq!(align_up(usize::MAX, 4096), Err(BootError::Overflow));
        let mut regions = Regions::<1>::default();
        regions.push(Region { start: 1, end: 4 }).unwrap();
        assert_eq!(
            regions.push(Region { start: 5, end: 8 }),
            Err(BootError::Capacity)
        );
        let mut regions = Regions::<2>::default();
        regions.push(Region { start: 1, end: 4 }).unwrap();
        regions.push(Region { start: 3, end: 8 }).unwrap();
        assert!(regions.normalize(false).is_err());
    }

    #[test]
    fn usable_normalizes_public_maps_without_requiring_finish() {
        let mut info = BootInfo {
            entropy: None,
            ram: Regions::default(),
            reserved: Regions::default(),
            #[cfg(feature = "smp-boot")]
            cpus: topology::Cpus::default(),
            dtb: Region::default(),
            initrd: None,
            timebase: None,
            virtio_mmio: VirtioMmioSlots::default(),
            pci_host: None,
            goldfish_rtc: false,
            cboz_block_size: None,
            has_zbb: false,
            has_sstc: false,
        };
        info.ram
            .push(Region {
                start: 0x10000,
                end: 0x14000,
            })
            .unwrap();
        info.ram
            .push(Region {
                start: 0,
                end: 0x4000,
            })
            .unwrap();
        info.reserved
            .push(Region {
                start: 0x11000,
                end: 0x12000,
            })
            .unwrap();
        info.reserved
            .push(Region {
                start: 0,
                end: 0x1000,
            })
            .unwrap();
        let ranges = info.usable(4096).unwrap();
        assert_eq!(ranges.total_bytes().unwrap(), 6 * 4096);
        assert!(!ranges
            .as_slice()
            .iter()
            .any(|r| r.contains(0) || r.contains(0x11000)));
    }
}

/// Keep the original static declaration order and ABI on a single CPU.
#[cfg(not(feature = "smp-boot"))]
pub type CpuLocal<T> = T;
#[cfg(feature = "smp-boot")]
pub use topology::Local as CpuLocal;

/// Expand only the initializer. Moving the static items themselves into
/// a macro also changes placement of hot globals in single-CPU images.
#[macro_export]
macro_rules! cpu_local {
    ($initial:expr) => {{
        #[cfg(not(feature = "smp-boot"))]
        {
            $initial
        }
        #[cfg(feature = "smp-boot")]
        {
            $crate::boot::topology::Local(
                [const { $crate::boot::topology::Line($initial) }; $crate::boot::topology::LIMIT],
            )
        }
    }};
}
