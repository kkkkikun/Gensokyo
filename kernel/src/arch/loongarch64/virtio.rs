//! Read-only LoongArch64 PCIe ECAM validation and Bus 0 discovery.
//!
//! Validates the DTB `pci-host-ecam-generic` host bridge against platform
//! constants and RAM/reserved maps, maps ECAM into the high-half (`PGDH`) as
//! strongly ordered uncached `Permissions::DEVICE` memory, and scans Bus 0
//! without pulling in `virtio-drivers`.

#[cfg(feature = "virtio-probe")]
use alloc::vec::Vec;
use core::fmt;

use gensokyo::boot::{BootInfo, PciWindow, Region};
use gensokyo::mm::paging::{
    la64_pci_ecam_va, BLOCK_SIZE, LA64_PCI_ECAM_PHYS_START, LA64_PCI_MMIO_PHYS_END,
    LA64_PCI_MMIO_PHYS_START, PAGE_SIZE,
};
use gensokyo::mm::PhysAddr;
use gensokyo::paging::{PageError, Permissions};

use crate::paging::KernelPaging;

/// VirtIO PCI vendor identifier.
#[cfg(feature = "virtio-probe")]
pub const VIRTIO_VENDOR_ID: u16 = 0x1af4;
/// Transitional VirtIO network PCI device identifier.
#[cfg(feature = "virtio-probe")]
pub const VIRTIO_TRANSITIONAL_NET: u16 = 0x1000;
/// Transitional VirtIO block PCI device identifier.
#[cfg(feature = "virtio-probe")]
pub const VIRTIO_TRANSITIONAL_BLK: u16 = 0x1001;
/// Base PCI device identifier for non-transitional VirtIO 1.0+ devices.
#[cfg(feature = "virtio-probe")]
pub const VIRTIO_MODERN_BASE: u16 = 0x1040;
/// VirtIO network device type identifier.
#[cfg(feature = "virtio-probe")]
pub const VIRTIO_DEVICE_NET: u16 = 1;
/// VirtIO block device type identifier.
#[cfg(feature = "virtio-probe")]
pub const VIRTIO_DEVICE_BLK: u16 = 2;
/// Standard PCI vendor-specific capability identifier.
#[cfg(feature = "virtio-probe")]
pub const PCI_CAP_ID_VNDR: u8 = 0x09;
/// Bound on standard PCI configuration capability list traversal (256B / 4B).
#[cfg(feature = "virtio-probe")]
pub const MAX_CAP_STEPS: usize = 48;

/// Failure returned while validating or mapping the platform PCIe ECAM bridge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PciDiscoveryError {
    NoPciHost,
    InvalidPciHost(&'static str),
    EcamOverlapsMemory,
    EcamMappingFailed(PageError),
}

impl fmt::Display for PciDiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPciHost => write!(f, "no valid PCIe ECAM host bridge in device tree"),
            Self::InvalidPciHost(reason) => write!(f, "invalid PCIe host bridge: {reason}"),
            Self::EcamOverlapsMemory => {
                write!(
                    f,
                    "PCIe ECAM or MMIO window overlaps RAM or reserved memory"
                )
            }
            Self::EcamMappingFailed(err) => write!(f, "PCIe ECAM mapping failed: {err:?}"),
        }
    }
}

/// Validated and ECAM-mapped QEMU LoongArch64 `virt` PCIe host bridge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidatedPciHost {
    #[cfg_attr(not(feature = "virtio-probe"), allow(dead_code))]
    pub ecam_pa: usize,
    pub ecam_va: usize,
    #[cfg_attr(not(feature = "virtio-probe"), allow(dead_code))]
    pub ecam_size: usize,
    #[cfg_attr(not(feature = "virtio-probe"), allow(dead_code))]
    pub bus_start: u8,
    #[cfg_attr(not(feature = "virtio-probe"), allow(dead_code))]
    pub bus_end: u8,
    pub mmio32: PciWindow,
    pub dma_coherent: bool,
}

