//! Dedicated heap pages for canonical RAM-file bytes, never allocator metadata.
//! Unlike FramePool leases these own their storage without borrowing a boot
//! allocator. Rc users remain single-hart (!Send/!Sync); no Rust byte reference
//! escapes an operation or survives return to user mode. Kernel heap RAM is
//! identity mapped and reserved from FramePool for the entire boot.
use super::{PhysAddr, FRAME_SIZE};
use alloc::{
    alloc::{alloc_zeroed, dealloc},
    rc::Rc,
};
use core::{alloc::Layout, cell::UnsafeCell, ptr::NonNull};

pub struct SharedPage {
    bytes: NonNull<UnsafeCell<[u8; FRAME_SIZE]>>,
}
impl SharedPage {
    pub fn new() -> Option<Rc<Self>> {
        let layout = Layout::from_size_align(FRAME_SIZE, FRAME_SIZE).ok()?;
        // SAFETY: one complete aligned, zero-initialized allocation. The owning
        // value frees exactly this layout, also when Rc allocation fails.
        let bytes = NonNull::new(unsafe { alloc_zeroed(layout) })?.cast();
        Rc::try_new(Self { bytes }).ok()
    }
    /// No shared/mutable Rust reference into the page is ever constructed.
    /// Caller scheduling excludes hardware/device writers during this copy.
    pub(crate) fn read(&self, offset: usize, out: &mut [u8]) {
        assert!(offset <= FRAME_SIZE && out.len() <= FRAME_SIZE - offset);
        // SAFETY: initialized live allocation, checked bounds, disjoint output;
        // !Send/!Sync ownership and inactive-user service exclude concurrency.
        unsafe {
            core::ptr::copy_nonoverlapping(
                self.bytes.as_ptr().cast::<u8>().add(offset),
                out.as_mut_ptr(),
                out.len(),
            )
        };
    }
    pub(crate) fn write(&self, offset: usize, input: &[u8]) {
        assert!(offset <= FRAME_SIZE && input.len() <= FRAME_SIZE - offset);
        // SAFETY: checked live allocation, no Rust aliases into byte storage;
        // input is a separate kernel buffer, hardware users are inactive.
        unsafe {
            core::ptr::copy_nonoverlapping(
                input.as_ptr(),
                self.bytes.as_ptr().cast::<u8>().add(offset),
                input.len(),
            )
        };
    }
    /// # Safety
    /// Kernel heap must be backed by direct-mapped real RAM, reserved from
    /// FramePool. Keep an owning Rc alive for every installed user leaf; stop
    /// user execution and invalidate TLBs before dropping the last map owner.
    pub unsafe fn identity_address(&self) -> PhysAddr {
        super::phys::virt_to_phys(self.bytes.as_ptr() as usize)
    }
}
impl Drop for SharedPage {
    fn drop(&mut self) {
        // SAFETY: last Rc, all mapping leases are gone; matching live allocation.
        unsafe {
            dealloc(
                self.bytes.as_ptr().cast(),
                Layout::from_size_align(FRAME_SIZE, FRAME_SIZE).unwrap(),
            )
        };
    }
}
