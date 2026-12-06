//! VirtIO-PCI block device driver for LoongArch64 QEMU `virt`.
//!
//! Reuses vendored `virtio-drivers` (`PciRoot`, `PciTransport`, `VirtIOBlk`)
//! without modifying `vendor/`. Preserves the exact DMA arena budgeting,
//! `dbar 0` hardware ordering, single-claim guard, and `Stuck`/timeout buffer
//! retention invariants of the RISC-V VirtIO-MMIO block driver while adding
//! `VIRTIO_F_VERSION_1` (`1 << 32`) negotiation in the transport wrapper.

use alloc::boxed::Box;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, Ordering};

use virtio_drivers::device::blk::{BlkReq, BlkResp, VirtIOBlk, SECTOR_SIZE};

use gensokyo::fs::ext4_ro::BLOCK_SIZE;
use virtio_drivers::transport::pci::bus::{
    BarInfo, Cam, Command, DeviceFunction, MemoryBarType, PciRoot, PCI_CAP_ID_VNDR,
};
use virtio_drivers::transport::pci::{virtio_device_type, PciTransport};
use virtio_drivers::transport::{DeviceStatus, DeviceType, Transport};
use virtio_drivers::{Error, PhysAddr};

use gensokyo::boot::BootInfo;
use gensokyo::mm::dma::{self, GensokyoHal};
use gensokyo::mm::paging::{la64_pci_mmio_va, PAGE_SIZE};
use gensokyo::time::{SleepError, Timespec};

use crate::arch::virtio::{config_read32, validate_and_map_ecam, PciDiscoveryError};
use crate::paging::KernelPaging;

/// Maximum duration before an unconfirmed block request times out. Keep 2 s
/// under `block-timeout` probes, and allow 30 s on normal builds so transient
/// host storage stalls on shared judge machines never falsely brick the disk.
#[cfg(feature = "block-timeout")]
const REQUEST_TIMEOUT_SECONDS: u64 = 2;
#[cfg(not(feature = "block-timeout"))]
const REQUEST_TIMEOUT_SECONDS: u64 = 30;

/// VirtIO feature bit 32 (`VIRTIO_F_VERSION_1`), required by modern VirtIO-PCI
/// devices (`hw/virtio/virtio-pci.c` `virtio_pci_queue_enabled`), preserved in
/// [`FencedTransport`] because `BlkFeature` in vendored `virtio-drivers` truncates it.
const VIRTIO_F_VERSION_1: u64 = 1u64 << 32;

const VIRTIO_PCI_CAP_COMMON_CFG: u8 = 1;
const VIRTIO_PCI_CAP_NOTIFY_CFG: u8 = 2;
const VIRTIO_PCI_CAP_ISR_CFG: u8 = 3;
const VIRTIO_PCI_CAP_DEVICE_CFG: u8 = 4;

/// Platform-wide single-claim flag; never cleared once claimed.
static CLAIMED: AtomicBool = AtomicBool::new(false);

/// Failure reasons returned by the LoongArch64 VirtIO-PCI block driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockError {
    /// No VirtIO-PCI block device was found on Bus 0.
    NoDevice,
    /// More than one VirtIO-PCI block device exists on Bus 0.
    MoreThanOneBlock,
    /// DTB lacked a valid ECAM host bridge or required properties.
    InvalidPciHost,
    /// DTB PCIe host bridge did not declare `dma-coherent`.
    MissingDmaCoherent,
    /// Assigning or verifying PCI BAR addresses within `mmio32` failed.
    BarAllocationFailed,
    /// Mapping ECAM or BAR windows into `PGDH` or registering HAL MMIO failed.
    MappingFailed,
    /// Requested sector exceeds device capacity.
    OutOfRange,
    /// Caller buffer length does not equal one 512-byte sector.
    BadLength,
    /// Bounded DMA arena cannot satisfy a request's 4 pages / 4 records.
    NoMemory,
    /// Device did not complete a submitted request before the deadline.
    Timeout,
    /// Platform stable-counter clock was not initialized.
    NoTimebase,
    /// Deadline arithmetic overflowed the monotonic counter.
    ClockOverflow,
    /// Transport or device reported an error or rejected configuration.
    DeviceError,
    /// Driver previously timed out or observed DMA mismatch and stopped.
    Stuck,
    /// Block device of this platform was already claimed.
    AlreadyClaimed,
}

/// Full LoongArch64 data/device barrier ordering RAM writes and MMIO accesses.
#[inline]
fn fence_device() {
    // SAFETY: `dbar 0` orders memory and uncached I/O operations on this CPU
    // without accessing memory or altering GPRs/flags.
    unsafe {
        core::arch::asm!("dbar 0", options(nostack, preserves_flags));
    }
}

