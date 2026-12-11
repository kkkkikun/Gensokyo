//! Canonical RAM-file pages shared by descriptor IO and user mappings.
//! Rc owners stay on one hart. No Rust byte reference survives a copy or
//! escapes to user mode. Production uses zeroed FramePool leases.
use super::{
    owned::{FramePool, OwnedFrames},
    phys::{self, IdentityRam},
    PhysAddr, FRAME_SIZE,
};
use alloc::{
    alloc::{alloc_zeroed, dealloc},
    rc::Rc,
};
use core::{alloc::Layout, cell::UnsafeCell, ptr::NonNull};

#[derive(Clone, Copy)]
pub enum PageSource {
    /// Heap-backed pages for portable filesystem fixtures and component probes.
    Heap,
    Frames(&'static FramePool<'static>, IdentityRam),
}

pub struct SharedPage {
    bytes: NonNull<UnsafeCell<[u8; FRAME_SIZE]>>,
    frame: Option<OwnedFrames<'static, 'static>>,
}
impl PageSource {
    pub(crate) fn allocate(self) -> Option<Rc<SharedPage>> {
        let Self::Frames(pool, ram) = self else {
            return SharedPage::new_heap();
        };
        let frame = pool.allocate()?;
        let address = frame.address();
        // SAFETY: the owned lease covers exactly one aligned, exclusive frame
        // in the active kernel direct map. No user mapping or DMA owns it yet.
        unsafe { phys::zero_identity(&ram, address, FRAME_SIZE) };
        let bytes = NonNull::new(phys::phys_to_virt(address) as *mut _)?;
        Rc::try_new(SharedPage {
            bytes,
            frame: Some(frame),
        })
        .ok()
    }
}

impl SharedPage {
    fn new_heap() -> Option<Rc<Self>> {
        let layout = Layout::from_size_align(FRAME_SIZE, FRAME_SIZE).ok()?;
        // SAFETY: one complete aligned, zero-initialized allocation. The owning
        // value frees exactly this layout, also when Rc allocation fails.
        let bytes = NonNull::new(unsafe { alloc_zeroed(layout) })?.cast();
        Rc::try_new(Self { bytes, frame: None }).ok()
    }
    /// No shared/mutable Rust reference into the page is ever constructed.
    /// Caller scheduling excludes hardware/device writers during this copy.
    pub fn read(&self, offset: usize, out: &mut [u8]) {
        assert!(offset <= FRAME_SIZE && out.len() <= FRAME_SIZE - offset);
        // SAFETY: initialized live allocation, checked bounds, disjoint output;
        // !Send/!Sync ownership and inactive-user service exclude concurrency.
        unsafe {
            phys::fast_copy_nonoverlapping(
                self.bytes.as_ptr().cast::<u8>().add(offset),
                out.as_mut_ptr(),
                out.len(),
            )
        };
    }
    pub fn write(&self, offset: usize, input: &[u8]) {
        assert!(offset <= FRAME_SIZE && input.len() <= FRAME_SIZE - offset);
        // SAFETY: checked live allocation, no Rust aliases into byte storage;
        // input is a separate kernel buffer, hardware users are inactive.
        unsafe {
            phys::fast_copy_nonoverlapping(
                input.as_ptr(),
                self.bytes.as_ptr().cast::<u8>().add(offset),
                input.len(),
            )
        };
    }
    pub fn zero(&self, offset: usize, len: usize) {
        assert!(offset <= FRAME_SIZE && len <= FRAME_SIZE - offset);
        // SAFETY: checked live allocation, no Rust aliases into byte storage;
        // hardware users are inactive on the sole hart.
        unsafe { phys::fast_zero_bytes(self.bytes.as_ptr().cast::<u8>().add(offset), len) };
    }
    /// # Safety
    /// Keep an owner alive for every installed leaf and invalidate its TLB
    /// entries before dropping the last owner. Heap fixtures may only be
    /// mapped when their heap lives in the kernel RAM direct map.
    pub unsafe fn identity_address(&self) -> PhysAddr {
        self.frame.as_ref().map_or_else(
            || phys::virt_to_phys(self.bytes.as_ptr() as usize),
            OwnedFrames::address,
        )
    }
}
impl Drop for SharedPage {
    fn drop(&mut self) {
        if self.frame.is_some() {
            return; // The field returns this frame to the pool after Drop.
        }
        // SAFETY: last Rc, all mapping leases are gone; matching live allocation.
        unsafe {
            dealloc(
                self.bytes.as_ptr().cast(),
                Layout::from_size_align(FRAME_SIZE, FRAME_SIZE).unwrap(),
            )
        };
    }
}
