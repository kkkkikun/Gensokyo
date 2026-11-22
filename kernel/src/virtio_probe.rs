//! The focused probe of the memory mapped VirtIO slots.
//!
//! The probe observes the devices of the platform without touching them: it
//! maps the slots that the device tree describes, reads the four identity
//! registers of every slot and reports what it found. It writes no register,
//! it initializes no queue and it moves no data, so a device that sits
//! behind a slot is never disturbed.
//!
//! The probe checks the properties that do not depend on the configuration of
//! the machine: every slot answers with the magic value of the transport, the
//! device window stays outside the reach of a user program, a user page can
//! never replace it, and the user space gives its frames back. A violation is
//! an error of the probe, not a line in the report: the probe returns the
//! error and the kernel does not announce a successful boot.
//!
//! What the configuration of the machine is supposed to look like is checked
//! by the script that runs the probe, because only the caller knows which
//! device it attached to which slot.

use alloc::vec::Vec;
use core::fmt;

use gensokyo::boot::BootInfo;
use gensokyo::mm::owned::FramePool;
use gensokyo::mm::paging::{Permissions, PAGE_SIZE};
use gensokyo::mm::phys::IdentityRam;
use gensokyo::mm::user::{UserAddressSpace, UserError};

use crate::arch::virtio;
use crate::paging::KernelPaging;

/// Why the probe did not succeed.
///
/// Every variant is a property of the machine that the probe has to find. The
/// probe does not repair them and does not continue after one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeFailure {
    /// The device window of a slot could not be mapped.
    MappingFailed {
        /// The address of the slot.
        address: usize,
    },
    /// A slot answered with a magic value that is not the magic value of the
    /// transport.
    UnexpectedMagic {
        /// The address of the slot.
        address: usize,
        /// The value that the slot answered with.
        magic: u32,
    },
    /// The user space could not be built or did not get the kernel half.
    UserSpaceUnavailable,
    /// The device window is missing in the user space.
    WindowMissing {
        /// The address of the window.
        address: usize,
    },
    /// The device window is reachable from the user mode.
    WindowReachable {
        /// The address of the window.
        address: usize,
    },
    /// The mapping of the device window is not the mapping of the platform.
    ///
    /// The window of a slot is the slot itself: the physical address of the
    /// slot, one page of it and the permissions of a device. A mapping that
    /// says something else is not the window of the platform.
    WindowUnexpected {
        /// The address of the window.
        address: usize,
        /// The physical address of the mapping.
        physical: usize,
        /// The size of the mapping.
        size: usize,
        /// The permissions of the mapping.
        permissions: Permissions,
    },
    /// A user page replaced the device window.
    UserPageAccepted {
        /// The address of the window.
        address: usize,
    },
    /// The mapping of the device window changed.
    MappingChanged {
        /// The address of the window.
        address: usize,
    },
    /// The user space did not give its frames back.
    FramesLeaked {
        /// The number of free frames before the user space.
        before: usize,
        /// The number of free frames after the user space.
        after: usize,
    },
}

impl fmt::Display for ProbeFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MappingFailed { address } => {
                write!(formatter, "the device window at {address:#x} could not be mapped")
            }
            Self::UnexpectedMagic { address, magic } => write!(
                formatter,
                "the slot at {address:#x} answered with the magic value {magic:#x}"
            ),
            Self::UserSpaceUnavailable => {
                write!(formatter, "no user address space could be built")
            }
            Self::WindowMissing { address } => write!(
                formatter,
                "the device window at {address:#x} is missing in the user space"
            ),
            Self::WindowReachable { address } => write!(
                formatter,
                "the device window at {address:#x} is reachable from the user mode"
            ),
            Self::WindowUnexpected {
                address,
                physical,
                size,
                permissions,
            } => write!(
                formatter,
                "the device window at {address:#x} is mapped at {physical:#x} with {size} bytes and the permissions {permissions:?}"
            ),
            Self::UserPageAccepted { address } => {
                write!(formatter, "a user page replaced the device window at {address:#x}")
            }
            Self::MappingChanged { address } => {
                write!(formatter, "the mapping of the device window at {address:#x} changed")
            }
            Self::FramesLeaked { before, after } => write!(
                formatter,
                "the user space did not give its frames back: {before} free frames before, {after} after"
            ),
        }
    }
}

/// What the probe found on the slots of the platform.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// The number of candidates that the device tree described.
    pub candidates: usize,
    /// The number of candidates that the platform refused.
    pub refused: usize,
    /// The number of slots with a device behind them.
    pub present: usize,
    /// The number of block devices behind the slots.
    pub blocks: usize,
    /// The number of slots that answered with an unexpected magic value.
    pub unexpected_magic: usize,
}

