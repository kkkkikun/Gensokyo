//! Transitional kernel address space: identity RAM, W^X sections and test aliases.

use gensokyo::{
    boot::BootInfo,
    mm::{owned::FramePool, PhysAddr},
    paging::{PageError, PageTables, Permissions, TableStore, VirtAddr, BLOCK_SIZE, PAGE_SIZE},
};

pub const TEST_VA: usize = 0x10_0000_0000;
const HIGH_TEST_VA: usize = 0xffff_ffc0_0000_0000;
const MAX_TABLES: usize = 128;

unsafe extern "C" {
    static kernel_text_start: u8;
    static kernel_text_end: u8;
    static kernel_rodata_start: u8;
    static kernel_rodata_end: u8;
    static boot_stack_guard: u8;
    static boot_stack_bottom: u8;
}

/// Storage of the permanent kernel root.
///
/// The kernel root is never destroyed, so its table pages are retained for the
/// whole boot. A finite user address space must own its tables instead.
pub(crate) struct RawTables<'a, 'b> {
    frames: &'a FramePool<'b>,
    pages: [PhysAddr; MAX_TABLES],
    len: usize,
    active: bool,
    last_page: core::cell::Cell<PhysAddr>,
}

impl RawTables<'_, '_> {
    fn table_va(&self, page: PhysAddr) -> usize {
        if self.active {
            gensokyo::mm::phys::phys_to_virt(page)
        } else {
            page.0
        }
    }

    #[inline]
    fn pointer(&self, page: PhysAddr, index: usize) -> Result<*mut u64, PageError> {
        if index >= 512 {
            return Err(PageError::InvalidTable);
        }
        if self.last_page.get() != page {
            if !self.pages[..self.len].contains(&page) {
                return Err(PageError::InvalidTable);
            }
            self.last_page.set(page);
        }
        Ok((self.table_va(page) + index * 8) as *mut u64)
    }
}

impl TableStore for RawTables<'_, '_> {
    fn allocate_table(&mut self) -> Result<PhysAddr, PageError> {
        if self.len == MAX_TABLES {
            return Err(PageError::Capacity);
        }
        let owned = self.frames.allocate().ok_or(PageError::NoFrames)?;
        let page = owned.address();
        let base = self.table_va(page);
        // SAFETY: newly owned writable RAM, no other references, physical before
        // paging activation or direct-mapped afterward. Initialize all PTEs
        // before publishing a pointer.
        unsafe {
            for index in 0..512 {
                ((base + index * 8) as *mut u64).write_volatile(0);
            }
        }
        self.pages[self.len] = page;
        self.len += 1;
        // The current kernel root is never destroyed: retain its backing for
        // the whole boot. Future finite address spaces must retain owned handles.
        owned.leak();
        Ok(page)
    }

    fn read(&self, table: PhysAddr, index: usize) -> Result<u64, PageError> {
        let pointer = self.pointer(table, index)?;
        // SAFETY: pointer is an aligned initialized slot in a table we own.
        Ok(unsafe { pointer.read_volatile() })
    }

    fn write(&mut self, table: PhysAddr, index: usize, value: u64) -> Result<(), PageError> {
        let pointer = self.pointer(table, index)?;
        // SAFETY: as above; one CPU owns changes, interrupts remain disabled.
        unsafe { pointer.write_volatile(value) };
        Ok(())
    }
}

pub struct KernelPaging<'a, 'b> {
    tables: PageTables,
    store: RawTables<'a, 'b>,
    share_plan: core::cell::Cell<Option<gensokyo::paging::KernelSharePlan>>,
}