/// Single VirtIO capability BAR slice parsed from PCI config space.
#[cfg(feature = "virtio-probe")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtioCapRegion {
    pub bar: u8,
    pub offset: u32,
    pub length: u32,
}

/// Summary of the standard VirtIO PCI capabilities discovered on one function.
#[cfg(feature = "virtio-probe")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VirtioCaps {
    pub common: Option<VirtioCapRegion>,
    pub notify: Option<(VirtioCapRegion, u32)>,
    pub isr: Option<VirtioCapRegion>,
    pub device: Option<VirtioCapRegion>,
    pub cap_count: usize,
    pub cap_loop: bool,
}

/// Read-only description of one PCI function discovered on Bus 0.
#[cfg(feature = "virtio-probe")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciFunctionInfo {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_code: u32,
    pub header_type: u8,
    pub virtio_device_type: Option<u16>,
    pub caps: VirtioCaps,
}

/// Validate `BootInfo::pci_host` and map the ECAM window into `PGDH`.
pub fn validate_and_map_ecam(
    kernel: &mut KernelPaging<'_, '_>,
    info: &BootInfo,
) -> Result<ValidatedPciHost, PciDiscoveryError> {
    let host = info.pci_host.ok_or(PciDiscoveryError::NoPciHost)?;
    let ecam_size = host
        .ecam
        .end
        .checked_sub(host.ecam.start)
        .filter(|&size| size > 0)
        .ok_or(PciDiscoveryError::InvalidPciHost("empty ECAM window"))?;

    // Require canonical QEMU LoongArch virt ECAM base, >= 1 MiB for bus 0, and
    // 2 MiB block alignment so `PGDH` uses compact 2 MiB block mappings.
    if host.ecam.start != LA64_PCI_ECAM_PHYS_START
        || ecam_size < 0x10_0000
        || ecam_size % BLOCK_SIZE != 0
        || host.bus_start != 0
    {
        return Err(PciDiscoveryError::InvalidPciHost(
            "unexpected ECAM base, alignment, or bus_start",
        ));
    }

    let mmio32 = host
        .mmio32
        .ok_or(PciDiscoveryError::InvalidPciHost("missing mmio32 window"))?;
    if mmio32.pci_start != mmio32.cpu_start as u64
        || mmio32.cpu_start < LA64_PCI_MMIO_PHYS_START
        || mmio32
            .cpu_start
            .checked_add(mmio32.size)
            .is_none_or(|end| end > LA64_PCI_MMIO_PHYS_END)
        || mmio32.size < PAGE_SIZE
    {
        return Err(PciDiscoveryError::InvalidPciHost(
            "unsupported mmio32 translation or bounds",
        ));
    }

    let mmio_region = Region::from_size(mmio32.cpu_start, mmio32.size)
        .map_err(|_| PciDiscoveryError::InvalidPciHost("invalid mmio32 region"))?;
    if info.overlaps_memory_or_reserved(host.ecam) || info.overlaps_memory_or_reserved(mmio_region)
    {
        return Err(PciDiscoveryError::EcamOverlapsMemory);
    }

    let ecam_va = la64_pci_ecam_va(host.ecam.start, ecam_size).ok_or(
        PciDiscoveryError::InvalidPciHost("ECAM outside platform VA"),
    )?;

    match kernel.map_pci_window(ecam_va, host.ecam.start, ecam_size) {
        Ok(()) => {}
        Err(PageError::AlreadyMapped) => {
            let mapping = kernel
                .translate(ecam_va)
                .map_err(PciDiscoveryError::EcamMappingFailed)?;
            if mapping.physical != PhysAddr(host.ecam.start)
                || mapping.permissions != Permissions::DEVICE
            {
                return Err(PciDiscoveryError::EcamMappingFailed(
                    PageError::AlreadyMapped,
                ));
            }
        }
        Err(err) => return Err(PciDiscoveryError::EcamMappingFailed(err)),
    }

    Ok(ValidatedPciHost {
        ecam_pa: host.ecam.start,
        ecam_va,
        ecam_size,
        bus_start: host.bus_start,
        bus_end: host.bus_end,
        mmio32,
        dma_coherent: host.dma_coherent,
    })
}

