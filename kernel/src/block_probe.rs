//! The probe of the block device of the platform.
//!
//! The probe finds the block device behind a slot of the platform, takes it
//! over and reads a few sectors of it. It prints the bytes that it read, and
//! the script that runs the probe compares them with the bytes of the file
//! that it attached: the driver knows nothing about the content of the file
//! and nothing about the sectors that the script wants to see.
//!
//! The probe reads only. It never writes a sector, and the file that the
//! script attaches is read only for the device.

#[cfg(not(feature = "block-timeout"))]
use alloc::format;
#[cfg(not(feature = "block-timeout"))]
use alloc::string::String;
#[cfg(feature = "block-budget")]
use alloc::vec::Vec;
use core::fmt;

use virtio_drivers::device::blk::SECTOR_SIZE;
#[cfg(feature = "block-budget")]
use virtio_drivers::{BufferDirection, Hal};

use gensokyo::boot::BootInfo;
use gensokyo::mm::dma;
#[cfg(feature = "block-budget")]
use gensokyo::mm::dma::GensokyoHal;
#[cfg(target_arch = "riscv64")]
use gensokyo::mm::paging::PageError;

use crate::arch::block::{BlockDevice, BlockError};
#[cfg(target_arch = "riscv64")]
use crate::arch::virtio;
use crate::paging::KernelPaging;

/// The sectors that the probe reads.
///
/// The sectors are the ones that the script fills with a pattern of its own.
/// The probe reads the first one twice, so that a second request shows that
/// the memory of the request is given back and used again.
#[cfg(not(feature = "block-timeout"))]
const SECTORS: [u64; 3] = [0, 2, 7];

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
    /// A sector could not be read.
    #[cfg(not(feature = "block-timeout"))]
    ReadFailed {
        /// The sector of the read.
        sector: u64,
        /// The reason of the failure.
        error: BlockError,
    },
    /// A sector outside of the device was read.
    #[cfg(not(feature = "block-timeout"))]
    OutOfRangeAccepted {
        /// The sector of the read.
        sector: u64,
    },
    /// A read outside of the device reached the device.
    RequestCountChanged {
        /// The number of the requests before the read.
        before: usize,
        /// The number of the requests after the read.
        after: usize,
    },
    /// The arena of the memory of the devices is not inside the image of the
    /// kernel.
    ArenaOutsideImage,
    /// The lease of the arena could not be taken.
    #[cfg(feature = "block-budget")]
    LeaseFailed,
    /// A read was not refused although the arena had no room for it.
    #[cfg(feature = "block-budget")]
    BudgetNotRefused,
    /// The buffer of a refused read was changed.
    #[cfg(feature = "block-budget")]
    BufferChanged,
    /// The arena did not come back to the state of the queue of the device.
    #[cfg(feature = "block-budget")]
    ArenaNotRestored,
    /// The driver did not report that it did not confirm the request.
    #[cfg(feature = "block-timeout")]
    TimeoutNotReported,
    /// A read was accepted although the driver had stopped.
    #[cfg(feature = "block-timeout")]
    SecondReadAccepted,
    /// The device of the platform was taken over twice.
    #[cfg(feature = "block-timeout")]
    OpenedTwice,
    /// The driver did not keep the device and the request after the drop.
    #[cfg(feature = "block-timeout")]
    DeviceNotRetained,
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
            #[cfg(not(feature = "block-timeout"))]
            Self::ReadFailed { sector, error } => {
                write!(
                    formatter,
                    "the sector {sector} could not be read: {error:?}"
                )
            }
            #[cfg(not(feature = "block-timeout"))]
            Self::OutOfRangeAccepted { sector } => {
                write!(
                    formatter,
                    "the sector {sector} was read although it is outside of the device"
                )
            }
            Self::RequestCountChanged { before, after } => write!(
                formatter,
                "the number of the requests changed from {before} to {after} without a request"
            ),
            Self::ArenaOutsideImage => write!(
                formatter,
                "the arena of the memory of the devices is not inside the image of the kernel"
            ),
            #[cfg(feature = "block-budget")]
            Self::LeaseFailed => write!(formatter, "the lease of the arena could not be taken"),
            #[cfg(feature = "block-budget")]
            Self::BudgetNotRefused => write!(
                formatter,
                "a read was not refused although the arena had no room for it"
            ),
            #[cfg(feature = "block-budget")]
            Self::BufferChanged => {
                write!(formatter, "the buffer of a refused read was changed")
            }
            #[cfg(feature = "block-budget")]
            Self::ArenaNotRestored => write!(
                formatter,
                "the arena did not come back to the state of the queue of the device"
            ),
            #[cfg(feature = "block-timeout")]
            Self::TimeoutNotReported => write!(
                formatter,
                "the driver did not report that it did not confirm the request"
            ),
            #[cfg(feature = "block-timeout")]
            Self::SecondReadAccepted => write!(
                formatter,
                "a read was accepted although the driver had stopped"
            ),
            #[cfg(feature = "block-timeout")]
            Self::OpenedTwice => {
                write!(formatter, "the device of the platform was taken over twice")
            }
            #[cfg(feature = "block-timeout")]
            Self::DeviceNotRetained => write!(
                formatter,
                "the driver did not keep the device and the request after the drop"
            ),
        }
    }
}