/// # Safety
/// Frames describe exclusive real RAM, including writable metadata, while the
/// kernel is still using physical addressing. No competing mappings/CPU/DMA may
/// change tables. The current stack must be the identity-mapped boot stack.
#[inline(never)]
pub unsafe fn initialize<'a, 'b>(
    info: &BootInfo,
    frames: &'a FramePool<'b>,
) -> Result<KernelPaging<'a, 'b>, PageError> {
    let mut store = RawTables {
        frames,
        pages: [PhysAddr(0); MAX_TABLES],
        len: 0,
        active: false,
        last_page: core::cell::Cell::new(PhysAddr(usize::MAX)),
    };
    let mut tables = PageTables::new(crate::arch::paging::FORMAT, &mut store)?;
    let text_start = core::ptr::addr_of!(kernel_text_start) as usize;
    let text_end = core::ptr::addr_of!(kernel_text_end) as usize;
    let ro_start = core::ptr::addr_of!(kernel_rodata_start) as usize;
    let ro_end = core::ptr::addr_of!(kernel_rodata_end) as usize;
    let guard = core::ptr::addr_of!(boot_stack_guard) as usize;
    let stack = core::ptr::addr_of!(boot_stack_bottom) as usize;
    assert_eq!(stack - guard, PAGE_SIZE);
    let boundaries = [text_start, text_end, ro_start, ro_end, guard, stack];

    for ram in info.ram.as_slice() {
        if ram.start % PAGE_SIZE != 0 || ram.end % PAGE_SIZE != 0 {
            return Err(PageError::InvalidAddress);
        }
        if gensokyo::mm::phys::DIRECT_MAP_BASE != 0 {
            let dm_start = ram.start.max(PAGE_SIZE);
            if dm_start < ram.end {
                map_offset(
                    &mut tables,
                    &mut store,
                    gensokyo::mm::phys::DIRECT_MAP_BASE + dm_start,
                    dm_start,
                    ram.end - dm_start,
                    Permissions::RW,
                )?;
            }
        }
        let mut cursor = ram.start.max(PAGE_SIZE);
        if gensokyo::mm::phys::DIRECT_MAP_BASE != 0 {
            // Leave the low user window unmapped in PGDL on LoongArch64; low
            // RAM is accessed through the PGDH direct-map window instead.
            cursor = cursor.max(gensokyo::mm::user::USER_VA_END);
        }
        while cursor < ram.end {
            let end = boundaries
                .iter()
                .copied()
                .filter(|&b| b > cursor)
                .min()
                .unwrap_or(ram.end)
                .min(ram.end);
            if !(guard <= cursor && cursor < stack) {
                let permissions = if text_start <= cursor && cursor < text_end {
                    Permissions::RX
                } else if ro_start <= cursor && cursor < ro_end {
                    Permissions::READ
                } else {
                    Permissions::RW
                };
                map_identity(&mut tables, &mut store, cursor, end, permissions)?;
            }
            cursor = end;
        }
    }
    for &(start, size) in crate::arch::paging::MMIO {
        map_identity(
            &mut tables,
            &mut store,
            start,
            start + size,
            Permissions::DEVICE,
        )?;
    }
    assert_eq!(
        tables.translate(&store, VirtAddr(text_start))?.permissions,
        Permissions::RX
    );
    assert_eq!(
        tables.translate(&store, VirtAddr(ro_start))?.permissions,
        Permissions::READ
    );
    assert_eq!(
        tables.translate(&store, VirtAddr(guard)),
        Err(PageError::NotMapped)
    );
    assert_eq!(
        tables.translate(&store, VirtAddr(0)),
        Err(PageError::NotMapped)
    );
    let roots = tables.roots();
    // SAFETY: identity/direct maps preserve executing code, SP, vector,
    // metadata and all table RAM; MMIO is explicitly mapped. Table frames
    // remain allocated/owned.
    unsafe { crate::arch::paging::activate(roots) };
    store.active = true;
    crate::println!("Gensokyo: paging enabled (arch={})", crate::arch::NAME);
    crate::arch::paging::report_state();
    Ok(KernelPaging {
        tables,
        store,
        share_plan: core::cell::Cell::new(None),
    })
}

fn map_identity(
    tables: &mut PageTables,
    store: &mut impl TableStore,
    start: usize,
    end: usize,
    permissions: Permissions,
) -> Result<(), PageError> {
    map_offset(tables, store, start, start, end - start, permissions)
}

fn map_offset(
    tables: &mut PageTables,
    store: &mut impl TableStore,
    mut va_start: usize,
    mut pa_start: usize,
    mut length: usize,
    permissions: Permissions,
) -> Result<(), PageError> {
    while length > 0 {
        let size =
            if va_start % BLOCK_SIZE == 0 && pa_start % BLOCK_SIZE == 0 && length >= BLOCK_SIZE {
                BLOCK_SIZE
            } else {
                PAGE_SIZE
            };
        tables.map(
            store,
            VirtAddr(va_start),
            PhysAddr(pa_start),
            size,
            permissions,
        )?;
        va_start += size;
        pa_start += size;
        length -= size;
    }
    Ok(())
}

impl<'a, 'b> KernelPaging<'a, 'b> {
    /// The active kernel root and its table storage.
    ///
    /// A user address space copies this kernel half. The copy shares the
    /// kernel's data frames, so the store type stays crate-private and the
    /// kernel keeps sole ownership of its own tables.
    #[allow(dead_code)]
    pub(crate) fn kernel_half(&self) -> (&PageTables, &RawTables<'a, 'b>) {
        (&self.tables, &self.store)
    }

    /// Return a cached zero-heap snapshot of immutable kernel mappings for O(1)
    /// `fork`/`execve` user address-space creation. Invalidated on any kernel
    /// MMIO mapping mutation (`map_device`/`map_rtc`/`map_pci_window`).
    #[allow(dead_code)]
    pub(crate) fn share_plan(&self) -> Option<gensokyo::paging::KernelSharePlan> {
        if let Some(plan) = self.share_plan.get() {
            return Some(plan);
        }
        let plan = self
            .tables
            .capture_kernel_share(&self.store, gensokyo::mm::user::USER_VA_END)?;
        self.share_plan.set(Some(plan));
        Some(plan)
    }

