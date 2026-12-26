//! Page-table algorithms with native Sv39 and software-refilled LA48 formats.
//! No physical dereferences, TLB operations, automatic splitting or table release.
//! A failed map can retain newly allocated intermediate tables, but no leaf is
//! published until its full path is ready. Stores retain ownership of those pages.
use crate::mm::PhysAddr;

pub const PAGE_SIZE: usize = 4096;
pub const BLOCK_SIZE: usize = 2 * 1024 * 1024;

/// The window of the memory mapped VirtIO slots of the platform.
///
/// The window is the one that was checked on the machine of the platform: it
/// holds eight slots of four kilobytes. A device window of another address
/// is not a device window of this platform, and the kernel does not map it.
pub const VIRTIO_MMIO_WINDOW_START: usize = 0x1000_1000;
/// The size of one slot of the window.
pub const VIRTIO_MMIO_SLOT_SIZE: usize = 4096;
/// The number of slots of the window.
pub const VIRTIO_MMIO_SLOT_COUNT: usize = 8;
/// The first address behind the window.
pub const VIRTIO_MMIO_WINDOW_END: usize =
    VIRTIO_MMIO_WINDOW_START + VIRTIO_MMIO_SLOT_COUNT * VIRTIO_MMIO_SLOT_SIZE;

/// Physical ECAM window of the LoongArch64 QEMU `virt` PCIe host bridge.
pub const LA64_PCI_ECAM_PHYS_START: usize = 0x2000_0000;
/// Exclusive physical upper bound of the LoongArch64 ECAM window.
pub const LA64_PCI_ECAM_PHYS_END: usize = 0x2800_0000;
/// Physical 32-bit PCI MMIO BAR window of the LoongArch64 QEMU `virt` host bridge.
pub const LA64_PCI_MMIO_PHYS_START: usize = 0x4000_0000;
/// Exclusive physical upper bound of the LoongArch64 PCI MMIO BAR window.
pub const LA64_PCI_MMIO_PHYS_END: usize = 0x8000_0000;

/// High-half (`PGDH`) virtual base where ECAM is mapped on LoongArch64.
/// Keeps low `0x2000_0000` (`PGDL`, `INTERPRETER_BIAS`) completely free for userspace.
pub const LA64_PCI_ECAM_VA_BASE: usize = 0xffff_ff80_0000_0000;
/// High-half (`PGDH`) virtual base where PCI MMIO BARs are mapped on LoongArch64.
pub const LA64_PCI_MMIO_VA_BASE: usize = 0xffff_ff80_4000_0000;

fn la64_pci_window_va(
    phys_start: usize,
    phys_end: usize,
    va_base: usize,
    pa: usize,
    size: usize,
) -> Option<usize> {
    if size == 0 || pa % PAGE_SIZE != 0 || size % PAGE_SIZE != 0 {
        return None;
    }
    let end = pa.checked_add(size)?;
    if pa < phys_start || end > phys_end {
        return None;
    }
    va_base.checked_add(pa - phys_start)
}

/// Validate and translate a physical ECAM sub-range to its fixed `PGDH` virtual address.
pub fn la64_pci_ecam_va(pa: usize, size: usize) -> Option<usize> {
    la64_pci_window_va(
        LA64_PCI_ECAM_PHYS_START,
        LA64_PCI_ECAM_PHYS_END,
        LA64_PCI_ECAM_VA_BASE,
        pa,
        size,
    )
}

