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

/// Lightweight non-owning view of one live RAM-file page (either exclusive or
/// shared) passed to batched VFS page callbacks.
#[derive(Clone, Copy)]
pub struct PageView {
    bytes: NonNull<u8>,
}

impl PageView {
    /// # Safety
    /// `bytes` must point to a live, initialized, exclusive/sole-hart-owned
    /// `FRAME_SIZE`-byte page backing for the duration of the view.
    #[inline(always)]
    pub(crate) unsafe fn new(bytes: NonNull<u8>) -> Self {
        Self { bytes }
    }

    #[inline(always)]
    pub fn read(self, offset: usize, out: &mut [u8]) {
        assert!(offset <= FRAME_SIZE && out.len() <= FRAME_SIZE - offset);
        // SAFETY: live sole-hart page backing, checked bounds, disjoint output.
        unsafe {
            phys::fast_copy_nonoverlapping(
                self.bytes.as_ptr().add(offset),
                out.as_mut_ptr(),
                out.len(),
            )
        };
    }

    #[inline(always)]
    pub fn write(self, offset: usize, input: &[u8]) {
        assert!(offset <= FRAME_SIZE && input.len() <= FRAME_SIZE - offset);
        // SAFETY: live sole-hart page backing, checked bounds, disjoint input.
        unsafe {
            phys::fast_copy_nonoverlapping(
                input.as_ptr(),
                self.bytes.as_ptr().add(offset),
                input.len(),
            )
        };
    }
}

pub struct SharedPage {
    bytes: NonNull<UnsafeCell<[u8; FRAME_SIZE]>>,
    frame: Option<OwnedFrames<'static, 'static>>,
}
impl PageSource {
    /// Allocate an unzeroed frame directly from the frame pool without wrapping
    /// it in a heap `Rc<SharedPage>`. Returns `None` on frame exhaustion or for
    /// `PageSource::Heap` (which callers serve via [`Self::allocate`]).
    #[inline]
    pub(crate) fn allocate_exclusive_unzeroed(
        self,
    ) -> Option<(NonNull<u8>, OwnedFrames<'static, 'static>)> {
        let Self::Frames(pool, _ram) = self else {
            return None;
        };
        let frame = pool.allocate()?;
        let bytes = NonNull::new(phys::phys_to_virt(frame.address()) as *mut u8)?;
        Some((bytes, frame))
    }

    /// Allocate up to `count` unzeroed physical frames in a single pool borrow.
    #[inline]
    pub(crate) fn allocate_exclusive_batch_unzeroed<F>(self, count: usize, mut push: F) -> usize
    where
        F: FnMut(NonNull<u8>, OwnedFrames<'static, 'static>),
    {
        let Self::Frames(pool, _ram) = self else {
            return 0;
        };
        pool.allocate_batch(count, |frame| {
            if let Some(bytes) = NonNull::new(phys::phys_to_virt(frame.address()) as *mut u8) {
                push(bytes, frame);
            }
        })
    }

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
    pub(crate) fn from_frame(bytes: NonNull<u8>, frame: OwnedFrames<'static, 'static>) -> Self {
        Self {
            bytes: bytes.cast(),
            frame: Some(frame),
        }
    }

    #[inline(always)]
    pub(crate) fn raw_ptr(&self) -> NonNull<u8> {
        self.bytes.cast()
    }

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