    /// Map a device window into the kernel half of the address space.
    ///
    /// The window is mapped as device memory: it is readable and writable,
    /// it may not be executed and it carries no user bit, so a program in
    /// user mode cannot reach it. The mapping is identity, because the
    /// device window of the platform lives at its own physical address.
    ///
    /// The translation cache is invalidated afterwards, because the mapping
    /// is published after the page tables were activated.
    #[allow(dead_code)]
    pub fn map_device(&mut self, start: usize, size: usize) -> Result<(), PageError> {
        // Only the device windows of the platform may be mapped. The check
        // lives in the interface, so that a caller cannot turn a page of the
        // random access memory into a device window by accident.
        if size != gensokyo::mm::paging::VIRTIO_MMIO_SLOT_SIZE
            || start % gensokyo::mm::paging::VIRTIO_MMIO_SLOT_SIZE != 0
            || !(gensokyo::mm::paging::VIRTIO_MMIO_WINDOW_START
                ..gensokyo::mm::paging::VIRTIO_MMIO_WINDOW_END)
                .contains(&start)
        {
            return Err(PageError::InvalidAddress);
        }
        // A live page is never replaced.
        if self.tables.translate(&self.store, VirtAddr(start)).is_ok() {
            return Err(PageError::AlreadyMapped);
        }
        let end = start.checked_add(size).ok_or(PageError::InvalidAddress)?;
        // The window is published page by page. A failure in the middle
        // leaves the pages that were already published in place: they belong
        // to the kernel half, and the intermediate tables that hold them stay
        // with the kernel, so no frame that a table still names is released.
        //
        // The translation cache is invalidated in every case, before the
        // result is returned, so that the cache never keeps an entry that the
        // page tables do not describe, not even when the mapping failed in the
        // middle.
        let result = map_identity(
            &mut self.tables,
            &mut self.store,
            start,
            end,
            Permissions::DEVICE,
        );
        self.share_plan.set(None);
        crate::arch::paging::flush();
        result
    }

    /// Install the supported RTC page in the kernel's high half. The low
    /// physical address can also be a valid user ELF virtual address.
    #[cfg(feature = "disk-elf")]
    pub(crate) fn map_rtc(&mut self) -> Result<(), PageError> {
        let result = self.tables.map(
            &mut self.store,
            VirtAddr(crate::rtc::RTC_VA),
            PhysAddr(crate::rtc::RTC_PA),
            PAGE_SIZE,
            Permissions::DEVICE,
        );
        self.share_plan.set(None);
        crate::arch::paging::flush();
        result
    }

    /// Translate a mapped virtual address inside the active kernel root.
    #[cfg(target_arch = "loongarch64")]
    #[allow(dead_code)]
    pub fn translate(&self, va: usize) -> Result<gensokyo::paging::Mapping, PageError> {
        self.tables.translate(&self.store, VirtAddr(va))
    }

    /// Map a validated LoongArch64 PCIe ECAM or BAR MMIO window into `PGDH` as
    /// `Permissions::DEVICE` (`U=0`, `NX=1`, strongly ordered uncached `MAT=0`).
    #[cfg(target_arch = "loongarch64")]
    #[allow(dead_code)]
    pub fn map_pci_window(&mut self, va: usize, pa: usize, size: usize) -> Result<(), PageError> {
        let valid_va = gensokyo::mm::paging::la64_pci_ecam_va(pa, size) == Some(va)
            || gensokyo::mm::paging::la64_pci_mmio_va(pa, size) == Some(va);
        if !valid_va {
            return Err(PageError::InvalidAddress);
        }
        if !self.tables.is_range_free(&self.store, VirtAddr(va), size)? {
            return Err(PageError::AlreadyMapped);
        }
        let result = map_offset(
            &mut self.tables,
            &mut self.store,
            va,
            pa,
            size,
            Permissions::DEVICE,
        );
        self.share_plan.set(None);
        crate::arch::paging::flush();
        result
    }

