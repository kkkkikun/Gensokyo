//! The binding of the vendored VirtIO guest driver library.
//!
//! The library is the one of `vendor/virtio-drivers` (MIT). It is compiled
//! into the kernel only when the feature `virtio-blk` is on, so the default
//! build of the kernel does not change.
//!
//! This module binds the parts of the library that need no device: the page
//! size that the library uses for its DMA memory, the identifier of a block
//! device in the transport of the library and the error that the library
//! reports for a failed DMA allocation. The HAL, the queues and the requests
//! are not written yet: the next stage owns them, and this round only proves
//! that the library builds and links inside the kernel of both architectures.

use crate::mm::paging::PAGE_SIZE;

/// The page size that the library uses for its DMA memory.
///
/// The library allocates the DMA memory in whole pages of this size and it
/// expects a pointer that is aligned to it.
pub const LIBRARY_PAGE_SIZE: usize = virtio_drivers::PAGE_SIZE;

/// The identifier of a block device in the transport of the library.
pub const BLOCK_DEVICE_ID: u32 = virtio_drivers::transport::DeviceType::Block as u32;

/// The error that the library reports when a DMA allocation fails.
///
/// The library reports this error when its HAL hands out the physical address
/// zero, so the HAL of this kernel must never give the address zero to a
/// device.
pub const DMA_ERROR: virtio_drivers::Error = virtio_drivers::Error::DmaError;

/// The page size of the library and the page size of the kernel are the same.
const _: () = assert!(LIBRARY_PAGE_SIZE == PAGE_SIZE);

/// The block device of the library is the block device of the VirtIO
/// specification, the identifier two.
const _: () = assert!(BLOCK_DEVICE_ID == 2);