/// Observe every slot that the device tree describes.
///
/// The slots are mapped as device windows of the kernel half, so the reads
/// reach the device itself and not the random access memory.
pub fn run(
    pool: &FramePool<'_>,
    ram: &IdentityRam,
    kernel: &mut KernelPaging<'_, '_>,
    info: &BootInfo,
) -> Result<Summary, ProbeFailure> {
    let candidates = info.virtio_mmio.as_slice();
    let mut summary = Summary {
        candidates: candidates.len(),
        ..Summary::default()
    };
    crate::println!(
        "Gensokyo: virtio probe: the device tree describes {} candidate(s)",
        summary.candidates
    );

    let mut mapped: Vec<usize> = Vec::new();
    for candidate in candidates.iter() {
        if !virtio::is_platform_slot(candidate.address, candidate.size) {
            // The platform of this kernel has one window of slots. A
            // candidate outside of it is refused instead of being mapped,
            // so that a device tree cannot make the kernel read an address
            // that was never checked.
            summary.refused += 1;
            crate::println!(
                "Gensokyo: virtio probe: the candidate at {:#x} is outside the platform window and was refused",
                candidate.address
            );
            continue;
        }
        if kernel
            .map_device(candidate.address, candidate.size)
            .is_err()
        {
            return Err(ProbeFailure::MappingFailed {
                address: candidate.address,
            });
        }
        mapped.push(candidate.address);
        // SAFETY: the slot was just mapped as a device window of the kernel
        // half, so the four registers are mapped, aligned and belong to the
        // device. The read does not write the device.
        let identity = unsafe { virtio::read_identity(candidate.address) };
        if identity.magic != virtio::MAGIC {
            return Err(ProbeFailure::UnexpectedMagic {
                address: candidate.address,
                magic: identity.magic,
            });
        }
        if identity.present() {
            summary.present += 1;
            if identity.is_block() {
                summary.blocks += 1;
            }
        }
        crate::println!(
            "Gensokyo: virtio probe: slot {} at {:#x}: magic={:#x} version={} ({}) deviceid={} vendorid={:#x}",
            virtio::slot_number(candidate.address).unwrap_or(0),
            candidate.address,
            identity.magic,
            identity.version,
            identity.transport_name(),
            identity.device_id,
            identity.vendor_id
        );
    }
    crate::println!(
        "Gensokyo: virtio probe: {} slot(s) with a device, {} block device(s), {} candidate(s) refused, {} slot(s) with an unexpected magic value",
        summary.present, summary.blocks, summary.refused, summary.unexpected_magic
    );

    check_user_isolation(pool, ram, kernel, &mapped)?;
    Ok(summary)
}

/// Check that a user program cannot reach the device window.
///
/// The user space copies the kernel half, so the device window is part of it.
/// The copy keeps the user bit clear, and a user page may not replace the
/// window.
fn check_user_isolation(
    pool: &FramePool<'_>,
    ram: &IdentityRam,
    kernel: &KernelPaging<'_, '_>,
    mapped: &[usize],
) -> Result<(), ProbeFailure> {
    if mapped.is_empty() {
        crate::println!("Gensokyo: virtio probe: no device window to check against the user mode");
        return Ok(());
    }
    let before = pool.free_frames();
    {
        let mut space = UserAddressSpace::new(crate::arch::paging::FORMAT, pool, ram)
            .map_err(|_| ProbeFailure::UserSpaceUnavailable)?;
        let (tables, store) = kernel.kernel_half();
        space
            .share_kernel_half(tables, store)
            .map_err(|_| ProbeFailure::UserSpaceUnavailable)?;
        for address in mapped {
            // The window of a slot is the whole mapping of the platform: the
            // physical address of the slot, one page of it and the
            // permissions of a device. The copy of the kernel half keeps the
            // data frame of the kernel and the user bit clear, so the user
            // mode cannot reach the window.
            let window = match space.mapping_at(*address) {
                Some(mapping) => mapping,
                None => return Err(ProbeFailure::WindowMissing { address: *address }),
            };
            if window.permissions.user {
                // The user bit of a window of the kernel half is clear, so a
                // user program cannot reach the window.
                return Err(ProbeFailure::WindowReachable { address: *address });
            }
            if window.physical.0 != *address
                || window.size != PAGE_SIZE
                || window.permissions != Permissions::DEVICE
            {
                return Err(ProbeFailure::WindowUnexpected {
                    address: *address,
                    physical: window.physical.0,
                    size: window.size,
                    permissions: window.permissions,
                });
            }
            crate::println!(
                "Gensokyo: virtio probe: the device window at {:#x} stays outside the user mode",
                address
            );
            // A user page must never replace the device window.
            match space.map_user_page(*address, Permissions::RW) {
                Err(UserError::AlreadyMapped) => {
                    crate::println!(
                        "Gensokyo: virtio probe: a user page at {:#x} was refused: AlreadyMapped",
                        address
                    );
                }
                Err(_) | Ok(_) => return Err(ProbeFailure::UserPageAccepted { address: *address }),
            }
            // The mapping of the window must be the same as before the
            // attempt of the user page: the same physical address, the same
            // size and the same permissions.
            match space.mapping_at(*address) {
                Some(after) if after == window => {}
                _ => return Err(ProbeFailure::MappingChanged { address: *address }),
            }
        }
        // The space is dropped here, so that its frames are free again.
    }
    let after = pool.free_frames();
    if before != after {
        return Err(ProbeFailure::FramesLeaked { before, after });
    }
    crate::println!(
        "Gensokyo: virtio probe: the user space gave its frames back: {} free frames",
        after
    );
    Ok(())
}