/// Transport wrapper inserting `dbar 0` around device-visible handshakes and
/// preserving `VIRTIO_F_VERSION_1` (`1 << 32`) when offered by the device.
pub struct FencedTransport<T> {
    inner: T,
    version_1_offered: bool,
}

impl<T> FencedTransport<T> {
    /// Wrap a `virtio-drivers` transport with explicit LoongArch64 barriers.
    pub fn new(inner: T) -> Self {
        Self {
            inner,
            version_1_offered: false,
        }
    }
}

impl<T: Transport> Transport for FencedTransport<T> {
    fn device_type(&self) -> DeviceType {
        self.inner.device_type()
    }

    fn read_device_features(&mut self) -> u64 {
        fence_device();
        let features = self.inner.read_device_features();
        self.version_1_offered = (features & VIRTIO_F_VERSION_1) != 0;
        features
    }

    fn write_driver_features(&mut self, features: u64) {
        let negotiated = if self.version_1_offered {
            features | VIRTIO_F_VERSION_1
        } else {
            features
        };
        self.inner.write_driver_features(negotiated);
        fence_device();
    }

    fn max_queue_size(&mut self, queue: u16) -> u32 {
        self.inner.max_queue_size(queue)
    }

    fn notify(&mut self, queue: u16) {
        fence_device();
        self.inner.notify(queue);
        fence_device();
    }

    fn get_status(&self) -> DeviceStatus {
        self.inner.get_status()
    }

    fn set_status(&mut self, status: DeviceStatus) {
        self.inner.set_status(status);
        fence_device();
    }

    fn set_guest_page_size(&mut self, page_size: u32) {
        self.inner.set_guest_page_size(page_size);
        fence_device();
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
        let acked = self.inner.ack_interrupt();
        fence_device();
        acked
    }

    fn config_space<U: 'static>(&self) -> Result<NonNull<U>, Error> {
        self.inner.config_space::<U>()
    }
}

/// Heap-pinned request buffers kept alive if the device ever stops responding.
struct RequestContext {
    request: BlkReq,
    response: BlkResp,
    data: [u8; BLOCK_SIZE],
    data_len: usize,
}

impl RequestContext {
    fn new(data_len: usize) -> Self {
        Self {
            request: BlkReq::default(),
            response: BlkResp::default(),
            data: [0; BLOCK_SIZE],
            data_len,
        }
    }
}

enum State {
    Idle,
    Stuck {
        context: Option<Box<RequestContext>>,
    },
}

/// Owned VirtIO-PCI block device handle for LoongArch64.
pub struct BlockDevice {
    device: Option<Box<VirtIOBlk<GensokyoHal, FencedTransport<PciTransport>>>>,
    dev_fn: DeviceFunction,
    primary_bar: (u8, usize, usize),
    capacity: u64,
    state: State,
    submitted: usize,
}

fn collect_needed_bars(
    ecam_va: usize,
    root: &PciRoot,
    dev_fn: DeviceFunction,
) -> Result<[bool; 6], BlockError> {
    let mut needed = [false; 6];
    let mut seen_common = false;
    let mut seen_notify = false;
    let mut seen_isr = false;
    let mut seen_device = false;

    for cap in root.capabilities(dev_fn).take(48) {
        if cap.id != PCI_CAP_ID_VNDR {
            continue;
        }
        let cap_len = cap.private_header as u8;
        let cfg_type = (cap.private_header >> 8) as u8;
        if cap_len < 16 || cap.offset > 0xf0 {
            continue;
        }
        // SAFETY: `ecam_va` maps Bus 0 ECAM in kernel device memory, and
        // `cap.offset + 4 <= 0xf4` is 4-byte aligned inside config space.
        let bar = unsafe {
            config_read32(
                ecam_va,
                dev_fn.bus,
                dev_fn.device,
                dev_fn.function,
                u16::from(cap.offset) + 4,
            )
        } as u8;
        let bar_idx = usize::from(bar);
        match cfg_type {
            VIRTIO_PCI_CAP_COMMON_CFG if !seen_common => {
                if bar_idx >= 6 {
                    return Err(BlockError::BarAllocationFailed);
                }
                needed[bar_idx] = true;
                seen_common = true;
            }
            VIRTIO_PCI_CAP_NOTIFY_CFG if cap_len >= 20 && !seen_notify => {
                if bar_idx >= 6 {
                    return Err(BlockError::BarAllocationFailed);
                }
                needed[bar_idx] = true;
                seen_notify = true;
            }
            VIRTIO_PCI_CAP_ISR_CFG if !seen_isr => {
                if bar_idx >= 6 {
                    return Err(BlockError::BarAllocationFailed);
                }
                needed[bar_idx] = true;
                seen_isr = true;
            }
            VIRTIO_PCI_CAP_DEVICE_CFG if !seen_device => {
                if bar_idx >= 6 {
                    return Err(BlockError::BarAllocationFailed);
                }
                needed[bar_idx] = true;
                seen_device = true;
            }
            _ => {}
        }
    }

    if !(seen_common && seen_notify && seen_isr && seen_device) {
        return Err(BlockError::DeviceError);
    }
    Ok(needed)
}