/// Validate and translate a physical PCI MMIO BAR range to its fixed `PGDH` virtual address.
pub fn la64_pci_mmio_va(pa: usize, size: usize) -> Option<usize> {
    la64_pci_window_va(
        LA64_PCI_MMIO_PHYS_START,
        LA64_PCI_MMIO_PHYS_END,
        LA64_PCI_MMIO_VA_BASE,
        pa,
        size,
    )
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtAddr(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Sv39,
    LoongArch48,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageError {
    NoFrames,
    OutOfMemory,
    Capacity,
    InvalidAddress,
    InvalidPermissions,
    AlreadyMapped,
    NotMapped,
    HugeConflict,
    InvalidTable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Permissions {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
    pub user: bool,
    pub device: bool,
}
impl Permissions {
    pub const READ: Self = Self {
        read: true,
        write: false,
        execute: false,
        user: false,
        device: false,
    };
    pub const RW: Self = Self {
        write: true,
        ..Self::READ
    };
    pub const RX: Self = Self {
        execute: true,
        ..Self::READ
    };
    pub const DEVICE: Self = Self {
        device: true,
        ..Self::RW
    };
    /// A user page that is readable, writable and executable.
    ///
    /// Linux style user programs may ask for such a page. The encoding is only
    /// valid for user pages, and the user address space only accepts it under
    /// an explicit loading policy.
    pub const USER_RWX: Self = Self {
        read: true,
        write: true,
        execute: true,
        user: true,
        device: false,
    };
    fn validate(self) -> Result<(), PageError> {
        if !self.read && !self.execute {
            return Err(PageError::InvalidPermissions);
        }
        if self.write && !self.read {
            return Err(PageError::InvalidPermissions);
        }
        // A writable and executable page is only a valid encoding for a user
        // page. Kernel pages keep that combination closed.
        if self.write && self.execute && !self.user {
            return Err(PageError::InvalidPermissions);
        }
        if self.device && (self.execute || self.user) {
            return Err(PageError::InvalidPermissions);
        }
        Ok(())
    }
}

/// Stores own their table pages and reject unknown addresses/out-of-range slots.
/// Leaf physical addresses need not be table storage (RAM or MMIO is allowed).
/// Allocation returns a fresh aligned 4 KiB page containing 512 zeroed u64 slots.
/// Pages remain owned and stable for the entire lifetime of the associated tree.
pub trait TableStore {
    fn allocate_table(&mut self) -> Result<PhysAddr, PageError>;
    fn read(&self, table: PhysAddr, index: usize) -> Result<u64, PageError>;
    fn write(&mut self, table: PhysAddr, index: usize, value: u64) -> Result<(), PageError>;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub physical: PhysAddr,
    pub size: usize,
    pub permissions: Permissions,
}
pub struct PageTables {
    format: Format,
    roots: [PhysAddr; 2],
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    struct Store {
        pages: Vec<[u64; 512]>,
        limit: usize,
    }
    impl Store {
        fn new() -> Self {
            Self {
                pages: Vec::new(),
                limit: 32,
            }
        }
        fn slot(&self, table: PhysAddr, index: usize) -> Result<usize, PageError> {
            if table.0 == 0 || table.0 % PAGE_SIZE != 0 || index >= 512 {
                return Err(PageError::InvalidTable);
            }
            let slot = table.0 / PAGE_SIZE - 1;
            if slot >= self.pages.len() {
                return Err(PageError::InvalidTable);
            }
            Ok(slot)
        }
    }
    impl TableStore for Store {
        fn allocate_table(&mut self) -> Result<PhysAddr, PageError> {
            if self.pages.len() == self.limit {
                return Err(PageError::NoFrames);
            }
            self.pages.push([0; 512]);
            Ok(PhysAddr(self.pages.len() * PAGE_SIZE))
        }
        fn read(&self, table: PhysAddr, index: usize) -> Result<u64, PageError> {
            Ok(self.pages[self.slot(table, index)?][index])
        }
        fn write(&mut self, table: PhysAddr, index: usize, value: u64) -> Result<(), PageError> {
            let slot = self.slot(table, index)?;
            self.pages[slot][index] = value;
            Ok(())
        }
    }

    #[test]
    fn canonical_addresses_match_each_architecture() {
        for (format, bits) in [(Format::Sv39, 39), (Format::LoongArch48, 48)] {
            assert!(format.canonical(VirtAddr((1 << (bits - 1)) - 1)));
            assert!(format.canonical(VirtAddr(usize::MAX << (bits - 1))));
            assert!(!format.canonical(VirtAddr(1 << (bits - 1))));
            assert!(!format.canonical(VirtAddr((usize::MAX << (bits - 1)) - 1)));
        }
    }

    #[test]
    fn native_pte_bits_match_hardware_layouts() {
        let pa = PhysAddr(0x12345000);
        // Kernel (`!user`) Sv39 leaves set Global (bit 5 = 0x20); user leaves do not.
        assert_eq!(
            Format::Sv39.encode(pa, 0, Permissions::RX).unwrap(),
            (pa.0 as u64 >> 2) | 0x6b
        );
        assert_eq!(
            Format::Sv39
                .encode(
                    pa,
                    0,
                    Permissions {
                        user: true,
                        ..Permissions::RX
                    }
                )
                .unwrap(),
            (pa.0 as u64 >> 2) | 0x5b
        );
        // Kernel (`!user`) LoongArch48 4 KiB leaves set Global (bit 6 = 0x40);
        // user leaves clear Global, and 2 MiB kernel blocks set H (0x40) + HG (0x1000).
        assert_eq!(
            Format::LoongArch48.encode(pa, 0, Permissions::RW).unwrap(),
            pa.0 as u64 | (1 << 62) | 0x53
        );
        assert_eq!(
            Format::LoongArch48
                .encode(
                    pa,
                    0,
                    Permissions {
                        user: true,
                        ..Permissions::RW
                    }
                )
                .unwrap(),
            pa.0 as u64 | (1 << 62) | 0x1f
        );
        assert_eq!(
            Format::LoongArch48
                .encode(PhysAddr(0x0040_0000), 1, Permissions::RW)
                .unwrap(),
            0x0040_0000u64 | (1 << 62) | 0x1053
        );
        assert_eq!(
            Format::LoongArch48
                .encode(pa, 0, Permissions::DEVICE)
                .unwrap(),
            pa.0 as u64 | (1 << 62) | 0x43
        );
        assert_eq!(
            Format::LoongArch48
                .encode(
                    pa,
                    0,
                    Permissions {
                        read: false,
                        execute: true,
                        ..Permissions::READ
                    }
                )
                .unwrap(),
            pa.0 as u64 | (1 << 61) | 0x51
        );
    }

    #[test]
    fn map_remap_unmap_preserve_offsets_permissions_and_other_leaves() {
        for format in [Format::Sv39, Format::LoongArch48] {
            let mut store = Store::new();
            let mut tables = PageTables::new(format, &mut store).unwrap();
            let va = VirtAddr(0x1000000000);
            let high = VirtAddr(0xffff_ffff_ffff_f000);
            tables
                .map(
                    &mut store,
                    high,
                    PhysAddr(0x9000),
                    PAGE_SIZE,
                    Permissions::RX,
                )
                .unwrap();
            tables
                .map(&mut store, va, PhysAddr(0x5000), PAGE_SIZE, Permissions::RW)
                .unwrap();
            assert_eq!(
                tables.translate(&store, VirtAddr(va.0 + 0xfff)).unwrap(),
                Mapping {
                    physical: PhysAddr(0x5fff),
                    size: PAGE_SIZE,
                    permissions: Permissions::RW
                }
            );
            assert_eq!(
                tables.map(
                    &mut store,
                    va,
                    PhysAddr(0x6000),
                    PAGE_SIZE,
                    Permissions::READ
                ),
                Err(PageError::AlreadyMapped)
            );
            assert_eq!(
                tables
                    .remap_page(&mut store, va, PhysAddr(0x6000), Permissions::READ)
                    .unwrap()
                    .physical,
                PhysAddr(0x5000)
            );
            assert_eq!(
                tables.translate(&store, va).unwrap().permissions,
                Permissions::READ
            );
            assert_eq!(
                tables.unmap(&mut store, va).unwrap().physical,
                PhysAddr(0x6000)
            );
            assert_eq!(tables.translate(&store, va), Err(PageError::NotMapped));
            assert_eq!(tables.unmap(&mut store, va), Err(PageError::NotMapped));
            assert_eq!(
                tables.translate(&store, high).unwrap().physical,
                PhysAddr(0x9000)
            );
            assert_eq!(
                tables.roots()[0] == tables.roots()[1],
                format == Format::Sv39
            );
        }
    }

    #[test]
    fn blocks_reject_partial_changes_and_conflicting_small_pages() {
        for format in [Format::Sv39, Format::LoongArch48] {
            let mut store = Store::new();
            let mut tables = PageTables::new(format, &mut store).unwrap();
            let va = VirtAddr(0x400000);
            tables
                .map(
                    &mut store,
                    va,
                    PhysAddr(0x800000),
                    BLOCK_SIZE,
                    Permissions::RW,
                )
                .unwrap();
            assert_eq!(
                tables
                    .translate(&store, VirtAddr(va.0 + BLOCK_SIZE - 1))
                    .unwrap()
                    .physical,
                PhysAddr(0x9fffff)
            );
            assert_eq!(
                tables.map(
                    &mut store,
                    VirtAddr(va.0 + PAGE_SIZE),
                    PhysAddr(0x1000),
                    PAGE_SIZE,
                    Permissions::READ
                ),
                Err(PageError::HugeConflict)
            );
            assert_eq!(
                tables.remap_page(&mut store, va, PhysAddr(0x1000), Permissions::READ),
                Err(PageError::HugeConflict)
            );
            assert_eq!(
                tables.unmap(&mut store, VirtAddr(va.0 + PAGE_SIZE)),
                Err(PageError::InvalidAddress)
            );
            tables.unmap(&mut store, va).unwrap();
            tables
                .map(
                    &mut store,
                    va,
                    PhysAddr(0x1000),
                    PAGE_SIZE,
                    Permissions::READ,
                )
                .unwrap();
            assert_eq!(
                tables.map(
                    &mut store,
                    va,
                    PhysAddr(0x800000),
                    BLOCK_SIZE,
                    Permissions::READ
                ),
                Err(PageError::AlreadyMapped)
            );
        }
    }

    #[test]
    fn invalid_requests_and_exhaustion_do_not_publish_leaf_mappings() {
        for format in [Format::Sv39, Format::LoongArch48] {
            let mut store = Store::new();
            let mut tables = PageTables::new(format, &mut store).unwrap();
            let va = VirtAddr(0x400000);
            for permissions in [
                Permissions {
                    write: true,
                    ..Permissions::RX
                },
                Permissions {
                    read: false,
                    ..Permissions::RW
                },
                Permissions {
                    user: true,
                    ..Permissions::DEVICE
                },
            ] {
                assert_eq!(
                    tables.map(&mut store, va, PhysAddr(0x800000), PAGE_SIZE, permissions),
                    Err(PageError::InvalidPermissions)
                );
            }
            assert_eq!(
                tables.map(
                    &mut store,
                    VirtAddr(1),
                    PhysAddr(0x800000),
                    PAGE_SIZE,
                    Permissions::READ
                ),
                Err(PageError::InvalidAddress)
            );
            assert_eq!(
                tables.map(&mut store, va, PhysAddr(1), PAGE_SIZE, Permissions::READ),
                Err(PageError::InvalidAddress)
            );
            assert_eq!(
                tables.map(
                    &mut store,
                    va,
                    PhysAddr(1usize << 60),
                    PAGE_SIZE,
                    Permissions::READ
                ),
                Err(PageError::InvalidAddress)
            );
            let invalid = VirtAddr(1 << (if format == Format::Sv39 { 38 } else { 47 }));
            assert_eq!(
                tables.map(
                    &mut store,
                    invalid,
                    PhysAddr(0),
                    PAGE_SIZE,
                    Permissions::READ
                ),
                Err(PageError::InvalidAddress)
            );
            store.limit = store.pages.len() + 1;
            assert_eq!(
                tables.map(
                    &mut store,
                    va,
                    PhysAddr(0x800000),
                    PAGE_SIZE,
                    Permissions::READ
                ),
                Err(PageError::NoFrames)
            );
            assert_eq!(tables.translate(&store, va), Err(PageError::NotMapped));
            // Distinguish kernel metadata heap OOM from physical frame pool exhaustion.
            struct OomStore;
            impl TableStore for OomStore {
                fn allocate_table(&mut self) -> Result<PhysAddr, PageError> {
                    Err(PageError::OutOfMemory)
                }
                fn read(&self, _table: PhysAddr, _index: usize) -> Result<u64, PageError> {
                    Err(PageError::InvalidTable)
                }
                fn write(
                    &mut self,
                    _table: PhysAddr,
                    _index: usize,
                    _value: u64,
                ) -> Result<(), PageError> {
                    Err(PageError::InvalidTable)
                }
            }
            let mut oom_store = OomStore;
            assert!(matches!(
                PageTables::new(format, &mut oom_store),
                Err(PageError::OutOfMemory)
            ));
            // Empty intermediate tables remain owned, and can be reused later.
            store.limit = 32;
            tables
                .map(
                    &mut store,
                    va,
                    PhysAddr(0x800000),
                    PAGE_SIZE,
                    Permissions::READ,
                )
                .unwrap();
        }
    }

    #[test]
    fn copy_leaves_preserves_loongarch48_low_and_high_halves() {
        let mut src_store = Store {
            pages: Vec::new(),
            limit: 64,
        };
        let mut src = PageTables::new(Format::LoongArch48, &mut src_store).unwrap();
        let low = VirtAddr(0x8020_0000);
        let dm_small = VirtAddr(0xffff_8000_0000_1000);
        let dm_block = VirtAddr(0xffff_8000_0020_0000);
        let high_alias = VirtAddr(0xffff_ffc0_0000_0000);
        src.map(
            &mut src_store,
            low,
            PhysAddr(0x8020_0000),
            BLOCK_SIZE,
            Permissions::RX,
        )
        .unwrap();
        src.map(
            &mut src_store,
            dm_small,
            PhysAddr(0x1000),
            PAGE_SIZE,
            Permissions::RW,
        )
        .unwrap();
        src.map(
            &mut src_store,
            dm_block,
            PhysAddr(0x20_0000),
            BLOCK_SIZE,
            Permissions::RW,
        )
        .unwrap();
        src.map(
            &mut src_store,
            high_alias,
            PhysAddr(0x9000),
            PAGE_SIZE,
            Permissions::READ,
        )
        .unwrap();

        let mut dst_store = Store {
            pages: Vec::new(),
            limit: 64,
        };
        let mut dst = PageTables::new(Format::LoongArch48, &mut dst_store).unwrap();
        dst.copy_leaves(&mut dst_store, &src, &src_store).unwrap();

        assert_eq!(
            dst.translate(&dst_store, low).unwrap(),
            Mapping {
                physical: PhysAddr(0x8020_0000),
                size: BLOCK_SIZE,
                permissions: Permissions::RX,
            }
        );
        assert_eq!(
            dst.translate(&dst_store, dm_small).unwrap(),
            Mapping {
                physical: PhysAddr(0x1000),
                size: PAGE_SIZE,
                permissions: Permissions::RW,
            }
        );
        assert_eq!(
            dst.translate(&dst_store, dm_block).unwrap(),
            Mapping {
                physical: PhysAddr(0x20_0000),
                size: BLOCK_SIZE,
                permissions: Permissions::RW,
            }
        );
        assert_eq!(
            dst.translate(&dst_store, high_alias).unwrap(),
            Mapping {
                physical: PhysAddr(0x9000),
                size: PAGE_SIZE,
                permissions: Permissions::READ,
            }
        );
    }

    #[test]
    fn la64_pci_high_half_windows_encode_device_without_user_access() {
        let ecam_va = la64_pci_ecam_va(LA64_PCI_ECAM_PHYS_START, BLOCK_SIZE).unwrap();
        let mmio_va = la64_pci_mmio_va(LA64_PCI_MMIO_PHYS_START, PAGE_SIZE).unwrap();
        assert_eq!(ecam_va, LA64_PCI_ECAM_VA_BASE);
        assert_eq!(mmio_va, LA64_PCI_MMIO_VA_BASE);
        assert!(Format::LoongArch48.canonical(VirtAddr(ecam_va)));
        assert!(Format::LoongArch48.canonical(VirtAddr(mmio_va)));
        assert_eq!(la64_pci_ecam_va(LA64_PCI_ECAM_PHYS_END, PAGE_SIZE), None);
        assert_eq!(
            la64_pci_mmio_va(LA64_PCI_MMIO_PHYS_START - PAGE_SIZE, PAGE_SIZE),
            None
        );

        let mut src_store = Store::new();
        let mut src = PageTables::new(Format::LoongArch48, &mut src_store).unwrap();
        assert!(src
            .is_range_free(&src_store, VirtAddr(ecam_va), 128 * 1024 * 1024)
            .unwrap());
        src.map(
            &mut src_store,
            VirtAddr(ecam_va),
            PhysAddr(LA64_PCI_ECAM_PHYS_START),
            BLOCK_SIZE,
            Permissions::DEVICE,
        )
        .unwrap();
        src.map(
            &mut src_store,
            VirtAddr(mmio_va),
            PhysAddr(LA64_PCI_MMIO_PHYS_START),
            PAGE_SIZE,
            Permissions::DEVICE,
        )
        .unwrap();
        assert!(!src
            .is_range_free(&src_store, VirtAddr(ecam_va), BLOCK_SIZE)
            .unwrap());
        assert!(!src
            .is_range_free(&src_store, VirtAddr(ecam_va + PAGE_SIZE), PAGE_SIZE)
            .unwrap());
        assert!(src
            .is_range_free(&src_store, VirtAddr(ecam_va + BLOCK_SIZE), BLOCK_SIZE)
            .unwrap());

        let mut dst_store = Store::new();
        let mut dst = PageTables::new(Format::LoongArch48, &mut dst_store).unwrap();
        dst.copy_leaves(&mut dst_store, &src, &src_store).unwrap();
        let ecam_map = dst.translate(&dst_store, VirtAddr(ecam_va)).unwrap();
        assert_eq!(ecam_map.physical, PhysAddr(LA64_PCI_ECAM_PHYS_START));
        assert_eq!(ecam_map.size, BLOCK_SIZE);
        assert_eq!(ecam_map.permissions, Permissions::DEVICE);
        assert!(!ecam_map.permissions.user);
        assert!(!ecam_map.permissions.execute);
        let mmio_map = dst.translate(&dst_store, VirtAddr(mmio_va)).unwrap();
        assert_eq!(mmio_map.physical, PhysAddr(LA64_PCI_MMIO_PHYS_START));
        assert_eq!(mmio_map.size, PAGE_SIZE);
        assert_eq!(mmio_map.permissions, Permissions::DEVICE);
        // Low PGDL 0x2000_0000 remains completely free for INTERPRETER_BIAS.
        assert_eq!(
            dst.translate(&dst_store, VirtAddr(LA64_PCI_ECAM_PHYS_START)),
            Err(PageError::NotMapped)
        );
    }
}

impl Format {
    pub fn levels(self) -> usize {
        if self == Self::Sv39 {
            3
        } else {
            4
        }
    }
    pub fn canonical(self, address: VirtAddr) -> bool {
        let shift = if self == Self::Sv39 { 25 } else { 16 };
        (((address.0 as i64) << shift) >> shift) as usize == address.0
    }
    /// Convert a virtual address into the canonical form of this format.
    ///
    /// The result has the same offset inside the format's virtual window, with
    /// the sign bit of that window replicated into the upper bits.
    pub fn canonicalize(self, address: usize) -> usize {
        if self == Self::Sv39 {
            let value = address & 0x0000_007f_ffff_f000;
            if value & (1 << 38) != 0 {
                value | 0xffff_ffc0_0000_0000
            } else {
                value
            }
        } else {
            let value = address & 0x0000_ffff_ffff_f000;
            if value & (1 << 47) != 0 {
                value | 0xffff_0000_0000_0000
            } else {
                value
            }
        }
    }
    #[inline]
    fn is_present(self, entry: u64, level: usize) -> bool {
        if self == Self::Sv39 || level == 0 {
            entry & 1 != 0
        } else {
            entry != 0
        }
    }
    #[inline]
    fn physical_at(self, entry: u64, level: usize) -> PhysAddr {
        if self == Self::Sv39 {
            let address = entry & 0x003f_ffff_ffff_fc00;
            PhysAddr((address << 2) as usize)
        } else if level == 1 && (entry & 0x40) != 0 {
            // Hardware 2 MiB huge-page leaf stores HG in bit 12 and PPN in [47:21].
            PhysAddr((entry & 0x0000_ffff_ffe0_0000) as usize)
        } else {
            PhysAddr((entry & 0x0000_ffff_ffff_f000) as usize)
        }
    }
    fn check_physical(self, address: PhysAddr, size: usize) -> Result<(), PageError> {
        let bits = if self == Self::Sv39 { 56 } else { 48 };
        if address.0 % size != 0
            || address
                .0
                .checked_add(size - 1)
                .is_none_or(|end| end >> bits != 0)
        {
            return Err(PageError::InvalidAddress);
        }
        Ok(())
    }
    fn pointer(self, address: PhysAddr) -> Result<u64, PageError> {
        self.check_physical(address, PAGE_SIZE)?;
        Ok(if self == Self::Sv39 {
            ((address.0 as u64) >> 2) | 1
        } else {
            // Hardware `lddir` indexes the physical base directly; low bits must be 0.
            address.0 as u64
        })
    }
    fn leaf(self, entry: u64, level: usize) -> bool {
        if self == Self::Sv39 {
            entry & 0xe != 0
        } else {
            // Hardware `lddir`/`ldpte` huge-page marker is bit 6 (`H = 0x40`).
            level == 0 || entry & 0x40 != 0
        }
    }
    fn encode(
        self,
        address: PhysAddr,
        level: usize,
        permissions: Permissions,
    ) -> Result<u64, PageError> {
        permissions.validate()?;
        self.check_physical(address, 1 << (12 + 9 * level))?;
        if self == Self::Sv39 {
            // A/D are initialized; Global (bit 5) marks shared kernel (`!user`)
            // leaves so ASID/satp switches preserve kernel TLB entries; RSW bit 8
            // retains device policy metadata (RV memory attributes come from PMA).
            Ok(((address.0 as u64) >> 2)
                | 1
                | (u64::from(permissions.read) << 1)
                | (u64::from(permissions.write) << 2)
                | (u64::from(permissions.execute) << 3)
                | (u64::from(permissions.user) << 4)
                | (u64::from(!permissions.user) << 5)
                | (1 << 6)
                | (u64::from(permissions.write) << 7)
                | (u64::from(permissions.device) << 8))
        } else {
            // Hardware LoongArch64 ELO / `ldpte` layout (LoongArch Vol 1):
            // - Level 0 (4 KiB): bit 6 is `G` (Global) for shared kernel (`!user`) leaves.
            // - Level 1 (2 MiB): bit 6 is `H` (Huge) and bit 12 is `HG` (Huge Global),
            //   which `ldpte` converts into two 1 MiB halves (`PS = 20`) with `G = HG`.
            let global_huge = if level == 1 {
                0x40 | (u64::from(!permissions.user) << 12)
            } else {
                u64::from(!permissions.user) << 6
            };
            Ok(address.0 as u64
                | 1
                | (u64::from(permissions.write) << 1)
                | (if permissions.user { 3 << 2 } else { 0 })
                | (if permissions.device { 0 } else { 1 << 4 })
                | global_huge
                | (u64::from(!permissions.read) << 61)
                | (u64::from(!permissions.execute) << 62))
        }
    }
    fn permissions(self, entry: u64) -> Permissions {
        if self == Self::Sv39 {
            Permissions {
                read: entry & 2 != 0,
                write: entry & 4 != 0,
                execute: entry & 8 != 0,
                user: entry & 16 != 0,
                device: entry & 256 != 0,
            }
        } else {
            Permissions {
                read: entry & (1 << 61) == 0,
                write: entry & 2 != 0,
                execute: entry & (1 << 62) == 0,
                user: entry & 12 == 12,
                device: entry & 0x30 == 0,
            }
        }
    }
}

/// Zero-heap cached template of immutable kernel mappings copied into every
/// new user address space (`fork` and `execve`), avoiding O(tables × 512) scans
/// of kernel page tables on every process creation.
#[derive(Clone, Copy)]
pub struct KernelSharePlan {
    format: Format,
    /// Shared kernel high-half root (`PGDH` on LoongArch48, unused on Sv39).
    pgdh_root: PhysAddr,
    /// Non-zero entries in `roots[0][1..512]` (Sv39 L2 / LoongArch48 PGDL L3).
    root_entries: [(u16, u64); 16],
    root_len: usize,
    /// Whether `PGDL L3[0]` is present in LoongArch48.
    has_l3_0: bool,
    /// Non-zero entries in `PGDL L3[0] L2[1..512]` (LoongArch48 kernel RAM).
    l2_entries: [(u16, u64); 16],
    l2_len: usize,
    /// Kernel leaf mappings inside `[0, 1 GiB)` (platform MMIO windows).
    low_leaves: [(usize, PhysAddr, usize, Permissions); 16],
    low_len: usize,
}

impl KernelSharePlan {
    /// Return the borrowed `PGDH` root on `LoongArch48`, or `None` on `Sv39`.
    #[inline]
    pub fn borrowed_high_root(&self) -> Option<PhysAddr> {
        if self.format == Format::LoongArch48 {
            Some(self.pgdh_root)
        } else {
            None
        }
    }

    #[inline]
    pub fn format(&self) -> Format {
        self.format
    }
}

impl PageTables {
    pub fn new(format: Format, store: &mut impl TableStore) -> Result<Self, PageError> {
        Self::new_with_shared_high(format, store, None)
    }

    /// Create user page tables, optionally borrowing an immutable kernel `PGDH`
    /// root on `LoongArch48` so user spaces never allocate/zero/free a duplicate
    /// 4 KiB high-half root table and `CSR_PGDH` never changes across switches.
    pub fn new_with_shared_high(
        format: Format,
        store: &mut impl TableStore,
        shared_high: Option<PhysAddr>,
    ) -> Result<Self, PageError> {
        let low = store.allocate_table()?;
        format.check_physical(low, PAGE_SIZE)?;
        let high = if format == Format::LoongArch48 {
            if let Some(pgdh) = shared_high {
                pgdh
            } else {
                store.allocate_table()?
            }
        } else {
            low
        };
        format.check_physical(high, PAGE_SIZE)?;
        Ok(Self {
            format,
            roots: [low, high],
        })
    }
    pub fn roots(&self) -> [PhysAddr; 2] {
        self.roots
    }

    pub fn format(&self) -> Format {
        self.format
    }
    fn root(&self, address: VirtAddr) -> Result<PhysAddr, PageError> {
        if !self.format.canonical(address) {
            return Err(PageError::InvalidAddress);
        }
        let high = self.format == Format::LoongArch48 && address.0 & (1 << 47) != 0;
        Ok(self.roots[usize::from(high)])
    }
    pub fn map(
        &mut self,
        store: &mut impl TableStore,
        address: VirtAddr,
        physical: PhysAddr,
        size: usize,
        permissions: Permissions,
    ) -> Result<(), PageError> {
        let target = match size {
            PAGE_SIZE => 0,
            BLOCK_SIZE => 1,
            _ => return Err(PageError::InvalidAddress),
        };
        if address.0 % size != 0
            || address
                .0
                .checked_add(size - 1)
                .is_none_or(|end| !self.format.canonical(VirtAddr(end)))
        {
            return Err(PageError::InvalidAddress);
        }
        let encoded = self.format.encode(physical, target, permissions)?;
        let mut table = self.root(address)?;
        for level in (target + 1..self.format.levels()).rev() {
            let index = (address.0 >> (12 + 9 * level)) & 511;
            let mut entry = store.read(table, index)?;
            if !self.format.is_present(entry, level) {
                entry = self.format.pointer(store.allocate_table()?)?;
                store.write(table, index, entry)?;
            } else if self.format.leaf(entry, level) {
                return Err(PageError::HugeConflict);
            }
            table = self.format.physical_at(entry, level);
        }
        let index = (address.0 >> (12 + 9 * target)) & 511;
        if self.format.is_present(store.read(table, index)?, target) {
            return Err(PageError::AlreadyMapped);
        }
        store.write(table, index, encoded)
    }
    fn find(
        &self,
        store: &impl TableStore,
        address: VirtAddr,
    ) -> Result<(PhysAddr, usize, usize, u64), PageError> {
        let mut table = self.root(address)?;
        for level in (0..self.format.levels()).rev() {
            let index = (address.0 >> (12 + 9 * level)) & 511;
            let entry = store.read(table, index)?;
            if !self.format.is_present(entry, level) {
                return Err(PageError::NotMapped);
            }
            if self.format.leaf(entry, level) {
                if level > 1 {
                    return Err(PageError::InvalidTable);
                }
                return Ok((table, index, level, entry));
            }
            table = self.format.physical_at(entry, level);
        }
        Err(PageError::InvalidTable)
    }
    pub fn translate(
        &self,
        store: &impl TableStore,
        address: VirtAddr,
    ) -> Result<Mapping, PageError> {
        let (_, _, level, entry) = self.find(store, address)?;
        let size = 1 << (12 + 9 * level);
        Ok(Mapping {
            physical: PhysAddr(self.format.physical_at(entry, level).0 + address.0 % size),
            size,
            permissions: self.format.permissions(entry),
        })
    }

    /// Walk the page table once for `address` and return its leaf L0 table
    /// physical address and slot index when mapped by a 4 KiB page.
    pub fn find_l0_table(
        &self,
        store: &impl TableStore,
        address: VirtAddr,
    ) -> Result<(PhysAddr, usize), PageError> {
        let (table, index, level, _) = self.find(store, address)?;
        if level != 0 {
            return Err(PageError::InvalidTable);
        }
        Ok((table, index))
    }

    /// Walk upper levels (`L3..L1`) for `address` and return the existing leaf
    /// L0 table physical address, or `Ok(None)` if an intermediate entry is
    /// empty (even when the target L0 slot itself is zero).
    pub fn lookup_l0_table(
        &self,
        store: &impl TableStore,
        address: VirtAddr,
    ) -> Result<Option<PhysAddr>, PageError> {
        let mut table = self.root(address)?;
        for level in (1..self.format.levels()).rev() {
            let index = (address.0 >> (12 + 9 * level)) & 511;
            let entry = store.read(table, index)?;
            if !self.format.is_present(entry, level) {
                return Ok(None);
            }
            if self.format.leaf(entry, level) {
                return Err(PageError::HugeConflict);
            }
            table = self.format.physical_at(entry, level);
        }
        Ok(Some(table))
    }

    /// Walk upper levels (`L3..L1`) for `address`, allocating missing
    /// intermediate tables, and return the leaf L0 table physical address.
    pub fn ensure_l0_table(
        &mut self,
        store: &mut impl TableStore,
        address: VirtAddr,
    ) -> Result<PhysAddr, PageError> {
        if address.0 % PAGE_SIZE != 0 || !self.format.canonical(address) {
            return Err(PageError::InvalidAddress);
        }
        let mut table = self.root(address)?;
        for level in (1..self.format.levels()).rev() {
            let index = (address.0 >> (12 + 9 * level)) & 511;
            let mut entry = store.read(table, index)?;
            if !self.format.is_present(entry, level) {
                entry = self.format.pointer(store.allocate_table()?)?;
                store.write(table, index, entry)?;
            } else if self.format.leaf(entry, level) {
                return Err(PageError::HugeConflict);
            }
            table = self.format.physical_at(entry, level);
        }
        Ok(table)
    }

    /// Precompute the constant permission/attribute flag bits for a 4 KiB L0
    /// leaf PTE so bulk L0 fills can combine `(pa >> 2) | flags` (Sv39) or
    /// `pa | flags` (LoongArch48) directly without re-validating each slot.
    #[inline]
    pub fn l0_leaf_flags(&self, permissions: Permissions) -> Result<u64, PageError> {
        self.format.encode(PhysAddr(0), 0, permissions)
    }

    /// Translate one slot (`0..512`) inside an already-located L0 page table.
    #[inline]
    pub fn translate_l0_slot(
        &self,
        store: &impl TableStore,
        l0_table: PhysAddr,
        index: usize,
    ) -> Result<(PhysAddr, Permissions), PageError> {
        let entry = store.read(l0_table, index)?;
        if entry & 1 == 0 {
            return Err(PageError::NotMapped);
        }
        Ok((
            self.format.physical_at(entry, 0),
            self.format.permissions(entry),
        ))
    }

    /// Decode a raw L0 leaf PTE directly without re-verifying table ownership
    /// (caller must have already verified the L0 table once per 2 MiB span).
    #[inline(always)]
    pub fn decode_l0_leaf(&self, entry: u64) -> Option<(PhysAddr, Permissions)> {
        if entry & 1 == 0 {
            return None;
        }
        Some((
            self.format.physical_at(entry, 0),
            self.format.permissions(entry),
        ))
    }

    /// Return `true` only when no leaf covers any part of `[address, address + size)`.
    pub fn is_range_free(
        &self,
        store: &impl TableStore,
        address: VirtAddr,
        size: usize,
    ) -> Result<bool, PageError> {
        if size == 0 || address.0 % PAGE_SIZE != 0 || size % PAGE_SIZE != 0 {
            return Err(PageError::InvalidAddress);
        }
        let end_inclusive = address
            .0
            .checked_add(size - 1)
            .ok_or(PageError::InvalidAddress)?;
        if !self.format.canonical(address) || !self.format.canonical(VirtAddr(end_inclusive)) {
            return Err(PageError::InvalidAddress);
        }
        let mut cursor = address.0;
        let mut remaining = size;
        while remaining > 0 {
            let mut table = self.root(VirtAddr(cursor))?;
            let mut step = PAGE_SIZE;
            for level in (0..self.format.levels()).rev() {
                let index = (cursor >> (12 + 9 * level)) & 511;
                let entry = store.read(table, index)?;
                let level_span = 1usize << (12 + 9 * level);
                if !self.format.is_present(entry, level) {
                    step = level_span - (cursor % level_span);
                    break;
                }
                if self.format.leaf(entry, level) {
                    return Ok(false);
                }
                table = self.format.physical_at(entry, level);
            }
            let advance = step.min(remaining);
            cursor = cursor.wrapping_add(advance);
            remaining -= advance;
        }
        Ok(true)
    }
    /// Replace one existing 4 KiB leaf. Caller owns local/remote TLB invalidation.
    pub fn remap_page(
        &mut self,
        store: &mut impl TableStore,
        address: VirtAddr,
        physical: PhysAddr,
        permissions: Permissions,
    ) -> Result<Mapping, PageError> {
        if address.0 % PAGE_SIZE != 0 {
            return Err(PageError::InvalidAddress);
        }
        let (table, index, level, _) = self.find(store, address)?;
        if level != 0 {
            return Err(PageError::HugeConflict);
        }
        let old = self.translate(store, address)?;
        store.write(
            table,
            index,
            self.format.encode(physical, level, permissions)?,
        )?;
        Ok(old)
    }
    /// Remove one leaf. Empty intermediate tables remain allocated and owned.
    pub fn unmap(
        &mut self,
        store: &mut impl TableStore,
        address: VirtAddr,
    ) -> Result<Mapping, PageError> {
        let (table, index, level, entry) = self.find(store, address)?;
        let size = 1 << (12 + 9 * level);
        if address.0 % size != 0 {
            return Err(PageError::InvalidAddress);
        }
        let old = Mapping {
            physical: self.format.physical_at(entry, level),
            size,
            permissions: self.format.permissions(entry),
        };
        store.write(table, index, 0)?;
        Ok(old)
    }

    /// Clear one 4 KiB slot (`0..512`) inside an already-located L0 page table.
    #[inline]
    pub fn clear_l0_slot(
        &mut self,
        store: &mut impl TableStore,
        l0_table: PhysAddr,
        index: usize,
    ) -> Result<(), PageError> {
        store.write(l0_table, index, 0)
    }

    /// Map a single 4 KiB page and return the leaf L0 table physical address so
    /// contiguous neighbor mappings can reuse it via [`Self::map_l0_slot`].
    pub fn map_page_l0(
        &mut self,
        store: &mut impl TableStore,
        address: VirtAddr,
        physical: PhysAddr,
        permissions: Permissions,
    ) -> Result<PhysAddr, PageError> {
        if address.0 % PAGE_SIZE != 0
            || physical.0 % PAGE_SIZE != 0
            || !self.format.canonical(address)
        {
            return Err(PageError::InvalidAddress);
        }
        let encoded = self.format.encode(physical, 0, permissions)?;
        let mut table = self.root(address)?;
        for level in (1..self.format.levels()).rev() {
            let index = (address.0 >> (12 + 9 * level)) & 511;
            let mut entry = store.read(table, index)?;
            if !self.format.is_present(entry, level) {
                entry = self.format.pointer(store.allocate_table()?)?;
                store.write(table, index, entry)?;
            } else if self.format.leaf(entry, level) {
                return Err(PageError::HugeConflict);
            }
            table = self.format.physical_at(entry, level);
        }
        let index = (address.0 >> 12) & 511;
        if store.read(table, index)? & 1 != 0 {
            return Err(PageError::AlreadyMapped);
        }
        store.write(table, index, encoded)?;
        Ok(table)
    }

    /// Encode one 4 KiB level-0 leaf PTE for callers that have already verified
    /// ownership of the target L0 table (e.g. bulk `commit_mapped_pages`).
    #[inline]
    pub fn encode_l0_leaf(
        &self,
        physical: PhysAddr,
        permissions: Permissions,
    ) -> Result<u64, PageError> {
        if physical.0 % PAGE_SIZE != 0 {
            return Err(PageError::InvalidAddress);
        }
        self.format.encode(physical, 0, permissions)
    }

    /// Map one 4 KiB slot (`0..512`) inside an already-located L0 page table.
    #[inline]
    pub fn map_l0_slot(
        &mut self,
        store: &mut impl TableStore,
        l0_table: PhysAddr,
        index: usize,
        physical: PhysAddr,
        permissions: Permissions,
    ) -> Result<(), PageError> {
        if physical.0 % PAGE_SIZE != 0 {
            return Err(PageError::InvalidAddress);
        }
        if store.read(l0_table, index)? & 1 != 0 {
            return Err(PageError::AlreadyMapped);
        }
        let encoded = self.format.encode(physical, 0, permissions)?;
        store.write(l0_table, index, encoded)
    }

    /// Replace one existing 4 KiB leaf and return its L0 table physical address
    /// so contiguous COW downgrades can update neighbor slots via [`Self::remap_l0_slot`].
    pub fn remap_page_l0(
        &mut self,
        store: &mut impl TableStore,
        address: VirtAddr,
        physical: PhysAddr,
        permissions: Permissions,
    ) -> Result<PhysAddr, PageError> {
        if address.0 % PAGE_SIZE != 0 {
            return Err(PageError::InvalidAddress);
        }
        let (table, index, level, _) = self.find(store, address)?;
        if level != 0 {
            return Err(PageError::HugeConflict);
        }
        store.write(table, index, self.format.encode(physical, 0, permissions)?)?;
        Ok(table)
    }

    /// Replace one 4 KiB slot (`0..512`) inside an already-located L0 page table.
    #[inline]
    pub fn remap_l0_slot(
        &mut self,
        store: &mut impl TableStore,
        l0_table: PhysAddr,
        index: usize,
        physical: PhysAddr,
        permissions: Permissions,
    ) -> Result<(), PageError> {
        if physical.0 % PAGE_SIZE != 0 {
            return Err(PageError::InvalidAddress);
        }
        let encoded = self.format.encode(physical, 0, permissions)?;
        store.write(l0_table, index, encoded)
    }
    /// Copy every leaf mapping of `source` into this tree.
    ///
    /// The copy shares the source's physical data frames and their permission
    /// bits, so a second address space gets an identical kernel half without
    /// duplicating frame ownership. Only the table pages are newly allocated
    /// from `store`, and this tree owns them.
    pub fn copy_leaves(
        &mut self,
        store: &mut impl TableStore,
        source: &PageTables,
        source_store: &impl TableStore,
    ) -> Result<(), PageError> {
        if source.format != self.format {
            return Err(PageError::InvalidAddress);
        }
        let slots = if self.format == Format::LoongArch48 {
            2
        } else {
            1
        };
        for slot in 0..slots {
            // In LoongArch48, PGDH covers upper-half addresses whose L3 index bits
            // [47:39] already have bit 8 set (indices 256..511); starting base at 0
            // avoids double-adding (1 << 47) and canonicalizes slots 256..511 cleanly.
            let base = 0;
            self.copy_level(
                store,
                source,
                source_store,
                source.roots[slot],
                self.format.levels() - 1,
                base,
            )?;
        }
        Ok(())
    }
    fn copy_level(
        &mut self,
        store: &mut impl TableStore,
        source: &PageTables,
        source_store: &impl TableStore,
        source_table: PhysAddr,
        level: usize,
        base: usize,
    ) -> Result<(), PageError> {
        let span = 1usize << (12 + 9 * level);
        for index in 0..512 {
            let entry = source_store.read(source_table, index)?;
            if !source.format.is_present(entry, level) {
                continue;
            }
            let address = base + index * span;
            if source.format.leaf(entry, level) {
                let size = 1usize << (12 + 9 * level);
                let canonical = self.format.canonicalize(address);
                self.map(
                    &mut *store,
                    VirtAddr(canonical),
                    source.format.physical_at(entry, level),
                    size,
                    source.format.permissions(entry),
                )?;
            } else {
                if level == 0 {
                    return Err(PageError::InvalidTable);
                }
                let child = source.format.physical_at(entry, level);
                self.copy_level(store, source, source_store, child, level - 1, address)?;
            }
        }
        Ok(())
    }

    fn collect_low_leaves(
        source: &PageTables,
        source_store: &impl TableStore,
        table: PhysAddr,
        level: usize,
        base: usize,
        out: &mut [(usize, PhysAddr, usize, Permissions); 16],
        len: &mut usize,
    ) -> Option<()> {
        let span = 1usize << (12 + 9 * level);
        for index in 0..512 {
            let entry = source_store.read(table, index).ok()?;
            if !source.format.is_present(entry, level) {
                continue;
            }
            let address = base + index * span;
            if source.format.leaf(entry, level) {
                if *len >= out.len() {
                    return None;
                }
                let size = 1usize << (12 + 9 * level);
                let canonical = source.format.canonicalize(address);
                out[*len] = (
                    canonical,
                    source.format.physical_at(entry, level),
                    size,
                    source.format.permissions(entry),
                );
                *len += 1;
            } else {
                if level == 0 {
                    return None;
                }
                let child = source.format.physical_at(entry, level);
                Self::collect_low_leaves(
                    source,
                    source_store,
                    child,
                    level - 1,
                    address,
                    out,
                    len,
                )?;
            }
        }
        Some(())
    }

    /// Snapshot immutable kernel mappings above/below `user_va_end` (1 GiB) into
    /// a fixed-capacity zero-heap [`KernelSharePlan`]. Returns `None` if any
    /// slot count exceeds the inline capacity so callers fall back cleanly.
    pub fn capture_kernel_share(
        &self,
        source_store: &impl TableStore,
        user_va_end: usize,
    ) -> Option<KernelSharePlan> {
        if user_va_end != (1usize << 30) {
            return None;
        }
        let mut plan = KernelSharePlan {
            format: self.format,
            pgdh_root: self.roots[1],
            root_entries: [(0, 0); 16],
            root_len: 0,
            has_l3_0: false,
            l2_entries: [(0, 0); 16],
            l2_len: 0,
            low_leaves: [(0, PhysAddr(0), 0, Permissions::READ); 16],
            low_len: 0,
        };
        let top_level = self.format.levels() - 1;
        for idx in 1..512 {
            let entry = source_store.read(self.roots[0], idx).ok()?;
            if self.format.is_present(entry, top_level) {
                if plan.root_len >= plan.root_entries.len() {
                    return None;
                }
                plan.root_entries[plan.root_len] = (idx as u16, entry);
                plan.root_len += 1;
            }
        }
        match self.format {
            Format::Sv39 => {
                let slot0 = source_store.read(self.roots[0], 0).ok()?;
                if self.format.is_present(slot0, 2) {
                    if self.format.leaf(slot0, 2) {
                        plan.low_leaves[0] = (
                            0,
                            self.format.physical_at(slot0, 2),
                            1 << 30,
                            self.format.permissions(slot0),
                        );
                        plan.low_len = 1;
                    } else {
                        let child = self.format.physical_at(slot0, 2);
                        Self::collect_low_leaves(
                            self,
                            source_store,
                            child,
                            1,
                            0,
                            &mut plan.low_leaves,
                            &mut plan.low_len,
                        )?;
                    }
                }
            }
            Format::LoongArch48 => {
                let l3_0 = source_store.read(self.roots[0], 0).ok()?;
                if self.format.is_present(l3_0, 3) {
                    plan.has_l3_0 = true;
                    let src_l2 = self.format.physical_at(l3_0, 3);
                    for idx in 1..512 {
                        let entry = source_store.read(src_l2, idx).ok()?;
                        if self.format.is_present(entry, 2) {
                            if plan.l2_len >= plan.l2_entries.len() {
                                return None;
                            }
                            plan.l2_entries[plan.l2_len] = (idx as u16, entry);
                            plan.l2_len += 1;
                        }
                    }
                    let l2_0 = source_store.read(src_l2, 0).ok()?;
                    if self.format.is_present(l2_0, 2) {
                        if self.format.leaf(l2_0, 2) {
                            plan.low_leaves[0] = (
                                0,
                                self.format.physical_at(l2_0, 2),
                                1 << 30,
                                self.format.permissions(l2_0),
                            );
                            plan.low_len = 1;
                        } else {
                            let child = self.format.physical_at(l2_0, 2);
                            Self::collect_low_leaves(
                                self,
                                source_store,
                                child,
                                1,
                                0,
                                &mut plan.low_leaves,
                                &mut plan.low_len,
                            )?;
                        }
                    }
                }
            }
        }
        Some(plan)
    }

    /// Apply a pre-captured [`KernelSharePlan`] in O(non-zero entries) without
    /// scanning kernel page tables.
    pub fn apply_kernel_share(
        &mut self,
        store: &mut impl TableStore,
        plan: &KernelSharePlan,
    ) -> Result<(), PageError> {
        if plan.format != self.format {
            return Err(PageError::InvalidAddress);
        }
        for &(idx, entry) in &plan.root_entries[..plan.root_len] {
            store.write(self.roots[0], usize::from(idx), entry)?;
        }
        if self.format == Format::LoongArch48 && plan.has_l3_0 {
            let dst_l2 = store.allocate_table()?;
            store.write(self.roots[0], 0, self.format.pointer(dst_l2)?)?;
            for &(idx, entry) in &plan.l2_entries[..plan.l2_len] {
                store.write(dst_l2, usize::from(idx), entry)?;
            }
        }
        for &(va, pa, size, perms) in &plan.low_leaves[..plan.low_len] {
            self.map(store, VirtAddr(va), pa, size, perms)?;
        }
        Ok(())
    }

    /// Share immutable kernel page-table subtrees above `user_va_end` (1 GiB)
    /// directly by reference, copying only kernel leaves inside `[0, user_va_end)`.
    ///
    /// Callers must guarantee that `source_store` outlives `self`, remains
    /// immutable after sharing, and that `store` only reclaims frames it
    /// allocated itself (never borrowed kernel subtrees).
    pub fn share_kernel_mappings(
        &mut self,
        store: &mut impl TableStore,
        source: &PageTables,
        source_store: &impl TableStore,
        user_va_end: usize,
    ) -> Result<(), PageError> {
        if source.format != self.format || user_va_end != (1usize << 30) {
            return self.copy_leaves(store, source, source_store);
        }
        match self.format {
            Format::Sv39 => {
                // Sv39 L2 has 512 × 1 GiB slots; slot 0 is `[0, 1 GiB)`.
                // Slots 1..512 are immutable kernel subtrees shared directly.
                for idx in 1..512 {
                    let entry = source_store.read(source.roots[0], idx)?;
                    if source.format.is_present(entry, 2) {
                        store.write(self.roots[0], idx, entry)?;
                    }
                }
                let slot0 = source_store.read(source.roots[0], 0)?;
                if source.format.is_present(slot0, 2) {
                    if source.format.leaf(slot0, 2) {
                        self.map(
                            store,
                            VirtAddr(0),
                            source.format.physical_at(slot0, 2),
                            1 << 30,
                            source.format.permissions(slot0),
                        )?;
                    } else {
                        let child = source.format.physical_at(slot0, 2);
                        self.copy_level(store, source, source_store, child, 1, 0)?;
                    }
                }
                Ok(())
            }
            Format::LoongArch48 => {
                // PGDH (`roots[1]`) is 100% upper-half kernel space: share L3 entries directly.
                for idx in 0..512 {
                    let entry = source_store.read(source.roots[1], idx)?;
                    if source.format.is_present(entry, 3) {
                        store.write(self.roots[1], idx, entry)?;
                    }
                }
                // PGDL (`roots[0]`): L3 slots 1..512 are >= 512 GiB (kernel only).
                for idx in 1..512 {
                    let entry = source_store.read(source.roots[0], idx)?;
                    if source.format.is_present(entry, 3) {
                        store.write(self.roots[0], idx, entry)?;
                    }
                }
                // Inside PGDL L3[0], L2 slots 1..512 are >= 1 GiB (kernel RAM/text).
                let l3_0 = source_store.read(source.roots[0], 0)?;
                if source.format.is_present(l3_0, 3) {
                    let src_l2 = source.format.physical_at(l3_0, 3);
                    let dst_l2 = store.allocate_table()?;
                    store.write(self.roots[0], 0, self.format.pointer(dst_l2)?)?;
                    for idx in 1..512 {
                        let entry = source_store.read(src_l2, idx)?;
                        if source.format.is_present(entry, 2) {
                            store.write(dst_l2, idx, entry)?;
                        }
                    }
                    let l2_0 = source_store.read(src_l2, 0)?;
                    if source.format.is_present(l2_0, 2) {
                        if source.format.leaf(l2_0, 2) {
                            self.map(
                                store,
                                VirtAddr(0),
                                source.format.physical_at(l2_0, 2),
                                1 << 30,
                                source.format.permissions(l2_0),
                            )?;
                        } else {
                            let child = source.format.physical_at(l2_0, 2);
                            self.copy_level(store, source, source_store, child, 1, 0)?;
                        }
                    }
                }
                Ok(())
            }
        }
    }
}