/// Whether the arena of the memory of the devices is inside the image of the
/// kernel, in the part that the boot reserved.
///
/// The arena is a static of the kernel, so it lies in the image. The boot
/// reserves the whole image, so the frame pool never hands the pages of the
/// arena out. The arena also lies in the part of the image that holds no
/// initialized data, so its pages are not stored in the file of the kernel.
fn arena_is_reserved() -> bool {
    let base = dma::base_address();
    // The symbols are the boundaries of the sections of the image of the
    // kernel. A raw pointer to them is taken, so no reference to a mutable
    // static is created.
    let (bss_start, bss_end, image_start, image_end) = (
        core::ptr::addr_of!(crate::bss_start) as usize,
        core::ptr::addr_of!(crate::bss_end) as usize,
        core::ptr::addr_of!(crate::kernel_start) as usize,
        core::ptr::addr_of!(crate::kernel_end) as usize,
    );
    let Some(end) = base.checked_add(dma::ARENA_BYTES) else {
        return false;
    };
    base >= bss_start && end <= bss_end && base >= image_start && end <= image_end
}

/// Take the block device behind a slot of the platform.
#[cfg(target_arch = "riscv64")]
fn open_platform_device(
    kernel: &mut KernelPaging<'_, '_>,
    info: &BootInfo,
) -> Result<Option<(BlockDevice, usize)>, ProbeFailure> {
    let mut address = None;
    for candidate in info.virtio_mmio.as_slice() {
        if !virtio::is_platform_slot(candidate.address, candidate.size) {
            // The platform of this kernel has one window of slots. A
            // candidate outside of it is not a device of this platform.
            continue;
        }
        match kernel.map_device(candidate.address, candidate.size) {
            Ok(()) => {}
            // The window of the slot is already mapped, when the observation
            // of the slots ran before this probe.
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
            // Only the legacy transport has been measured on this platform.
            // A device of the modern transport is refused, not guessed.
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

    let Some(address) = address else {
        return Ok(None);
    };
    crate::println!("Gensokyo: block probe: the block device is at {address:#x}");
    // SAFETY: the slot is mapped as a device window of the kernel half, and
    // the device behind it answered with the identity of a block device of
    // the legacy transport.
    let device = unsafe { BlockDevice::open(address) }
        .map_err(|error| ProbeFailure::OpenFailed { error })?;
    Ok(Some((device, address)))
}

#[cfg(target_arch = "loongarch64")]
fn open_platform_device(
    kernel: &mut KernelPaging<'_, '_>,
    info: &BootInfo,
) -> Result<Option<(BlockDevice, ())>, ProbeFailure> {
    match BlockDevice::open(kernel, info) {
        Ok(device) => {
            let (bus, dev, func) = device.bdf();
            let (bar, pa, size) = device.primary_bar();
            crate::println!(
                "Gensokyo: block probe: the block device is at pci {bus:02x}:{dev:02x}.{func} (bar{bar}={pa:#x} size={size:#x})"
            );
            Ok(Some((device, ())))
        }
        Err(BlockError::NoDevice) => Ok(None),
        Err(BlockError::MoreThanOneBlock) => Err(ProbeFailure::MoreThanOneBlock),
        Err(error) => Err(ProbeFailure::OpenFailed { error }),
    }
}

#[cfg(all(feature = "block-timeout", target_arch = "riscv64"))]
unsafe fn reopen_platform_device(
    _kernel: &mut KernelPaging<'_, '_>,
    _info: &BootInfo,
    address: usize,
) -> Result<BlockDevice, BlockError> {
    // SAFETY: caller passes the mapped legacy MMIO platform slot address.
    unsafe { BlockDevice::open(address) }
}

#[cfg(all(feature = "block-timeout", target_arch = "loongarch64"))]
unsafe fn reopen_platform_device(
    kernel: &mut KernelPaging<'_, '_>,
    info: &BootInfo,
    _target: (),
) -> Result<BlockDevice, BlockError> {
    BlockDevice::open(kernel, info)
}

/// The bytes of a buffer as a string of hexadecimal digits.
#[cfg(not(feature = "block-timeout"))]
fn hexadecimal(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

/// Read a few sectors of the block device of the platform.
///
/// The probe returns an error when the platform does not behave as it has to,
/// so that the boot does not announce a success that did not happen.
pub fn run(kernel: &mut KernelPaging<'_, '_>, info: &BootInfo) -> Result<(), ProbeFailure> {
    let Some(opened) = open_platform_device(kernel, info)? else {
        crate::println!(
            "Gensokyo: block probe: no block device behind a slot of the platform: NoDevice"
        );
        // The arena is untouched: no device took a queue and no request was
        // built.
        arena_report();
        return Ok(());
    };
    #[cfg(not(feature = "block-timeout"))]
    let (mut device, _target) = opened;
    #[cfg(feature = "block-timeout")]
    let (device, target) = opened;
    crate::println!(
        "Gensokyo: block probe: the capacity is {} sector(s), the device is {}",
        device.capacity(),
        if device.readonly() {
            "read only"
        } else {
            "writable"
        }
    );

    // The arena has to be inside the image of the kernel, in the part that
    // the boot reserved, so that the frame pool never hands its pages out.
    if !arena_is_reserved() {
        return Err(ProbeFailure::ArenaOutsideImage);
    }
    crate::println!(
        "Gensokyo: block probe: the arena is at {:#x}, inside the reserved image of the kernel",
        dma::base_address()
    );
    // The state of the arena before the reads. The report after the reads has
    // to be the same: the memory of a request is given back when the request
    // is complete.
    arena_report();

    // The test of the budget of the arena. It runs before the reads, so that
    // the reads show that the arena is usable again after the leases are
    // given back.
    #[cfg(feature = "block-budget")]
    budget_test(&mut device)?;

    // The test of a request that the driver did not confirm owns the device
    // and drops it, so it is the last thing that the probe does.
    #[cfg(feature = "block-timeout")]
    let result = timeout_test(device, kernel, info, target);
    #[cfg(not(feature = "block-timeout"))]
    let result = {
        let mut buffer = [0u8; SECTOR_SIZE];
        for sector in SECTORS {
            read_and_report(&mut device, sector, &mut buffer)?;
        }
        // The same sector again: the memory of the request has to be free
        // after the first read.
        read_and_report(&mut device, SECTORS[0], &mut buffer)?;

        // A sector outside of the device is refused before the request is
        // built, so the device is never asked for a sector that it does not
        // have.
        let outside = device.capacity();
        let before = device.submitted();
        match device.read_sector(outside, &mut buffer) {
            Err(BlockError::OutOfRange) => crate::println!(
                "Gensokyo: block probe: the sector {outside} is out of range: OutOfRange"
            ),
            Ok(()) => return Err(ProbeFailure::OutOfRangeAccepted { sector: outside }),
            Err(error) => {
                return Err(ProbeFailure::ReadFailed {
                    sector: outside,
                    error,
                })
            }
        }
        let after = device.submitted();
        if before != after {
            return Err(ProbeFailure::RequestCountChanged { before, after });
        }
        crate::println!(
            "Gensokyo: block probe: the device received {after} request(s), the refused sector reached it none"
        );
        crate::println!(
            "Gensokyo: block probe: the driver keeps {} byte(s) of a request that the device did not complete",
            device.retained_data_bytes()
        );
        arena_report();
        Ok(())
    };
    result
}

/// Report the state of the arena of the memory of the devices.
fn arena_report() {
    crate::println!(
        "Gensokyo: block probe: the arena uses {} of {} page(s), {} live allocation(s), {} failure(s)",
        dma::used_pages(),
        dma::ARENA_PAGES,
        dma::live_allocations(),
        dma::faults()
    );
}

/// Read one sector and report the bytes that were read.
#[cfg(not(feature = "block-timeout"))]
fn read_and_report(
    device: &mut BlockDevice,
    sector: u64,
    buffer: &mut [u8; SECTOR_SIZE],
) -> Result<(), ProbeFailure> {
    match device.read_sector(sector, buffer) {
        Ok(()) => {
            crate::println!(
                "Gensokyo: block probe: sector {sector}: {}",
                hexadecimal(buffer)
            );
            Ok(())
        }
        Err(error) => Err(ProbeFailure::ReadFailed { sector, error }),
    }
}

/// The test of the budget of the arena.
///
/// The test takes a lease of the arena with the allocation of the HAL of the
/// library, so that the pages of the arena or its records run out. The
/// driver has to refuse the request before it builds it, and the arena has to
/// be the same again after the lease is given back.
///
/// The test exists only in a build with the feature `block-budget`: a build
/// without the feature has no injection of any kind.
#[cfg(feature = "block-budget")]
fn budget_test(device: &mut BlockDevice) -> Result<(), ProbeFailure> {
    // The pages of the arena run out. The lease takes all but three pages,
    // so that a request, which needs four pages, does not fit any more.
    let lease_pages = dma::free_pages().saturating_sub(3);
    // The lease is an allocation of the arena, made through the HAL of the
    // library, and it is given back with the same three values.
    let (paddr, vaddr) = <GensokyoHal as Hal>::dma_alloc(lease_pages, BufferDirection::Both);
    if paddr == 0 {
        return Err(ProbeFailure::LeaseFailed);
    }
    crate::println!(
        "Gensokyo: block probe: the budget test: the lease took {lease_pages} page(s) of the arena"
    );
    refuse_and_report(device, "the pages of the arena")?;
    // SAFETY: the lease is given back with the same three values that the
    // allocation returned.
    let released = unsafe { <GensokyoHal as Hal>::dma_dealloc(paddr, vaddr, lease_pages) };
    if released != 0 {
        return Err(ProbeFailure::LeaseFailed);
    }

    // The records of the bookkeeping run out. The leases take all but three
    // records, so that a request, which needs four records, does not fit any
    // more. The pages are still enough for a request.
    let leases = dma::free_records().saturating_sub(3);
    let mut taken = Vec::new();
    for _ in 0..leases {
        // Every lease is an allocation of the arena, made through the HAL of
        // the library, and it is given back with the same three values.
        let (paddr, vaddr) = <GensokyoHal as Hal>::dma_alloc(1, BufferDirection::Both);
        if paddr == 0 {
            return Err(ProbeFailure::LeaseFailed);
        }
        taken.push((paddr, vaddr));
    }
    crate::println!(
        "Gensokyo: block probe: the budget test: {leases} lease(s) took the records of the arena"
    );
    refuse_and_report(device, "the records of the arena")?;
    for (paddr, vaddr) in taken {
        // SAFETY: the lease is given back with the same three values that
        // the allocation returned.
        let released = unsafe { <GensokyoHal as Hal>::dma_dealloc(paddr, vaddr, 1) };
        if released != 0 {
            return Err(ProbeFailure::LeaseFailed);
        }
    }

    // The arena has to be the state of the queue of the device again, so
    // that a request fits once more.
    if dma::used_pages() != QUEUE_PAGES || dma::live_allocations() != QUEUE_RECORDS {
        return Err(ProbeFailure::ArenaNotRestored);
    }
    crate::println!(
        "Gensokyo: block probe: the budget test: the arena came back: {} of {} page(s), {} live allocation(s)",
        dma::used_pages(),
        dma::ARENA_PAGES,
        dma::live_allocations()
    );
    Ok(())
}

/// The number of the pages that the queue of the device holds.
#[cfg(feature = "block-budget")]
const QUEUE_PAGES: usize = 2;

/// The number of the records of the bookkeeping that the queue of the device
/// holds.
#[cfg(all(feature = "block-budget", target_arch = "riscv64"))]
const QUEUE_RECORDS: usize = 1;

/// Modern VirtIO-PCI splits driver_to_device and device_to_driver queue areas
/// into two HAL DMA allocations (still totaling two 4 KiB pages).
#[cfg(all(feature = "block-budget", target_arch = "loongarch64"))]
const QUEUE_RECORDS: usize = 2;

#[cfg(all(feature = "block-timeout", target_arch = "riscv64"))]
type ReopenTarget = usize;

#[cfg(all(feature = "block-timeout", target_arch = "loongarch64"))]
type ReopenTarget = ();

/// A read that the arena has no room for.
///
/// The read has to be refused before the device is touched: the number of the
/// requests does not change, the arena does not get a new record, the arena
/// does not count a failure and the buffer of the caller is not changed.
#[cfg(feature = "block-budget")]
fn refuse_and_report(device: &mut BlockDevice, what: &str) -> Result<(), ProbeFailure> {
    let submitted = device.submitted();
    let records = dma::live_allocations();
    let faults = dma::faults();
    let mut buffer = [0xAAu8; SECTOR_SIZE];
    match device.read_sector(0, &mut buffer) {
        Err(BlockError::NoMemory) => {}
        _ => return Err(ProbeFailure::BudgetNotRefused),
    }
    if device.submitted() != submitted {
        return Err(ProbeFailure::RequestCountChanged {
            before: submitted,
            after: device.submitted(),
        });
    }
    if dma::live_allocations() != records {
        return Err(ProbeFailure::ArenaNotRestored);
    }
    if dma::faults() != faults {
        return Err(ProbeFailure::ArenaNotRestored);
    }
    if !buffer.iter().all(|byte| *byte == 0xAA) {
        return Err(ProbeFailure::BufferChanged);
    }
    crate::println!(
        "Gensokyo: block probe: the budget test: {what} are exhausted: the read was refused: NoMemory, the requests submitted: {submitted}, the buffer was not changed"
    );
    Ok(())
}

/// The test of a request that the driver did not confirm.
///
/// The test submits a real request, but the driver does not trust the
/// completion that the device reports, so it waits for the real deadline and
/// takes the path of a request that it did not confirm.
///
/// The test does not show that the device failed: the device may well have
/// completed the request. It shows that the driver did not confirm the
/// completion, and what the driver does then: it keeps the device, the queue
/// and the request, and it refuses every further request.
///
/// The data of the request that is pending is not read: the driver never
/// confirmed it.
///
/// The test exists only in a build with the feature `block-timeout`: a build
/// without the feature always trusts the completion of the device.
#[cfg(feature = "block-timeout")]
fn timeout_test(
    mut device: BlockDevice,
    kernel: &mut KernelPaging<'_, '_>,
    info: &BootInfo,
    target: ReopenTarget,
) -> Result<(), ProbeFailure> {
    crate::println!(
        "Gensokyo: block probe: the timeout test: the driver does not trust the completion of the device"
    );
    let arena_before = (dma::used_pages(), dma::live_allocations());
    let mut buffer = [0u8; SECTOR_SIZE];
    crate::arch::block::ignore_completion(true);
    match device.read_sector(0, &mut buffer) {
        Err(BlockError::Timeout) => {}
        _ => return Err(ProbeFailure::TimeoutNotReported),
    }
    let submitted = device.submitted();
    crate::println!(
        "Gensokyo: block probe: the timeout test: the request was not confirmed: Timeout, the requests submitted: {submitted}"
    );
    // The driver has stopped: a second read is refused before the device is
    // touched, and the number of the requests does not change.
    match device.read_sector(0, &mut buffer) {
        Err(BlockError::Stuck) => {}
        _ => return Err(ProbeFailure::SecondReadAccepted),
    }
    if device.submitted() != submitted {
        return Err(ProbeFailure::RequestCountChanged {
            before: submitted,
            after: device.submitted(),
        });
    }
    crate::println!(
        "Gensokyo: block probe: the timeout test: the second read was refused: Stuck, the requests submitted: {}",
        device.submitted()
    );
    let retained_address = device.retained_context_address();
    let retained_data = device.retained_data_bytes();
    let retained_context = device.retained_context_bytes();
    crate::println!(
        "Gensokyo: block probe: the timeout test: the kept request is at {retained_address:#x}, with {retained_data} data byte(s) and {retained_context} context byte(s)"
    );
    let arena_with_request = (dma::used_pages(), dma::live_allocations());
    crate::println!(
        "Gensokyo: block probe: the timeout test: the arena uses {} of {} page(s), {} live allocation(s), {} failure(s)",
        arena_with_request.0,
        dma::ARENA_PAGES,
        arena_with_request.1,
        dma::faults()
    );
    // The heap holds the driver and the request that the device did not
    // complete. The state of the heap is the one that has to be the same
    // after the drop of the driver.
    let heap_with_request = crate::heap::stats();
    crate::println!(
        "Gensokyo: block probe: the timeout test: the heap holds {} allocation(s) and {} free byte(s)",
        heap_with_request.allocations,
        heap_with_request.free
    );

    // The driver is dropped. The driver does not give the memory of the queue
    // of the device back and it does not drop the request that the device did
    // not complete, so the arena and the heap have to hold the same memory
    // after the drop as before it.
    drop(device);
    let arena_after = (dma::used_pages(), dma::live_allocations());
    let heap_after = crate::heap::stats();
    if arena_after != arena_with_request
        || heap_after.allocations != heap_with_request.allocations
        || heap_after.free != heap_with_request.free
    {
        return Err(ProbeFailure::DeviceNotRetained);
    }
    crate::println!("Gensokyo: block probe: the timeout test: the driver was dropped");
    crate::println!(
        "Gensokyo: block probe: the timeout test: the arena uses {} of {} page(s), {} live allocation(s), {} failure(s)",
        arena_after.0,
        dma::ARENA_PAGES,
        arena_after.1,
        dma::faults()
    );
    crate::println!(
        "Gensokyo: block probe: the timeout test: the heap holds {} allocation(s) and {} free byte(s)",
        heap_after.allocations,
        heap_after.free
    );
    if arena_after == arena_before {
        crate::println!(
            "Gensokyo: block probe: the timeout test: the arena holds the memory of the queue of the device"
        );
    }
    // The device of the platform was taken over once, and the claim is never
    // given back: a second takeover is refused instead of initializing the
    // queue of the device a second time.
    // SAFETY: `target` identifies the same mapped platform block device opened
    // above, and re-opening after claim must return `AlreadyClaimed`.
    match unsafe { reopen_platform_device(kernel, info, target) } {
        Err(BlockError::AlreadyClaimed) => crate::println!(
            "Gensokyo: block probe: the timeout test: the device was opened again: AlreadyClaimed"
        ),
        _ => return Err(ProbeFailure::OpenedTwice),
    }
    Ok(())
}
