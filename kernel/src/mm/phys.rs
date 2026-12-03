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

/// Kernel direct-map virtual base for physical RAM access after paging turns on.
///
/// On LoongArch64, QEMU virt splits physical RAM below 256 MiB (`0x0..0x1000_0000`),
/// colliding with the low user window if identity-mapped in `PGDL`; mapping all RAM
/// into the `PGDH` direct-map window leaves `PGDL` free for user addresses while
/// retaining a single checked translation boundary here.
#[cfg(target_arch = "loongarch64")]
pub const DIRECT_MAP_BASE: usize = 0xffff_8000_0000_0000;
/// Kernel direct-map virtual base on RISC-V (identity-mapped RAM above `USER_VA_END`).
#[cfg(not(target_arch = "loongarch64"))]
pub const DIRECT_MAP_BASE: usize = 0;

/// Translate a physical RAM address to its active kernel virtual address.
pub const fn phys_to_virt(address: PhysAddr) -> usize {
    DIRECT_MAP_BASE + address.0
}

/// Translate an active kernel direct-map pointer address back to physical RAM.
pub fn virt_to_phys(address: usize) -> PhysAddr {
    PhysAddr(
        address
            .checked_sub(DIRECT_MAP_BASE)
            .expect("kernel direct-map address below DIRECT_MAP_BASE"),
    )
}

/// Marker for RAM that the kernel maps through its controlled physical view.
///
/// Creating the marker is the single place that asserts the physical-view
/// mapping, the ownership of the frames and the absence of concurrent writers.
/// Every later physical access is justified by this marker.
#[derive(Clone, Copy)]
pub struct IdentityRam {
    _private: (),
}

impl IdentityRam {
    /// # Safety
    /// The caller must guarantee that every frame the pool hands out is real
    /// RAM, that the kernel's current mapping exposes that RAM through
    /// `phys_to_virt`, and that no device or second CPU writes it concurrently.
    pub unsafe fn new() -> Self {
        Self { _private: () }
    }
}

/// Read one 64-bit slot from mapped physical RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped through `phys_to_virt`, and
/// `address` must be an 8-byte aligned slot inside that RAM.
pub unsafe fn read_u64(ram: &IdentityRam, address: PhysAddr) -> u64 {
    let _ = ram;
    // SAFETY: the caller guarantees an aligned, readable RAM slot.
    unsafe { (phys_to_virt(address) as *const u64).read_volatile() }
}

/// Write one 64-bit slot into mapped physical RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped through `phys_to_virt`, and
/// `address` must be an 8-byte aligned slot inside that RAM which the caller
/// exclusively owns.
pub unsafe fn write_u64(ram: &IdentityRam, address: PhysAddr, value: u64) {
    let _ = ram;
    // SAFETY: the caller guarantees an aligned, writable RAM slot.
    unsafe { (phys_to_virt(address) as *mut u64).write_volatile(value) };
}

/// Zero `count` bytes of mapped physical RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped through `phys_to_virt`,
/// `address` must address that RAM, and the caller must exclusively own the
/// whole range.
pub unsafe fn zero_identity(ram: &IdentityRam, address: PhysAddr, count: usize) {
    let _ = ram;
    // SAFETY: the caller guarantees writable, exclusively owned mapped RAM
    // for the whole range.
    unsafe { core::ptr::write_bytes(phys_to_virt(address) as *mut u8, 0, count) };
}

/// Copy `source` into mapped physical RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped through `phys_to_virt`,
/// `destination` must address that RAM, the caller must exclusively own that
/// range, and the two ranges must not overlap.
pub unsafe fn copy_to_identity(ram: &IdentityRam, destination: PhysAddr, source: &[u8]) {
    let _ = ram;
    // SAFETY: the caller guarantees a writable, exclusively owned destination
    // that does not overlap the source.
    unsafe {
        core::ptr::copy_nonoverlapping(
            source.as_ptr(),
            phys_to_virt(destination) as *mut u8,
            source.len(),
        )
    };
}

/// Copy `destination.len()` bytes out of mapped physical RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped through `phys_to_virt`, `source`
/// must address that RAM, and the range must not be modified concurrently by a
/// device or another CPU.
pub unsafe fn copy_from_identity(ram: &IdentityRam, source: PhysAddr, destination: &mut [u8]) {
    let _ = ram;
    // SAFETY: the caller guarantees readable mapped RAM for the whole range;
    // the copy keeps the two ranges disjoint.
    unsafe {
        core::ptr::copy_nonoverlapping(
            phys_to_virt(source) as *const u8,
            destination.as_mut_ptr(),
            destination.len(),
        )
    };
}

/// Copy between disjoint owned frames in the controlled physical view.
///
/// # Safety
/// Both whole ranges must be live mapped RAM; destination is exclusively owned,
/// source is frozen, and the ranges must not overlap.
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
        core::ptr::copy_nonoverlapping(
            phys_to_virt(source) as *const u8,
            phys_to_virt(destination) as *mut u8,
            length,
        )
    };
}

/// Temporarily view `length` initialized bytes of mapped physical RAM through
/// the controlled direct-map window without escaping the reference.
///
/// # Safety
/// `ram` must vouch for RAM mapped through `phys_to_virt`, the range must be
/// initialized, live, and not mutated concurrently during `f`.
pub unsafe fn with_identity_slice<R>(
    ram: &IdentityRam,
    source: PhysAddr,
    length: usize,
    f: impl FnOnce(&[u8]) -> R,
) -> R {
    let _ = ram;
    // SAFETY: caller proves live, initialized, non-mutated direct-mapped RAM.
    let slice = unsafe { core::slice::from_raw_parts(phys_to_virt(source) as *const u8, length) };
    f(slice)
}

/// Temporarily view `length` initialized bytes of exclusively owned mapped
/// physical RAM as mutable without escaping the reference.
///
/// # Safety
/// `ram` must vouch for RAM mapped through `phys_to_virt`, the range must be
/// initialized, live, exclusively owned, and disjoint from any memory `f`
/// aliases (e.g., never pass a `UserFrame::Shared` file page into filesystem I/O).
pub unsafe fn with_identity_slice_mut<R>(
    ram: &IdentityRam,
    destination: PhysAddr,
    length: usize,
    f: impl FnOnce(&mut [u8]) -> R,
) -> R {
    let _ = ram;
    // SAFETY: caller proves exclusively owned, initialized, non-aliased RAM.
    let slice =
        unsafe { core::slice::from_raw_parts_mut(phys_to_virt(destination) as *mut u8, length) };
    f(slice)
}
