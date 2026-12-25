//! RISC-V 64 OpenSBI boot handoff and DTB memory discovery.
//!
//! Parses the physical Flattened Device Tree passed by OpenSBI in `a1` before
//! Sv39 paging is enabled, extracting usable RAM intervals, reserved regions,
//! optional initrd, timer frequency, and QEMU `chosen/rng-seed` entropy.

use gensokyo::boot::{from_dtb_address, BootError, BootInfo, Region};

pub const MEMORY_SOURCE: &str = "opensbi-dtb";
pub const METADATA_MIN_ADDR: Option<usize> = None;

/// Discover QEMU virt RAM from the original OpenSBI entry arguments.
///
/// # Safety
/// The arguments must come from the supported firmware handoff, with a stable
/// readable DTB and physical addressing still active. Never accept user pointers.
#[inline(never)]
pub unsafe fn discover(args: [usize; 3]) -> Result<BootInfo, BootError> {
    // SAFETY: the supported OpenSBI boot protocol supplies a stable physical DTB
    // in a1; the kernel is still using physical addressing. This is not a user ptr.
    let mut info = unsafe { from_dtb_address(args[1]) }?;
    unsafe extern "C" {
        static kernel_start: u8;
    }
    // Conservative QEMU virt firmware envelope, in addition to DTB reservations.
    // Keep the OpenSBI image/scratch below the kernel even if not fully described.
    info.reserve(Region {
        start: 0x80000000,
        end: core::ptr::addr_of!(kernel_start) as usize,
    })?;
    Ok(info)
}