struct PreparedPciBlock {
    dev_fn: DeviceFunction,
    primary_bar: (u8, usize, usize),
    transport: PciTransport,
}

fn prepare_pci_block(
    kernel: &mut KernelPaging<'_, '_>,
    ecam_va: usize,
    root: &mut PciRoot,
    dev_fn: DeviceFunction,
    next_pa: &mut usize,
    mmio_end: usize,
) -> Result<PreparedPciBlock, BlockError> {
    let needed_bars = collect_needed_bars(ecam_va, root, dev_fn)?;

    // Disable MEM/IO/BM decoding before probing/sizing and programming BARs.
    root.set_command(dev_fn, Command::empty());
    fence_device();

    let bars = root
        .bars(dev_fn)
        .map_err(|_| BlockError::BarAllocationFailed)?;

    let mut primary_bar = None;
    for bar_index in 0..6u8 {
        if !needed_bars[usize::from(bar_index)] {
            continue;
        }
        let Some(BarInfo::Memory {
            address_type, size, ..
        }) = bars[usize::from(bar_index)]
        else {
            return Err(BlockError::BarAllocationFailed);
        };
        if size == 0 {
            return Err(BlockError::BarAllocationFailed);
        }
        let size_usize = usize::try_from(size).map_err(|_| BlockError::BarAllocationFailed)?;
        if !size_usize.is_power_of_two() {
            return Err(BlockError::BarAllocationFailed);
        }

        let align = size_usize.max(PAGE_SIZE);
        let map_size = size_usize.next_multiple_of(PAGE_SIZE);
        let bar_pa = next_pa
            .checked_add(align - 1)
            .map(|v| v & !(align - 1))
            .ok_or(BlockError::BarAllocationFailed)?;
        let bar_end = bar_pa
            .checked_add(map_size)
            .ok_or(BlockError::BarAllocationFailed)?;
        if bar_end > mmio_end {
            return Err(BlockError::BarAllocationFailed);
        }

        match address_type {
            MemoryBarType::Width32 => {
                let pa32 = u32::try_from(bar_pa).map_err(|_| BlockError::BarAllocationFailed)?;
                root.set_bar_32(dev_fn, bar_index, pa32);
            }
            MemoryBarType::Width64 => {
                root.set_bar_64(dev_fn, bar_index, bar_pa as u64);
            }
            MemoryBarType::Below1MiB => return Err(BlockError::BarAllocationFailed),
        }
        fence_device();

        let readback = root
            .bar_info(dev_fn, bar_index)
            .map_err(|_| BlockError::BarAllocationFailed)?;
        match readback {
            BarInfo::Memory { address, .. } if address == bar_pa as u64 => {}
            _ => return Err(BlockError::BarAllocationFailed),
        }

        let bar_va = la64_pci_mmio_va(bar_pa, map_size).ok_or(BlockError::MappingFailed)?;
        kernel
            .map_pci_window(bar_va, bar_pa, map_size)
            .map_err(|_| BlockError::MappingFailed)?;
        dma::register_mmio_window(bar_pa, bar_va, map_size)
            .map_err(|_| BlockError::MappingFailed)?;

        if primary_bar.is_none() {
            primary_bar = Some((bar_index, bar_pa, map_size));
        }
        *next_pa = bar_end;
    }

    let primary_bar = primary_bar.ok_or(BlockError::BarAllocationFailed)?;

    // Build transport while Command == 0 because `PciTransport::new` calls
    // `root.bar_info` (which temporarily writes 0xffffffff for BAR sizing).
    let transport =
        PciTransport::new::<GensokyoHal>(root, dev_fn).map_err(|_| BlockError::DeviceError)?;

    Ok(PreparedPciBlock {
        dev_fn,
        primary_bar,
        transport,
    })
}

