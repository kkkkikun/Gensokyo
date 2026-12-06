//! The VirtIO block device of the platform.
//!
//! The driver is built on the guest driver library of `vendor/`: the library
//! owns the queue, the descriptors and the format of the requests, and this
//! module owns the memory of the device, the order of the accesses and the
//! lifetime of a request.
//!
//! # The memory of the device
//!
//! The library asks for the memory of a device through a trait without a
//! receiver, so the memory comes from the arena of `gensokyo::mm::dma` and not
//! from the frame pool. The address that reaches the device is always the
//! address of a page of the arena: a buffer of the driver is copied into the
//! arena before the device sees it and copied back after the device is done
//! with it.
//!
//! # The order of the accesses
//!
//! The library writes the descriptors and the available ring in the memory of
//! the arena and then writes the notification register of the device. The
//! writes of the queue have to reach the device before the notification does,
//! so the transport of this module writes a device fence before it notifies
//! the device and after it writes a register that the device reads.
//!
//! # The lifetime of a request
//!
//! The library borrows the request, the data and the response of a request
//! until the device is done with them. The context of the request owns them
//! and stays with the driver until the request completes. A request that the
//! device does not complete leaves the driver in the state `Stuck`: the
//! device, the queue, the request and the memory of the arena are kept, and
//! the driver refuses every further request.

use alloc::boxed::Box;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicUsize, Ordering};

use virtio_drivers::device::blk::{BlkReq, BlkResp, VirtIOBlk, SECTOR_SIZE};

use gensokyo::fs::ext4_ro::BLOCK_SIZE;
use virtio_drivers::transport::mmio::{MmioTransport, MmioVersion, VirtIOHeader};
use virtio_drivers::transport::{DeviceStatus, DeviceType, Transport};
use virtio_drivers::{Error, PhysAddr};

use gensokyo::mm::dma::{self, GensokyoHal};
use gensokyo::time::{SleepError, Timespec};

/// The number of the seconds that a request may take before the driver gives
/// up on it. Keep 2 s under `block-timeout` probes, and allow 30 s on normal
/// builds so transient host storage stalls on shared judge machines never
/// falsely brick the root disk.
#[cfg(feature = "block-timeout")]
const REQUEST_TIMEOUT_SECONDS: u64 = 2;
#[cfg(not(feature = "block-timeout"))]
const REQUEST_TIMEOUT_SECONDS: u64 = 30;

/// Claimed VirtIO-MMIO block device slot addresses (up to two devices: root
/// disk and optional auxiliary disk).
///
/// Each slot address may only be taken over once: a second takeover would
/// initialize the queue of the device a second time, and the device would
/// answer with the state of the first queue. Claims are never given back.
static CLAIMED_SLOTS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

fn claim_slot(address: usize) -> Result<(), BlockError> {
    if address == 0 {
        return Err(BlockError::NoDevice);
    }
    for slot in &CLAIMED_SLOTS {
        let current = slot.load(Ordering::Acquire);
        if current == address {
            return Err(BlockError::AlreadyClaimed);
        }
        if current == 0
            && slot
                .compare_exchange(0, address, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            return Ok(());
        }
        if slot.load(Ordering::Acquire) == address {
            return Err(BlockError::AlreadyClaimed);
        }
    }
    Err(BlockError::AlreadyClaimed)
}

/// Why a read did not succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockError {
    /// There is no block device behind a slot of the platform.
    NoDevice,
    /// The sector lies outside of the device.
    OutOfRange,
    /// The buffer is not one sector long.
    BadLength,
    /// The arena cannot serve the shared buffers of the request.
    NoMemory,
    /// The device did not complete the request in time.
    Timeout,
    /// The machine has no clock, so the driver cannot wait for a request.
    NoTimebase,
    /// The deadline of the request does not fit the clock of the machine.
    ClockOverflow,
    /// The device reported an error, or the library refused the request.
    DeviceError,
    /// The driver refused to touch the device again.
    Stuck,
    /// The device of the platform was already taken over.
    AlreadyClaimed,
}

