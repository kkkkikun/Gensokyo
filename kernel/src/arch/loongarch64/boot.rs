//! LoongArch 64 QEMU direct-boot EFI system table and DTB memory discovery.
//!
//! Locates the UEFI `DEVICE_TREE_GUID` and optional `INITRD_GUID` configuration
//! tables passed in `a2` while direct physical addressing (`DA=1, PG=0`) is
//! active, and parses usable RAM, reserved windows, and PCIe ECAM host metadata.

use gensokyo::boot::{from_dtb_address, BootError, BootInfo, Region};

pub const MEMORY_SOURCE: &str = "efi-dtb";
/// Minimum physical address for allocator bitmap metadata so it stays in
/// identity-mapped high RAM across the LoongArch64 paging transition.
pub const METADATA_MIN_ADDR: Option<usize> = Some(0x8000_0000);
const BOOT_ROM_END: usize = 1024 * 1024;
const EFI_SIGNATURE: u64 = 0x5453595320494249;
// UEFI DEVICE_TREE_GUID in its stored mixed-endian byte representation.
const DTB_GUID: [u8; 16] = [
    0xd5, 0x21, 0xb6, 0xb1, 0x9c, 0xf1, 0xa5, 0x41, 0x83, 0x0b, 0xd9, 0x15, 0x2c, 0x69, 0xaa, 0xe0,
];
const INITRD_GUID: [u8; 16] = [
    0x27, 0xe4, 0x68, 0x55, 0xfc, 0x68, 0x3d, 0x4f, 0xac, 0x74, 0xca, 0x55, 0x52, 0x31, 0xcc, 0x68,
];

/// Discover RAM and boot payloads from QEMU's direct-boot EFI handoff.
///
/// # Safety
/// QEMU must have populated the readable boot-info RAM window and complete DTB
/// described by these original entry arguments. Physical addressing must remain
/// active; numerical bounds checks cannot prove arbitrary pointers readable.
#[inline(never)]
pub unsafe fn discover(args: [usize; 3]) -> Result<BootInfo, BootError> {
    // This adapter supports QEMU 10.0.2 direct ELF boot, not general UEFI boot.
    // QEMU places the system/configuration tables in RAM [0, 1 MiB).
    if args[0] != 1 {
        return Err(BootError::Unsupported("LoongArch boot protocol"));
    }
    let table = args[2];
    check_rom(table, 120)?;
    // SAFETY: QEMU's boot contract makes this ROM-backed RAM stable/readable;
    // all accesses are bounded to the boot-info window, with no live mutations.
    let bytes = unsafe { core::slice::from_raw_parts(table as *const u8, 120) };
    if little_u64(bytes, 0) != EFI_SIGNATURE {
        return Err(BootError::Malformed("EFI system table signature"));
    }
    // Offsets are from QEMU's 64-bit efi_system_table, including ABI padding.
    let count = usize::try_from(little_u64(bytes, 104)).map_err(|_| BootError::Overflow)?;
    let configurations =
        usize::try_from(little_u64(bytes, 112)).map_err(|_| BootError::Overflow)?;
    if !(1..=32).contains(&count) {
        return Err(BootError::Malformed("EFI table count"));
    }
    let len = count.checked_mul(24).ok_or(BootError::Overflow)?;
    check_rom(configurations, len)?;
    // SAFETY: same firmware contract and bounded boot-info window as above.
    let entries = unsafe { core::slice::from_raw_parts(configurations as *const u8, len) };
    let mut dtb = None;
    let mut initrd = None;
    let mut initrd_table_seen = false;
    for entry in entries.chunks_exact(24) {
        if entry[..16] == DTB_GUID {
            if dtb.is_some() {
                return Err(BootError::Malformed("duplicate DTB GUID"));
            }
            dtb = Some(usize::try_from(little_u64(entry, 16)).map_err(|_| BootError::Overflow)?);
        } else if entry[..16] == INITRD_GUID {
            if initrd_table_seen {
                return Err(BootError::Malformed("duplicate initrd GUID"));
            }
            initrd_table_seen = true;
            let pointer =
                usize::try_from(little_u64(entry, 16)).map_err(|_| BootError::Overflow)?;
            check_rom(pointer, 16)?;
            // SAFETY: QEMU stores this descriptor in the same stable, bounded
            // boot-info RAM window. It contains no callable firmware services.
            let descriptor = unsafe { core::slice::from_raw_parts(pointer as *const u8, 16) };
            let base =
                usize::try_from(little_u64(descriptor, 0)).map_err(|_| BootError::Overflow)?;
            let size =
                usize::try_from(little_u64(descriptor, 8)).map_err(|_| BootError::Overflow)?;
            if size != 0 {
                initrd = Some(Region::from_size(base, size)?);
            }
        }
    }
    let address = dtb.ok_or(BootError::Malformed("missing EFI DTB table"))?;
    // SAFETY: the firmware configuration table identifies the complete stable
    // physical DTB. The generic reader validates its size and internal offsets.
    let mut info = unsafe { from_dtb_address(address) }?;
    if let Some(region) = initrd {
        if info.initrd.is_some_and(|from_dtb| from_dtb != region) {
            return Err(BootError::Malformed("conflicting initrd descriptors"));
        }
        info.reserve(region)?;
        info.initrd = Some(region);
    }
    info.reserve(Region {
        start: 0,
        end: BOOT_ROM_END,
    })?;
    Ok(info)
}

fn check_rom(start: usize, size: usize) -> Result<(), BootError> {
    if start == 0 {
        return Err(BootError::Malformed("null EFI table pointer"));
    }
    if start.checked_add(size).ok_or(BootError::Overflow)? > BOOT_ROM_END {
        return Err(BootError::Unsupported(
            "EFI tables outside QEMU boot window",
        ));
    }
    Ok(())
}

fn little_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}