/// Read one aligned 32-bit configuration register from a mapped ECAM window.
///
/// # Safety
/// `ecam_va` must map at least 1 MiB for Bus 0 (or the covered bus offset) in
/// kernel device memory (`Permissions::DEVICE`), with one CPU owning ECAM
/// discovery and interrupts disabled. `bus`, `device`, `function`, and `offset`
/// are bounds-checked before forming the pointer.
pub(crate) unsafe fn config_read32(
    ecam_va: usize,
    bus: u8,
    device: u8,
    function: u8,
    offset: u16,
) -> u32 {
    assert!(device < 32);
    assert!(function < 8);
    assert!(offset < 4096 && offset % 4 == 0);
    let byte_offset = ((bus as usize) << 20)
        | ((device as usize) << 15)
        | ((function as usize) << 12)
        | (offset as usize);
    // SAFETY: `ecam_va + byte_offset` is 4-byte aligned inside the mapped
    // `Permissions::DEVICE` ECAM window; volatile load cannot be reordered out.
    unsafe { ((ecam_va + byte_offset) as *const u32).read_volatile() }
}

#[cfg(feature = "virtio-probe")]
fn classify_virtio_device(vendor_id: u16, device_id: u16) -> Option<u16> {
    if vendor_id != VIRTIO_VENDOR_ID {
        return None;
    }
    match device_id {
        VIRTIO_TRANSITIONAL_NET => Some(VIRTIO_DEVICE_NET),
        VIRTIO_TRANSITIONAL_BLK => Some(VIRTIO_DEVICE_BLK),
        id if id >= VIRTIO_MODERN_BASE => Some(id - VIRTIO_MODERN_BASE),
        _ => None,
    }
}

/// Human-readable name for a VirtIO PCI device type identifier.
#[cfg(feature = "virtio-probe")]
pub fn virtio_device_type_name(kind: Option<u16>) -> &'static str {
    match kind {
        Some(VIRTIO_DEVICE_NET) => "net",
        Some(VIRTIO_DEVICE_BLK) => "block",
        Some(_) => "other",
        None => "none",
    }
}