/// A fence that orders the memory of the driver and the accesses of a device.
///
/// The instruction `fence iorw, iorw` orders every access to the memory and
/// every access to the device, so that the writes of the driver reach the
/// device before the notification that follows them. The maintenance of a
/// cache of a platform that needs it is a different matter and is not part of
/// this fence.
#[inline]
fn fence_device() {
    // SAFETY: the instruction orders the accesses of the processor. It
    // touches no memory, it changes no register and it cannot fail.
    unsafe {
        core::arch::asm!("fence iorw, iorw", options(nostack, preserves_flags));
    }
}

/// A transport that publishes the memory of the driver to the device with a
/// device fence.
pub struct FencedTransport<T> {
    /// The transport of the library.
    inner: T,
}

impl<T> FencedTransport<T> {
    /// A transport around another one.
    pub fn new(inner: T) -> FencedTransport<T> {
        FencedTransport { inner }
    }
}

impl<T: Transport> Transport for FencedTransport<T> {
    fn device_type(&self) -> DeviceType {
        self.inner.device_type()
    }

    fn read_device_features(&mut self) -> u64 {
        self.inner.read_device_features()
    }

    fn write_driver_features(&mut self, features: u64) {
        self.inner.write_driver_features(features);
    }

    fn max_queue_size(&mut self, queue: u16) -> u32 {
        self.inner.max_queue_size(queue)
    }

    fn notify(&mut self, queue: u16) {
        // The memory of the queue was written before this call. The fence
        // orders those writes before the write of the notification register,
        // so that the device sees the descriptor before it is told to work.
        fence_device();
        self.inner.notify(queue);
    }

    fn get_status(&self) -> DeviceStatus {
        self.inner.get_status()
    }

    fn set_status(&mut self, status: DeviceStatus) {
        self.inner.set_status(status);
        // The device reads the status, so the write has to reach it before
        // the next step of the driver.
        fence_device();
    }

    fn set_guest_page_size(&mut self, page_size: u32) {
        self.inner.set_guest_page_size(page_size);
    }

    fn requires_legacy_layout(&self) -> bool {
        self.inner.requires_legacy_layout()
    }

    fn queue_set(
        &mut self,
        queue: u16,
        size: u32,
        descriptors: PhysAddr,
        driver_area: PhysAddr,
        device_area: PhysAddr,
    ) {
        self.inner
            .queue_set(queue, size, descriptors, driver_area, device_area);
        // The device reads the registers of the queue, so the write has to
        // reach it before the driver goes on.
        fence_device();
    }

    fn queue_unset(&mut self, queue: u16) {
        self.inner.queue_unset(queue);
        fence_device();
    }

    fn queue_used(&mut self, queue: u16) -> bool {
        self.inner.queue_used(queue)
    }

    fn ack_interrupt(&mut self) -> bool {
        self.inner.ack_interrupt()
    }

    fn config_space<U: 'static>(&self) -> Result<NonNull<U>, Error> {
        self.inner.config_space::<U>()
    }
}

/// The buffers of a request that the library borrows.
///
/// The context owns the buffers, and it stays in one place while the request
/// is in flight, so that the library finds the same buffers when it takes them
/// back.
struct RequestContext {
    /// The request of the library.
    request: BlkReq,
    /// The response of the library.
    response: BlkResp,
    /// The data of the request.
    data: [u8; BLOCK_SIZE],
    data_len: usize,
}

impl RequestContext {
    /// The buffers of a new request.
    fn new(data_len: usize) -> RequestContext {
        RequestContext {
            request: BlkReq::default(),
            response: BlkResp::default(),
            data: [0; BLOCK_SIZE],
            data_len,
        }
    }
}