fn enable_pci_block(
    root: &mut PciRoot,
    prepared: PreparedPciBlock,
) -> Result<BlockDevice, BlockError> {
    root.set_command(
        prepared.dev_fn,
        Command::MEMORY_SPACE | Command::BUS_MASTER | Command::INTERRUPT_DISABLE,
    );
    fence_device();

    let Ok(device) = VirtIOBlk::new(FencedTransport::new(prepared.transport)) else {
        root.set_command(prepared.dev_fn, Command::empty());
        fence_device();
        return Err(BlockError::DeviceError);
    };
    let capacity = device.capacity();
    Ok(BlockDevice {
        device: Some(Box::new(device)),
        dev_fn: prepared.dev_fn,
        primary_bar: prepared.primary_bar,
        capacity,
        state: State::Idle,
        submitted: 0,
    })
}

impl BlockDevice {
    /// Discover, allocate BARs for, map, and claim the unique Bus 0 VirtIO-PCI
    /// block device (used by single-disk diagnostic probes).
    ///
    /// Returns [`BlockError::NoDevice`] if Bus 0 has no VirtIO block device,
    /// [`BlockError::MoreThanOneBlock`] if multiple exist, or
    /// [`BlockError::AlreadyClaimed`] if already claimed in this boot.
    #[allow(dead_code)]
    pub fn open(kernel: &mut KernelPaging<'_, '_>, info: &BootInfo) -> Result<Self, BlockError> {
        let (first, second) = Self::open_bounded(kernel, info, 1)?;
        debug_assert!(second.is_none());
        Ok(first)
    }

    /// Discover, allocate non-overlapping BARs for, map, and claim one or two
    /// Bus 0 VirtIO-PCI block devices (root disk and optional auxiliary disk).
    ///
    /// Returns [`BlockError::NoDevice`] if Bus 0 has no VirtIO block device,
    /// [`BlockError::MoreThanOneBlock`] if more than two exist, or
    /// [`BlockError::AlreadyClaimed`] if already claimed in this boot.
    pub fn open_all(
        kernel: &mut KernelPaging<'_, '_>,
        info: &BootInfo,
    ) -> Result<(Self, Option<Self>), BlockError> {
        Self::open_bounded(kernel, info, 2)
    }

    fn open_bounded(
        kernel: &mut KernelPaging<'_, '_>,
        info: &BootInfo,
        max_devices: usize,
    ) -> Result<(Self, Option<Self>), BlockError> {
        if CLAIMED.load(Ordering::Acquire) {
            return Err(BlockError::AlreadyClaimed);
        }

        let host = validate_and_map_ecam(kernel, info).map_err(|err| match err {
            PciDiscoveryError::NoPciHost | PciDiscoveryError::InvalidPciHost(_) => {
                BlockError::InvalidPciHost
            }
            PciDiscoveryError::EcamOverlapsMemory | PciDiscoveryError::EcamMappingFailed(_) => {
                BlockError::MappingFailed
            }
        })?;
        if !host.dma_coherent {
            return Err(BlockError::MissingDmaCoherent);
        }

        // SAFETY: `host.ecam_va` maps the validated 128 MiB ECAM window
        // (`bus-range = 0..=127`) in `PGDH` as `Permissions::DEVICE`. This
        // single-hart driver accesses only Bus 0 offsets (< 1 MiB) and holds no
        // Rust references aliasing ECAM MMIO.
        let mut root = unsafe { PciRoot::new(host.ecam_va as *mut u8, Cam::Ecam) };

        let mut targets: [Option<DeviceFunction>; 2] = [None, None];
        let mut count = 0usize;
        for (dev_fn, dev_info) in root.enumerate_bus(0) {
            if virtio_device_type(&dev_info) == Some(DeviceType::Block) {
                if count >= max_devices {
                    return Err(BlockError::MoreThanOneBlock);
                }
                targets[count] = Some(dev_fn);
                count += 1;
            }
        }
        let first_fn = targets[0].ok_or(BlockError::NoDevice)?;

        let mmio_end = host
            .mmio32
            .cpu_start
            .checked_add(host.mmio32.size)
            .ok_or(BlockError::BarAllocationFailed)?;
        let mut next_pa = host.mmio32.cpu_start;

        let first_prep = prepare_pci_block(
            kernel,
            host.ecam_va,
            &mut root,
            first_fn,
            &mut next_pa,
            mmio_end,
        )?;
        let second_prep = match targets[1] {
            Some(second_fn) => Some(prepare_pci_block(
                kernel,
                host.ecam_va,
                &mut root,
                second_fn,
                &mut next_pa,
                mmio_end,
            )?),
            None => None,
        };

        if CLAIMED.swap(true, Ordering::AcqRel) {
            return Err(BlockError::AlreadyClaimed);
        }

        let first_dev = enable_pci_block(&mut root, first_prep)?;
        let second_dev = match second_prep {
            Some(prep) => match enable_pci_block(&mut root, prep) {
                Ok(dev) => Some(dev),
                Err(err) => {
                    root.set_command(first_dev.dev_fn, Command::empty());
                    fence_device();
                    return Err(err);
                }
            },
            None => None,
        };
        Ok((first_dev, second_dev))
    }