#[cfg(feature = "virtio-probe")]
unsafe fn read_virtio_caps(ecam_va: usize, device: u8, function: u8) -> VirtioCaps {
    let mut caps = VirtioCaps::default();
    // SAFETY: caller validated mapped ECAM window for Bus 0 device/function.
    let status_cmd = unsafe { config_read32(ecam_va, 0, device, function, 0x04) };
    let status = (status_cmd >> 16) as u16;
    if (status & 0x0010) == 0 {
        return caps;
    }
    // SAFETY: same Bus 0 ECAM contract; offset 0x34 is capabilities pointer.
    let mut ptr = (unsafe { config_read32(ecam_va, 0, device, function, 0x34) } & 0xff) as u16;
    let mut visited = [0u64; 4];

    for _ in 0..MAX_CAP_STEPS {
        if ptr == 0 {
            break;
        }
        if !(0x40..=0xfc).contains(&ptr) || ptr % 4 != 0 {
            caps.cap_loop = true;
            break;
        }
        let idx = (ptr as usize) / 64;
        let bit = 1u64 << (ptr % 64);
        if visited[idx] & bit != 0 {
            caps.cap_loop = true;
            break;
        }
        visited[idx] |= bit;

        // SAFETY: `ptr` is aligned and inside [0x40, 0xfc] of function config space.
        let header = unsafe { config_read32(ecam_va, 0, device, function, ptr) };
        let cap_id = header as u8;
        let next_raw = (header >> 8) as u8;
        let cap_len = (header >> 16) as u8;
        let cfg_type = (header >> 24) as u8;

        if cap_id == PCI_CAP_ID_VNDR && cap_len >= 16 && ptr <= 0xf0 {
            // SAFETY: offsets +4, +8, +12 lie within standard 256B config header.
            let bar = unsafe { config_read32(ecam_va, 0, device, function, ptr + 4) } as u8;
            let offset = unsafe { config_read32(ecam_va, 0, device, function, ptr + 8) };
            let length = unsafe { config_read32(ecam_va, 0, device, function, ptr + 12) };
            let region = VirtioCapRegion {
                bar,
                offset,
                length,
            };
            match cfg_type {
                1 if caps.common.is_none() => caps.common = Some(region),
                2 if cap_len >= 20 && ptr <= 0xec && caps.notify.is_none() => {
                    // SAFETY: `ptr + 16 <= 0xfc`, aligned inside config space.
                    let mult = unsafe { config_read32(ecam_va, 0, device, function, ptr + 16) };
                    caps.notify = Some((region, mult));
                }
                3 if caps.isr.is_none() => caps.isr = Some(region),
                4 if caps.device.is_none() => caps.device = Some(region),
                _ => {}
            }
        }
        caps.cap_count += 1;
        if next_raw == 0 {
            break;
        }
        ptr = u16::from(next_raw);
    }
    caps
}

/// Enumerate all present PCI functions on Bus 0 without issuing configuration writes.
#[cfg(feature = "virtio-probe")]
pub fn scan_bus0(host: &ValidatedPciHost) -> Vec<PciFunctionInfo> {
    let mut found = Vec::new();
    for device in 0..32u8 {
        // SAFETY: `host.ecam_va` covers Bus 0 in mapped kernel device memory.
        let vd0 = unsafe { config_read32(host.ecam_va, 0, device, 0, 0x00) };
        let vendor0 = vd0 as u16;
        if vendor0 == 0xffff || vendor0 == 0x0000 {
            continue;
        }
        // SAFETY: function 0 header is present and mapped.
        let hdr0 = unsafe { config_read32(host.ecam_va, 0, device, 0, 0x0c) };
        let multi = ((hdr0 >> 16) as u8 & 0x80) != 0;
        let max_fn = if multi { 8 } else { 1 };

        for function in 0..max_fn {
            let vd = if function == 0 {
                vd0
            } else {
                // SAFETY: `host.ecam_va` covers all Bus 0 functions.
                unsafe { config_read32(host.ecam_va, 0, device, function, 0x00) }
            };
            let vendor_id = vd as u16;
            if vendor_id == 0xffff || vendor_id == 0x0000 {
                continue;
            }
            let device_id = (vd >> 16) as u16;
            // SAFETY: present PCI function on Bus 0.
            let rev_class = unsafe { config_read32(host.ecam_va, 0, device, function, 0x08) };
            let class_code = rev_class >> 8;
            let hdr_word = if function == 0 {
                hdr0
            } else {
                // SAFETY: present PCI function on Bus 0.
                unsafe { config_read32(host.ecam_va, 0, device, function, 0x0c) }
            };
            let header_type = ((hdr_word >> 16) as u8) & 0x7f;
            let virtio_device_type = classify_virtio_device(vendor_id, device_id);
            let caps = if virtio_device_type.is_some() && header_type == 0 {
                // SAFETY: `host.ecam_va` maps Bus 0 and function header_type == 0.
                unsafe { read_virtio_caps(host.ecam_va, device, function) }
            } else {
                VirtioCaps::default()
            };

            found.push(PciFunctionInfo {
                bus: 0,
                device,
                function,
                vendor_id,
                device_id,
                class_code,
                header_type,
                virtio_device_type,
                caps,
            });
        }
    }
    found
}