/// The state of the driver.
enum State {
    /// No request is in flight.
    ///
    /// A request lives in the context of the read that built it, so the
    /// driver is idle between the requests.
    Idle,
    /// The device did not complete a request. The driver keeps the device,
    /// the queue, the request and the memory of the arena, and it refuses
    /// every further request.
    Stuck {
        /// The buffers of the request that the device did not complete.
        ///
        /// The buffers are kept, because the device may still write into the
        /// memory of the request.
        context: Option<Box<RequestContext>>,
    },
}

/// The block device of the platform.
pub struct BlockDevice {
    /// The driver of the library.
    ///
    /// The device is in a box, so that the driver can keep it after it is
    /// dropped: see the `Drop` of the driver.
    device: Option<Box<VirtIOBlk<GensokyoHal, FencedTransport<MmioTransport>>>>,
    /// The capacity of the device in sectors.
    capacity: u64,
    /// The state of the driver.
    state: State,
    /// The number of the requests that were submitted to the device.
    submitted: usize,
}

impl BlockDevice {
    /// Take the block device behind a slot of the platform.
    ///
    /// The slot has to answer with the identity of a block device of the
    /// legacy transport: the modern transport of this platform has not been
    /// measured, so a device that reports it is refused.
    ///
    /// The device of a slot may only be taken over once. The claim is never
    /// given back, so a second call refuses instead of initializing the queue
    /// of the device a second time.
    ///
    /// # Safety
    ///
    /// The address must be a slot of the platform that the kernel mapped as
    /// a device window of the kernel half.
    pub unsafe fn open(address: usize) -> Result<BlockDevice, BlockError> {
        let Some(header) = NonNull::new(address as *mut VirtIOHeader) else {
            return Err(BlockError::NoDevice);
        };
        // SAFETY: the caller guarantees that the address is a slot of the
        // platform with a device behind it, mapped as a device window.
        let transport = unsafe { MmioTransport::new(header) }.map_err(|_| BlockError::NoDevice)?;
        if transport.version() != MmioVersion::Legacy {
            return Err(BlockError::NoDevice);
        }
        // The claim is taken before the queue of the device is initialized:
        // from here on this slot is never initialized a second time.
        claim_slot(address)?;
        let device =
            VirtIOBlk::new(FencedTransport::new(transport)).map_err(|_| BlockError::NoDevice)?;
        let capacity = device.capacity();
        Ok(BlockDevice {
            device: Some(Box::new(device)),
            capacity,
            state: State::Idle,
            submitted: 0,
        })
    }

    /// The capacity of the device in sectors.
    pub fn capacity(&self) -> u64 {
        self.capacity
    }

    /// The number of the requests that were submitted to the device.
    pub fn submitted(&self) -> usize {
        self.submitted
    }

    /// Whether the device reports that it is read only.
    pub fn readonly(&self) -> bool {
        self.device.as_ref().is_some_and(|device| device.readonly())
    }

    /// The number of the data bytes of the request that the driver keeps.
    ///
    /// The driver keeps the request of a device that did not complete it,
    /// because the device may still write into the memory of the request. The
    /// number is zero when no request is kept.
    ///
    /// The accessor belongs to the probe of the block device, so it exists
    /// only in the builds that carry that probe.
    #[cfg(feature = "block-probe")]
    pub fn retained_data_bytes(&self) -> usize {
        match &self.state {
            State::Idle => 0,
            State::Stuck { context } => context.as_ref().map_or(0, |context| context.data_len),
        }
    }

    /// The number of the bytes of the whole context of the request that the
    /// driver keeps.
    ///
    /// The accessor exists only in the build with the timeout test.
    ///
    /// The context holds the request, the response and the data of a request.
    /// The number is zero when no request is kept.
    #[cfg(feature = "block-timeout")]
    pub fn retained_context_bytes(&self) -> usize {
        match &self.state {
            State::Idle => 0,
            State::Stuck { context } => context
                .as_ref()
                .map_or(0, |context| core::mem::size_of_val(&**context)),
        }
    }