    /// PCI `(bus, device, function)` tuple of the claimed device.
    pub fn bdf(&self) -> (u8, u8, u8) {
        (self.dev_fn.bus, self.dev_fn.device, self.dev_fn.function)
    }

    /// Primary VirtIO MMIO `(bar_index, physical_address, mapped_size)`.
    pub fn primary_bar(&self) -> (u8, usize, usize) {
        self.primary_bar
    }

    /// Capacity of the block device in 512-byte sectors.
    pub fn capacity(&self) -> u64 {
        self.capacity
    }

    /// Total number of requests submitted to the device so far.
    pub fn submitted(&self) -> usize {
        self.submitted
    }

    /// Whether the device negotiated `VIRTIO_BLK_F_RO`.
    pub fn readonly(&self) -> bool {
        self.device.as_ref().is_some_and(|device| device.readonly())
    }

    #[cfg(feature = "block-probe")]
    pub fn retained_data_bytes(&self) -> usize {
        match &self.state {
            State::Idle => 0,
            State::Stuck { context } => context.as_ref().map_or(0, |context| context.data_len),
        }
    }

    #[cfg(feature = "block-timeout")]
    pub fn retained_context_bytes(&self) -> usize {
        match &self.state {
            State::Idle => 0,
            State::Stuck { context } => context
                .as_ref()
                .map_or(0, |context| core::mem::size_of_val(&**context)),
        }
    }

    #[cfg(feature = "block-timeout")]
    pub fn retained_context_address(&self) -> usize {
        match &self.state {
            State::Idle => 0,
            State::Stuck { context } => context
                .as_ref()
                .map_or(0, |context| &**context as *const RequestContext as usize),
        }
    }

    /// Read one 512-byte sector into `buffer`.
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
        if !dma::can_serve_request() {
            return Err(BlockError::NoMemory);
        }
        let deadline = deadline_ticks()?;

        let Self {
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

        let mut context = Box::new(RequestContext::new(length));
        // SAFETY: `context` stays heap-pinned at the same address until either
        // the device confirms completion or the driver transitions to `Stuck`
        // and leaks it deliberately on `Drop`.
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

        loop {
            fence_device();
            let completed = device.peek_used() == Some(token);
            #[cfg(feature = "block-timeout")]
            let completed = completed && !IGNORE_COMPLETION.load(Ordering::Relaxed);
            if completed {
                break;
            }
            if crate::arch::time::ticks() >= deadline {
                *state = State::Stuck {
                    context: Some(context),
                };
                return Err(BlockError::Timeout);
            }
            core::hint::spin_loop();
        }

        // SAFETY: same `context` buffers passed to `read_blocks_nb` after
        // observing device completion on the used ring.
        let outcome = unsafe {
            device.complete_read_blocks(
                token,
                &context.request,
                &mut context.data[..context.data_len],
                &mut context.response,
            )
        };
        if dma::faults() != failures_before {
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
            Err(Error::IoError) | Err(Error::Unsupported) => Err(BlockError::DeviceError),
            Err(_) => {
                *state = State::Stuck {
                    context: Some(context),
                };
                Err(BlockError::Stuck)
            }
        }
    }
}

impl Drop for BlockDevice {
    fn drop(&mut self) {
        if let Some(device) = self.device.take() {
            // Retain the driver and its DMA virtqueue allocations forever so a
            // previously initialized device can never write into freed pages.
            core::mem::forget(device);
        }
        if let State::Stuck { context } = &mut self.state {
            if let Some(context) = context.take() {
                core::mem::forget(context);
            }
        }
    }
}

#[cfg(feature = "block-timeout")]
static IGNORE_COMPLETION: AtomicBool = AtomicBool::new(false);

/// Configure whether completion polling intentionally ignores device progress
/// so timeout retention paths can be exercised deterministically.
#[cfg(feature = "block-timeout")]
pub fn ignore_completion(ignore: bool) {
    IGNORE_COMPLETION.store(ignore, Ordering::Relaxed);
}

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
