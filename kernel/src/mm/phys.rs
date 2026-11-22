//! Controlled physical-memory access for the transitional identity layout.
//!
//! The kernel currently identity-maps RAM, so a physical frame address is also
//! a valid kernel virtual address. Every dereference of a physical address goes
//! through this module, so the later high-address migration has exactly one
//! place to change: the identity base becomes the direct-map window here.
//!
//! These helpers are the only sanctioned way to touch a frame that a user
//! address space owns; user pointers never become Rust slices directly.

use super::PhysAddr;

/// Marker for RAM that the kernel maps at its physical address.
///
/// Creating the marker is the single place that asserts the identity mapping,
/// the ownership of the frames and the absence of concurrent writers. Every
/// later physical access is justified by this marker.
pub struct IdentityRam {
    _private: (),
}

impl IdentityRam {
    /// # Safety
    /// The caller must guarantee that every frame the pool hands out is real
    /// RAM, that the kernel's current mapping exposes that RAM at its physical
    /// address, and that no device or second CPU writes it concurrently.
    pub unsafe fn new() -> Self {
        Self { _private: () }
    }
}

/// Read one 64-bit slot from identity-mapped RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped at its physical address, and
/// `address` must be an 8-byte aligned slot inside that RAM.
pub unsafe fn read_u64(ram: &IdentityRam, address: PhysAddr) -> u64 {
    let _ = ram;
    // SAFETY: the caller guarantees an aligned, readable RAM slot.
    unsafe { (address.0 as *const u64).read_volatile() }
}

/// Write one 64-bit slot into identity-mapped RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped at its physical address, and
/// `address` must be an 8-byte aligned slot inside that RAM which the caller
/// exclusively owns.
pub unsafe fn write_u64(ram: &IdentityRam, address: PhysAddr, value: u64) {
    let _ = ram;
    // SAFETY: the caller guarantees an aligned, writable RAM slot.
    unsafe { (address.0 as *mut u64).write_volatile(value) };
}

/// Zero `count` bytes of identity-mapped RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped at its physical address,
/// `address` must address that RAM, and the caller must exclusively own the
/// whole range.
pub unsafe fn zero_identity(ram: &IdentityRam, address: PhysAddr, count: usize) {
    let _ = ram;
    // SAFETY: the caller guarantees writable, exclusively owned identity-mapped
    // RAM for the whole range.
    unsafe { core::ptr::write_bytes(address.0 as *mut u8, 0, count) };
}

/// Copy `source` into identity-mapped RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped at its physical address,
/// `destination` must address that RAM, the caller must exclusively own that
/// range, and the two ranges must not overlap.
pub unsafe fn copy_to_identity(ram: &IdentityRam, destination: PhysAddr, source: &[u8]) {
    let _ = ram;
    // SAFETY: the caller guarantees a writable, exclusively owned destination
    // that does not overlap the source.
    unsafe {
        core::ptr::copy_nonoverlapping(source.as_ptr(), destination.0 as *mut u8, source.len())
    };
}

/// Copy `destination.len()` bytes out of identity-mapped RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped at its physical address, `source`
/// must address that RAM, and the range must not be modified concurrently by a
/// device or another CPU.
pub unsafe fn copy_from_identity(ram: &IdentityRam, source: PhysAddr, destination: &mut [u8]) {
    let _ = ram;
    // SAFETY: the caller guarantees readable identity-mapped RAM for the whole
    // range; the copy keeps the two ranges disjoint.
    unsafe {
        core::ptr::copy_nonoverlapping(
            source.0 as *const u8,
            destination.as_mut_ptr(),
            destination.len(),
        )
    };
}

/// Copy between disjoint owned frames in the transitional physical view.
///
/// # Safety
/// Both whole ranges must be live identity-mapped RAM; destination is
/// exclusively owned, source is frozen, and the ranges must not overlap.
pub unsafe fn copy_identity(
    ram: &IdentityRam,
    source: PhysAddr,
    destination: PhysAddr,
    length: usize,
) {
    let _ = ram;
    // SAFETY: the caller proves ownership, initialization, mapping, length
    // and non-overlap. No user virtual pointer is dereferenced here.
    unsafe {
        core::ptr::copy_nonoverlapping(source.0 as *const u8, destination.0 as *mut u8, length)
    };
}