    /// The address of the context of the request that the driver keeps.
    ///
    /// The address is the address of the context in the heap of the kernel.
    /// The number is zero when no request is kept.
    #[cfg(feature = "block-timeout")]
    pub fn retained_context_address(&self) -> usize {
        match &self.state {
            State::Idle => 0,
            State::Stuck { context } => context
                .as_ref()
                .map_or(0, |context| &**context as *const RequestContext as usize),
        }
    }

    /// Read one sector of the device into the buffer.
    ///
    /// The buffer has to be exactly one sector long. The sector has to lie
    /// inside of the device: a sector outside of it is refused before the
    /// request is built, so that the device is never asked for a sector that
    /// it does not have.
    pub fn read_sector(&mut self, sector: u64, buffer: &mut [u8]) -> Result<(), BlockError> {
        self.read_request(sector, buffer, SECTOR_SIZE)
    }

    /// Read one ext4 block from eight contiguous sectors in one request. The
    /// whole range must fit the device before any descriptor is published.
    #[cfg(feature = "disk-elf")]
    pub fn read_block(
        &mut self,
        first: u64,
        buffer: &mut [u8; BLOCK_SIZE],
    ) -> Result<(), BlockError> {
        self.read_request(first, buffer, BLOCK_SIZE)
    }

    fn read_request(
        &mut self,
        sector: u64,
        buffer: &mut [u8],
        length: usize,
    ) -> Result<(), BlockError> {
        // The state of the driver comes first. A driver that stopped does not
        // look at a request at all: the device may still touch the memory of
        // the request that it did not complete.
        if matches!(self.state, State::Stuck { .. }) {
            return Err(BlockError::Stuck);
        }
        if buffer.len() != length {
            return Err(BlockError::BadLength);
        }
        let sectors = (length / SECTOR_SIZE) as u64;
        if sector
            .checked_add(sectors)
            .is_none_or(|end| end > self.capacity)
        {
            return Err(BlockError::OutOfRange);
        }
        // The budget of the request is checked before anything is built: the
        // library has no way to report a failure of a share, and a share that
        // cannot be served stops the kernel. A request that the driver built
        // therefore never reaches the device without its memory.
        if !dma::can_serve_request() {
            return Err(BlockError::NoMemory);
        }
        // The deadline is computed before the request is built, so that a
        // machine without a clock does not get a request that the driver
        // cannot wait for.
        let deadline = deadline_ticks()?;

        let BlockDevice {
            device,
            state,
            submitted,
            ..
        } = self;
        match state {
            State::Idle => {}
            State::Stuck { .. } => return Err(BlockError::Stuck),
        }
        let device = device.as_mut().ok_or(BlockError::NoDevice)?;
        let failures_before = dma::faults();

        // The context lives in the heap, so that the buffers keep their
        // address while the request is in flight. The library finds the same
        // buffers when it takes them back.
        let mut context = Box::new(RequestContext::new(length));
        // SAFETY: the context owns the buffers that the library borrows, and
        // the context stays with the driver until the request completes. The
        // driver does not touch the buffers between the request and its
        // completion.
        let token = unsafe {
            device.read_blocks_nb(
                sector as usize,
                &mut context.request,
                &mut context.data[..context.data_len],
                &mut context.response,
            )
        }
        .map_err(|_| BlockError::DeviceError)?;
        *submitted += 1;

        // Wait for the device, with a bound. The device writes into the
        // memory of the arena, not into the buffers of the driver, so the
        // buffers are not read before the request is complete.
        loop {
            let completed = device.peek_used() == Some(token);
            // A build that does not trust the completion of the device waits
            // for the real deadline of the request.
            #[cfg(feature = "block-timeout")]
            let completed = completed && !IGNORE_COMPLETION.load(Ordering::Relaxed);
            if completed {
                break;
            }
            if crate::arch::time::ticks() >= deadline {
                // The device did not complete the request. The request, the
                // queue and the memory of the arena are kept, and the driver
                // refuses every further request: the device may still write
                // into the memory of the request.
                *state = State::Stuck {
                    context: Some(context),
                };
                return Err(BlockError::Timeout);
            }
            core::hint::spin_loop();
        }

        // The device is done with the request. The library takes the buffers
        // back, and the shared buffers of the arena are given back with them.
        // SAFETY: the same buffers are given back as the ones that the
        // request was built with, and the device is done with them.
        let outcome = unsafe {
            device.complete_read_blocks(
                token,
                &context.request,
                &mut context.data[..context.data_len],
                &mut context.response,
            )
        };
        if dma::faults() != failures_before {
            // A pair of the arena did not match: the memory of the request
            // was not given back, so the driver cannot say that the data is
            // the data of the device. The resources of the request are kept
            // and the driver stops here.
            *state = State::Stuck {
                context: Some(context),
            };
            return Err(BlockError::Stuck);
        }
        match outcome {
            Ok(()) => {
                buffer.copy_from_slice(&context.data[..context.data_len]);
                Ok(())
            }
            Err(Error::IoError) | Err(Error::Unsupported) => {
                // The device answered with an error. The request is complete
                // and its buffers were given back, so the driver may read
                // another sector.
                Err(BlockError::DeviceError)
            }
            Err(_) => {
                // The queue did not give the request back: the token was not
                // the one of the request, or the used ring was empty. The
                // buffers of the request may still be in the arena and the
                // device may still touch them, so the driver keeps them and
                // refuses every further request.
                *state = State::Stuck {
                    context: Some(context),
                };
                Err(BlockError::Stuck)
            }
        }
    }
}