    pub fn check_aliases(&mut self) {
        let before = self.store.frames.free_frames();
        let old_tables = self.store.len;
        let first = self.store.frames.allocate().expect("alias frame");
        let second = self.store.frames.allocate().expect("remap frame");
        let address = VirtAddr(TEST_VA);
        self.tables
            .map(
                &mut self.store,
                address,
                first.address(),
                PAGE_SIZE,
                Permissions::RW,
            )
            .unwrap();
        self.tables
            .map(
                &mut self.store,
                VirtAddr(HIGH_TEST_VA),
                first.address(),
                PAGE_SIZE,
                Permissions::RW,
            )
            .unwrap();
        crate::arch::paging::flush();
        // SAFETY: direct-map and test aliases refer to our two exclusive frames;
        // no Rust references alias them and no user/DMA/concurrent CPU exists.
        unsafe {
            let first_va = gensokyo::mm::phys::phys_to_virt(first.address());
            let second_va = gensokyo::mm::phys::phys_to_virt(second.address());
            (first_va as *mut usize).write_volatile(0x12345678);
            assert_eq!((TEST_VA as *const usize).read_volatile(), 0x12345678);
            (TEST_VA as *mut usize).write_volatile(0x87654321);
            assert_eq!((first_va as *const usize).read_volatile(), 0x87654321);
            assert_eq!((HIGH_TEST_VA as *const usize).read_volatile(), 0x87654321);
            (second_va as *mut usize).write_volatile(0xabcdef);
        }
        assert_eq!(
            self.tables
                .translate(&self.store, VirtAddr(TEST_VA + 8))
                .unwrap()
                .physical,
            PhysAddr(first.address().0 + 8)
        );
        let old = self
            .tables
            .remap_page(&mut self.store, address, second.address(), Permissions::RW)
            .unwrap();
        assert_eq!(old.physical, first.address());
        crate::arch::paging::flush();
        // SAFETY: the flushed mapping now points at the owned second frame.
        unsafe { assert_eq!((TEST_VA as *const usize).read_volatile(), 0xabcdef) };
        let old = self.tables.unmap(&mut self.store, address).unwrap();
        assert_eq!(old.physical, second.address());
        assert_eq!(
            self.tables
                .unmap(&mut self.store, VirtAddr(HIGH_TEST_VA))
                .unwrap()
                .physical,
            first.address()
        );
        crate::arch::paging::flush();
        assert_eq!(
            self.tables.translate(&self.store, address),
            Err(PageError::NotMapped)
        );
        assert_eq!(
            self.tables.translate(&self.store, VirtAddr(HIGH_TEST_VA)),
            Err(PageError::NotMapped)
        );
        // Remove/flush every temporary mapping before the owning handles drop.
        // The permanent RAM identity view remains a non-owning access mechanism.
        drop((first, second));
        assert_eq!(
            self.store.frames.free_frames() + self.store.len - old_tables,
            before
        );
        crate::println!(
            "  page-table-frames={} free-after-paging={}",
            self.store.len,
            self.store.frames.free_frames()
        );
        crate::println!("Gensokyo: paging checks passed (alias, remap, unmap, frame recycle)");
    }

    pub fn maybe_trigger_fault(&mut self) {
        if cfg!(feature = "paging-unmapped") {
            crate::println!("Gensokyo: paging probe kind=unmapped target={:#x}", TEST_VA);
            // SAFETY: alias was removed/flushed by check_aliases; fatal probe.
            unsafe { crate::arch::paging::fault_load(TEST_VA) };
        }
        if cfg!(feature = "paging-text-write") {
            let target = core::ptr::addr_of!(kernel_text_start) as usize;
            crate::println!(
                "Gensokyo: paging probe kind=text-write target={:#x}",
                target
            );
            // SAFETY: deliberately probe kernel text write protection.
            unsafe { crate::arch::paging::fault_store(target) };
        }
        if cfg!(feature = "paging-ro-write") {
            let target = core::ptr::addr_of!(kernel_rodata_start) as usize;
            crate::println!("Gensokyo: paging probe kind=ro-write target={:#x}", target);
            // SAFETY: deliberately probe read-only data protection.
            unsafe { crate::arch::paging::fault_store(target) };
        }
        if cfg!(feature = "paging-noexec") {
            let frame = self.store.frames.allocate().expect("NX probe frame");
            // SAFETY: initialize an owned frame via its direct-map view with a
            // valid return instruction; if NX is broken, the probe returns and
            // fails rather than inventing an unrelated illegal-instruction fault.
            unsafe {
                (gensokyo::mm::phys::phys_to_virt(frame.address()) as *mut u32)
                    .write_volatile(crate::arch::paging::RETURN_INSTRUCTION)
            };
            self.tables
                .map(
                    &mut self.store,
                    VirtAddr(TEST_VA),
                    frame.address(),
                    PAGE_SIZE,
                    Permissions::RW,
                )
                .unwrap();
            crate::arch::paging::flush();
            crate::println!("Gensokyo: paging probe kind=noexec target={:#x}", TEST_VA);
            // SAFETY: initialized code exists but the owned mapping is NX.
            unsafe { crate::arch::paging::fault_execute(TEST_VA) };
        }
    }
}

#[no_mangle]
extern "C" fn paging_probe_returned() -> ! {
    panic!("paging fault probe unexpectedly returned")
}
