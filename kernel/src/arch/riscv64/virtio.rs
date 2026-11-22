//! The memory mapped VirtIO slots of the platform this kernel supports.
//!
//! The slots are the ones of the QEMU `virt` machine: eight windows of four
//! kilobytes at `0x10001000`. This is a platform constraint and not a general
//! device tree driver: a slot that the device tree describes outside of that
//! window is refused, because the kernel has verified the window of this
//! platform and nothing else.
//!
//! This module only reads the identity registers of a slot. It does not
//! initialize a queue, does not move data and does not write a register, so
//! a device that sits behind a slot is only observed and never disturbed.

/// The size of one slot of the platform.
pub const SLOT_SIZE: usize = gensokyo::mm::paging::VIRTIO_MMIO_SLOT_SIZE;

/// The first address of the window of the slots.
pub const WINDOW_START: usize = gensokyo::mm::paging::VIRTIO_MMIO_WINDOW_START;

/// The first address behind the window of the slots.
pub const WINDOW_END: usize = gensokyo::mm::paging::VIRTIO_MMIO_WINDOW_END;

/// The offset of the magic value register.
pub const REG_MAGIC: usize = 0x0;
/// The offset of the version register.
pub const REG_VERSION: usize = 0x4;
/// The offset of the device identifier register.
pub const REG_DEVICE_ID: usize = 0x8;
/// The offset of the vendor identifier register.
pub const REG_VENDOR_ID: usize = 0xc;

/// The value of the magic register of a device that sits behind a slot.
///
/// The value spells "virt" and is the same in both versions of the memory
/// mapped transport.
pub const MAGIC: u32 = 0x7472_6976;

/// The identifier of the transport version one, the version without the
/// notification and the configuration registers of version two.
pub const VERSION_LEGACY: u32 = 1;
/// The identifier of the transport version two.
pub const VERSION_MODERN: u32 = 2;

/// The device identifier of a block device.
pub const DEVICE_ID_BLOCK: u32 = 2;

/// The identity of the device behind one slot.
///
/// The values are the raw register contents. The machine answers every slot
/// of its bus with the magic value of the transport and with the version of
/// the transport, also the slots that hold no device. The device identifier
/// is the field that tells the two apart: zero means that the slot is empty,
/// and the reader of the slot checks that before it believes the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotIdentity {
    /// The value of the magic register.
    pub magic: u32,
    /// The value of the version register: one for the legacy transport, two
    /// for the modern one.
    pub version: u32,
    /// The value of the device identifier register.
    pub device_id: u32,
    /// The value of the vendor identifier register.
    pub vendor_id: u32,
}

impl SlotIdentity {
    /// Whether a device sits behind the slot.
    ///
    /// The transport of the machine answers every slot with its magic value
    /// and its version, also the slots that hold no device. The device
    /// identifier is the field that tells the two apart: zero means that the
    /// slot is empty.
    pub fn present(&self) -> bool {
        self.device_id != 0
    }

    /// Whether the device behind the slot is a block device.
    ///
    /// A slot only counts as a block device when it answers with the magic
    /// value of the transport, with a transport version that this kernel
    /// knows and with the identifier of a block device. A slot with a wrong
    /// magic value or with an unknown version is not a device that this
    /// kernel can talk to, and the raw values are reported instead.
    pub fn is_block(&self) -> bool {
        self.magic == MAGIC && self.transport().is_some() && self.device_id == DEVICE_ID_BLOCK
    }

    /// The version of the transport of the device, if the device reports one
    /// that this kernel knows.
    pub fn transport(&self) -> Option<u32> {
        match self.version {
            VERSION_LEGACY | VERSION_MODERN => Some(self.version),
            _ => None,
        }
    }

    /// The name of the transport of the device.
    ///
    /// The name is only used in the report of the probe, so that a reader
    /// does not have to know the numbers of the specification.
    pub fn transport_name(&self) -> &'static str {
        match self.transport() {
            Some(VERSION_LEGACY) => "legacy",
            Some(VERSION_MODERN) => "modern",
            _ => "unknown",
        }
    }
}

/// Whether the region is one of the slots of the platform.
///
/// The window is the one that was checked on the machine of the platform: the
/// address lies inside it, the address is aligned to the size of a slot and
/// the size is exactly one slot.
pub fn is_platform_slot(address: usize, size: usize) -> bool {
    size == SLOT_SIZE && (WINDOW_START..WINDOW_END).contains(&address) && address % SLOT_SIZE == 0
}

/// The number of the slot of the platform that the address belongs to.
pub fn slot_number(address: usize) -> Option<usize> {
    if !(WINDOW_START..WINDOW_END).contains(&address) {
        return None;
    }
    Some((address - WINDOW_START) / SLOT_SIZE)
}

/// Read the identity registers of one slot.
///
/// The reads are 32 bit wide and aligned, and they go to the device window
/// itself. A device window is not part of the random access memory, so the
/// reads do not use the identity mapping of the memory.
///
/// # Safety
///
/// The address must be a slot of the platform that the kernel mapped as a
/// device window in its own page tables. A read of an address that is not
/// mapped would raise an access fault, and a read of a slot without a device
/// returns the zeroed registers of an empty slot.
pub unsafe fn read_identity(address: usize) -> SlotIdentity {
    // SAFETY: the caller guarantees that the address is a mapped device
    // window of the platform. The registers are 32 bit wide and the window
    // starts at a page boundary, so every read is aligned.
    unsafe {
        SlotIdentity {
            magic: read_register(address + REG_MAGIC),
            version: read_register(address + REG_VERSION),
            device_id: read_register(address + REG_DEVICE_ID),
            vendor_id: read_register(address + REG_VENDOR_ID),
        }
    }
}

/// Read one 32 bit register of a device window.
///
/// # Safety
///
/// The address must be a mapped device window and the read must be aligned.
unsafe fn read_register(address: usize) -> u32 {
    // SAFETY: the caller guarantees that the address is a mapped, aligned
    // register of a device window. The read is volatile, so the compiler
    // keeps it and does not merge it with another read.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}