/// The driver keeps the device and the memory of its queue.
///
/// The driver cannot prove that a device has stopped touching the memory of
/// a request that it did not complete, so it does not unset the queue of the
/// device and it does not give the memory of the arena back. The arena is a
/// fixed part of the kernel image, so the memory that is kept is bounded:
/// two pages for the queue of the device and the pages of the requests that
/// the device did not complete.
impl Drop for BlockDevice {
    fn drop(&mut self) {
        if let Some(device) = self.device.take() {
            // The device is deliberately not dropped. Dropping it would unset
            // the queue of the device and give the memory of the arena back,
            // while the device may still touch that memory.
            core::mem::forget(device);
        }
        if let State::Stuck { context } = &mut self.state {
            if let Some(context) = context.take() {
                // The buffers of a request that the device did not complete
                // are deliberately not dropped: the device may still write
                // into them.
                core::mem::forget(context);
            }
        }
    }
}

/// The switch of the probe that does not trust the completion of a device.
///
/// The switch exists only in a build with the feature `block-timeout`. It
/// makes the driver wait for the real deadline of a request, even when the
/// device reports the completion, so that the path of a request that the
/// driver did not confirm can be exercised on a machine.
///
/// The switch says nothing about the device: the device may well have
/// completed the request. The switch only says that the driver did not
/// confirm the completion, and the driver then takes the path of a request
/// that it did not confirm.
#[cfg(feature = "block-timeout")]
static IGNORE_COMPLETION: AtomicBool = AtomicBool::new(false);

/// Whether the driver trusts the completion that the device reports.
///
/// The function exists only in a build with the feature `block-timeout`.
#[cfg(feature = "block-timeout")]
pub fn ignore_completion(ignore: bool) {
    IGNORE_COMPLETION.store(ignore, Ordering::Relaxed);
}

/// The tick at which a request has to be complete.
///
/// The clock of the machine gives the deadline. A machine without a clock, or
/// a deadline that does not fit the clock, is an error: the driver does not
/// guess a duration, because it could not wait for a request with it.
fn deadline_ticks() -> Result<u64, BlockError> {
    let duration =
        Timespec::new(REQUEST_TIMEOUT_SECONDS as i64, 0).map_err(|_| BlockError::NoTimebase)?;
    crate::arch::time::CLOCK
        .deadline(&duration)
        .map_err(|error| match error {
            SleepError::NoTimebase => BlockError::NoTimebase,
            SleepError::Overflow => BlockError::ClockOverflow,
            SleepError::Invalid => BlockError::NoTimebase,
        })
}
