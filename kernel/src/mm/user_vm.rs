//! Inactive-space VM transactions. Private frames own their storage; shared
//! anonymous pages share reference-counted pool frames across fork; shared file
//! pages retain canonical inode leases. All use the same atomic table swap; page
//! tables are copied into a private candidate, mutated, then swapped only
//! after every fallible step succeeded. This favors rollback clarity over
//! fine-grained page-table journals at the current bounded scale.

use super::*;

pub const MMAP_BASE: usize = 0x3000_0000;
pub const MAX_MAP_BYTES: usize = 16 * 1024 * 1024;
const MAX_VM_PAGES: usize = 8192;

pub enum MemoryBacking {
    Anonymous,
    SharedAnonymous,
    FileShared(crate::fs::ramfs::SharedFilePage),
    FilePrivate { beyond_eof: bool },
}

impl UserPage<'_, '_> {
    pub(super) fn visible(&self) -> bool {
        !self.beyond_eof
            && (self.permissions.read || self.permissions.write || self.permissions.execute)
    }
}

impl<'pool, 'storage> UserAddressSpace<'pool, 'storage> {
    /// Install one private RX page at a free VA. VM replacement and
    /// protection operations leave this mapping intact until exec or drop.
    ///
    /// # Safety
    /// Call with the user root inactive and translations flushed on the
    /// only hart. Synchronize instruction fetch before reentry.
    pub unsafe fn install_signal_restorer(&mut self, code: &[u8; 8]) -> Result<usize, UserError> {
        if let Some(address) = self.signal_restorer {
            return Ok(address);
        }
        let address = self.find_mapping(0, PAGE_SIZE)?;
        let frame = self.map_user_page(address, Permissions::RX)?;
        // SAFETY: this is a newly allocated private RAM frame in the inactive
        // address space. The copy initializes only its first eight bytes.
        unsafe { phys::copy_to_identity(self.store.ram, frame, code) };
        self.signal_restorer = Some(address);
        Ok(address)
    }

    fn check_restorer_overlap(&self, start: usize, end: usize) -> Result<(), UserError> {
        if self
            .signal_restorer
            .is_some_and(|page| (start..end).contains(&page))
        {
            return Err(UserError::AccessDenied);
        }
        Ok(())
    }

    /// Synchronize a byte range of existing user mappings at the inactive
    /// root. Shared file and shared anonymous pages are already backed by the
    /// canonical physical page, so no writeback or alias sync is needed.
    /// Private pages never write back. No other shared backend or locked
    /// mapping is supported by this VM.
    pub fn sync_mapped_range(&self, address: usize, length: usize) -> Result<(), UserError> {
        if address % PAGE_SIZE != 0 {
            return Err(UserError::OutOfRange);
        }
        if length == 0 {
            return Ok(());
        }
        let rounded = length
            .checked_add(PAGE_SIZE - 1)
            .ok_or(UserError::NotMapped)?
            & !(PAGE_SIZE - 1);
        validate_user_range(address, rounded).map_err(|_| UserError::NotMapped)?;
        let end = address + rounded;
        // Count owned virtual pages, not hardware leaves. PROT_NONE and
        // whole-EOF reservations are mapped even without a present PTE.
        // Scan existing records once, even for a very large sparse request.
        let mapped = self
            .pages
            .iter()
            .chain(self.heap.iter().flat_map(|heap| heap.pages.iter()))
            .filter(|page| (address..end).contains(&page.address))
            .count();
        if mapped != rounded / PAGE_SIZE {
            return Err(UserError::NotMapped);
        }
        // Order prior user stores before subsequent access to canonical RAM
        // bytes. The sole hart has already stopped executing user code.
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    fn data_pages(&self) -> usize {
        self.pages.len() + self.heap.as_ref().map_or(0, |h| h.pages.len())
    }
    pub(super) fn owned_page(&self, address: usize) -> Option<&UserPage<'pool, 'storage>> {
        self.pages
            .iter()
            .chain(self.heap.iter().flat_map(|h| h.pages.iter()))
            .find(|p| p.address == address)
    }
    pub(super) fn verify_owned_page(&self, page: &UserPage<'_, '_>) -> Result<(), UserError> {
        if !page.permissions.user || page.permissions.device {
            return Err(UserError::HeapInvariant);
        }
        match self.tables.translate(&self.store, VirtAddr(page.address)) {
            Ok(m)
                if page.visible()
                    && m.size == PAGE_SIZE
                    && m.physical == page.frame.address()
                    && m.permissions == page.permissions =>
            {
                Ok(())
            }
            Err(PageError::NotMapped) if !page.visible() => Ok(()),
            _ => Err(UserError::HeapInvariant),
        }
    }
    pub(super) fn publish_owned_page(
        &mut self,
        address: usize,
        physical: PhysAddr,
        permissions: Permissions,
        beyond_eof: bool,
    ) -> Result<(), UserError> {
        if !beyond_eof && (permissions.read || permissions.write || permissions.execute) {
            self.tables
                .map(
                    &mut self.store,
                    VirtAddr(address),
                    physical,
                    PAGE_SIZE,
                    permissions,
                )
                .map_err(UserError::Page)?;
        }
        Ok(())
    }

    fn shadow_tables(
        &mut self,
    ) -> Result<(PageTables, OwnedTableStore<'pool, 'storage>), UserError> {
        if self.retired_frames() != 0 {
            return Err(UserError::HeapInvariant);
        }
        let mut store = OwnedTableStore::new(self.store.pool, self.store.ram);
        #[cfg(feature = "user-probe")]
        {
            store.allocation_budget = self.vm_table_budget.take();
        }
        let mut tables =
            PageTables::new(self.tables.format(), &mut store).map_err(UserError::Page)?;
        tables
            .copy_leaves(&mut store, &self.tables, &self.store)
            .map_err(UserError::Page)?;
        Ok((tables, store))
    }

    fn vm_range(address: usize, length: usize) -> Result<usize, UserError> {
        if address % PAGE_SIZE != 0 || length == 0 {
            return Err(UserError::OutOfRange);
        }
        let rounded = length
            .checked_add(PAGE_SIZE - 1)
            .ok_or(UserError::Overflow)?
            & !(PAGE_SIZE - 1);
        let end = address.checked_add(rounded).ok_or(UserError::OutOfRange)?;
        // Keep the old low-window queries for unmap/protect, including a
        // page-zero hole. Publishing a mapping separately forbids page zero.
        if end > USER_VA_END {
            validate_user_range(address, rounded)?;
        }
        Ok(end)
    }
    /// Check both ownership records (including PROT_NONE) and kernel leaves.
    /// The entire future brk reservation is excluded from nonfixed placement.
    fn region_free(&self, address: usize, length: usize) -> bool {
        let Ok(end) = Self::vm_range(address, length) else {
            return false;
        };
        if address < USER_VA_START {
            return false;
        }
        if self
            .heap
            .as_ref()
            .is_some_and(|h| address < h.limit && h.start < end)
        {
            return false;
        }
        (address..end)
            .step_by(PAGE_SIZE)
            .all(|a| self.owned_page(a).is_none() && self.mapping_at(a).is_none())
    }
    pub fn find_mapping(&self, hint: usize, length: usize) -> Result<usize, UserError> {
        if length == 0 || length > MAX_MAP_BYTES {
            return Err(UserError::OutOfRange);
        }
        let hint = hint & !(PAGE_SIZE - 1);
        if hint != 0 && self.region_free(hint, length) {
            return Ok(hint);
        }
        let rounded = length
            .checked_add(PAGE_SIZE - 1)
            .ok_or(UserError::Overflow)?
            & !(PAGE_SIZE - 1);
        for (low, high) in [(MMAP_BASE, USER_VA_END), (USER_VA_START, MMAP_BASE)] {
            let mut address = low;
            while address.checked_add(rounded).is_some_and(|e| e <= high) {
                if self.region_free(address, rounded) {
                    return Ok(address);
                }
                address = address.checked_add(PAGE_SIZE).ok_or(UserError::Overflow)?;
            }
        }
        Err(UserError::NoFrames)
    }

    /// Commit eager private frames or explicit canonical shared leases, replacing user
    /// pages. Initializer receives a zeroed kernel page and a mapping-relative
    /// offset; it never receives user memory. A failed backing read/allocation
    /// leaves old roots, mappings and bytes unchanged. Metadata capacity may
    /// remain reserved until Space Drop; candidate data/table frames do not.
    ///
    /// # Safety
    /// The sole hart must run the kernel root with SIE=0, all translations of
    /// this inactive space already invalidated, and no active-space borrow or
    /// other CPU/device reference to its user pages. Old roots/frames are
    /// reclaimed immediately only because that contract excludes stale users.
    /// Shared backing must be allocated in the reserved identity-mapped kernel
    /// heap. Its complete aligned page contains only file bytes, no metadata.
    pub unsafe fn map_region(
        &mut self,
        address: usize,
        length: usize,
        mut permissions: Permissions,
        replace: bool,
        mut initialize: impl FnMut(usize, &mut [u8; PAGE_SIZE]) -> Result<MemoryBacking, UserError>,
    ) -> Result<(), UserError> {
        let end = Self::vm_range(address, length)?;
        self.check_restorer_overlap(address, end)?;
        validate_user_range(address, end - address)?;
        if length > MAX_MAP_BYTES {
            return Err(UserError::OutOfRange);
        }
        if permissions.device {
            return Err(UserError::DeviceMapping);
        }
        permissions.user = true;
        if permissions.write {
            permissions.read = true;
        } // Sv39 cannot encode write-only.
        let mut old_count = 0;
        for a in (address..end).step_by(PAGE_SIZE) {
            if let Some(page) = self.owned_page(a) {
                self.verify_owned_page(page)?;
                if !replace {
                    return Err(UserError::AlreadyMapped);
                }
                old_count += 1;
            } else if let Some(mapping) = self.mapping_at(a) {
                return Err(if !mapping.permissions.user {
                    UserError::NotUser
                } else {
                    UserError::HeapInvariant
                });
            }
        }
        let count = (end - address) / PAGE_SIZE;
        if self
            .data_pages()
            .checked_sub(old_count)
            .and_then(|n| n.checked_add(count))
            .is_none_or(|n| n > MAX_VM_PAGES)
        {
            return Err(UserError::OutOfMemory);
        }
        self.pages
            .try_reserve(count)
            .map_err(|_| UserError::OutOfMemory)?;
        if let Some(heap) = self.heap.as_mut() {
            let hi = page_ceil(heap.break_address).min(end);
            let lo = heap.start.max(address);
            if lo < hi {
                heap.pages
                    .try_reserve((hi - lo) / PAGE_SIZE)
                    .map_err(|_| UserError::OutOfMemory)?;
            }
        }
        let mut fresh = Vec::new();
        fresh
            .try_reserve_exact(count)
            .map_err(|_| UserError::OutOfMemory)?;
        for (index, a) in (address..end).step_by(PAGE_SIZE).enumerate() {
            let mut buffer = [0u8; PAGE_SIZE];
            let backing = initialize(index * PAGE_SIZE, &mut buffer)?;
            let beyond_eof = match &backing {
                MemoryBacking::FilePrivate { beyond_eof } => *beyond_eof,
                MemoryBacking::FileShared(p) => p.beyond_eof(),
                MemoryBacking::Anonymous | MemoryBacking::SharedAnonymous => false,
            };
            let frame = match backing {
                MemoryBacking::FileShared(p) => {
                    if permissions.write && !p.writable {
                        return Err(UserError::AccessDenied);
                    }
                    UserFrame::Shared(p)
                }
                MemoryBacking::Anonymous
                | MemoryBacking::SharedAnonymous
                | MemoryBacking::FilePrivate { .. } => {
                    let frame = self.allocate_user_frame()?;
                    // SAFETY: new unique full aligned initialized RAM page,
                    // separate kernel buffer; inactive-root contract holds.
                    unsafe {
                        phys::copy_to_identity(self.store.ram, frame.address(), &buffer);
                    }
                    if matches!(backing, MemoryBacking::SharedAnonymous) {
                        UserFrame::SharedAnon(
                            Rc::try_new(frame).map_err(|_| UserError::OutOfMemory)?,
                        )
                    } else {
                        UserFrame::Private(frame)
                    }
                }
            };
            fresh.push(UserPage {
                address: a,
                frame,
                permissions,
                beyond_eof,
            });
        }
        let (mut tables, mut store) = self.shadow_tables()?;
        for a in (address..end).step_by(PAGE_SIZE) {
            if self.owned_page(a).is_some_and(UserPage::visible) {
                tables
                    .unmap(&mut store, VirtAddr(a))
                    .map_err(UserError::Page)?;
            }
        }
        for page in &fresh {
            if page.visible() {
                tables
                    .map(
                        &mut store,
                        VirtAddr(page.address),
                        page.frame.address(),
                        PAGE_SIZE,
                        page.permissions,
                    )
                    .map_err(UserError::Page)?;
            }
        }
        self.tables = tables;
        let old_store = core::mem::replace(&mut self.store, store);
        self.pages
            .retain(|p| p.address < address || p.address >= end);
        if let Some(h) = self.heap.as_mut() {
            h.pages.retain(|p| p.address < address || p.address >= end);
        }
        for page in fresh {
            if self.heap.as_ref().is_some_and(|h| {
                page.address >= h.start && page.address < page_ceil(h.break_address)
            }) {
                self.heap.as_mut().expect("heap range").pages.push(page);
            } else {
                self.pages.push(page);
            }
        }
        if let Some(h) = self.heap.as_mut() {
            h.pages.sort_unstable_by_key(|p| p.address);
        }
        drop(old_store);
        self.record_resident_peak();
        Ok(())
    }

    /// # Safety
    /// Same inactive-root/TLB/sole-hart contract as map_region. Holes are
    /// harmless; only owned user frames are removed, never kernel leaves.
    pub unsafe fn unmap_region(&mut self, address: usize, length: usize) -> Result<(), UserError> {
        let end = Self::vm_range(address, length)?;
        self.check_restorer_overlap(address, end)?;
        for p in self
            .pages
            .iter()
            .chain(self.heap.iter().flat_map(|h| h.pages.iter()))
            .filter(|p| p.address >= address && p.address < end)
        {
            self.verify_owned_page(p)?;
        }
        if !self
            .pages
            .iter()
            .chain(self.heap.iter().flat_map(|h| h.pages.iter()))
            .any(|p| p.address >= address && p.address < end)
        {
            return Ok(());
        }
        let (mut tables, mut store) = self.shadow_tables()?;
        for p in self
            .pages
            .iter()
            .chain(self.heap.iter().flat_map(|h| h.pages.iter()))
            .filter(|p| p.address >= address && p.address < end)
        {
            if p.visible() {
                tables
                    .unmap(&mut store, VirtAddr(p.address))
                    .map_err(UserError::Page)?;
            }
        }
        self.tables = tables;
        let old_store = core::mem::replace(&mut self.store, store);
        self.pages
            .retain(|p| p.address < address || p.address >= end);
        if let Some(h) = self.heap.as_mut() {
            h.pages.retain(|p| p.address < address || p.address >= end);
        }
        drop(old_store);
        Ok(())
    }

    /// # Safety
    /// Same inactive-root/TLB contract as map_region. Requires every page of
    /// the range to be owned, including no-access/file-EOF reservations. A
    /// hole refuses the whole operation before any protection changes.
    pub unsafe fn protect_region(
        &mut self,
        address: usize,
        length: usize,
        mut permissions: Permissions,
    ) -> Result<(), UserError> {
        if length == 0 {
            if address % PAGE_SIZE != 0 {
                return Err(UserError::OutOfRange);
            }
            return Ok(());
        }
        let end = Self::vm_range(address, length)?;
        self.check_restorer_overlap(address, end)?;
        if (end - address) / PAGE_SIZE > self.data_pages() {
            return Err(UserError::NotMapped);
        }
        if permissions.device {
            return Err(UserError::DeviceMapping);
        }
        permissions.user = true;
        if permissions.write {
            permissions.read = true;
        }
        for a in (address..end).step_by(PAGE_SIZE) {
            let page = self.owned_page(a).ok_or(UserError::NotMapped)?;
            self.verify_owned_page(page)?;
            if permissions.write && !page.frame.may_write() {
                return Err(UserError::AccessDenied);
            }
        }
        let (mut tables, mut store) = self.shadow_tables()?;
        for a in (address..end).step_by(PAGE_SIZE) {
            let page = self.owned_page(a).expect("validated protection page");
            if page.visible() {
                tables
                    .unmap(&mut store, VirtAddr(a))
                    .map_err(UserError::Page)?;
            }
            if !page.beyond_eof && (permissions.read || permissions.write || permissions.execute) {
                tables
                    .map(
                        &mut store,
                        VirtAddr(a),
                        page.frame.address(),
                        PAGE_SIZE,
                        permissions,
                    )
                    .map_err(UserError::Page)?;
            }
        }
        self.tables = tables;
        let old_store = core::mem::replace(&mut self.store, store);
        for p in self
            .pages
            .iter_mut()
            .chain(self.heap.iter_mut().flat_map(|h| h.pages.iter_mut()))
            .filter(|p| p.address >= address && p.address < end)
        {
            p.permissions = permissions;
        }
        drop(old_store);
        Ok(())
    }

    pub fn file_eof_fault(&self, address: usize) -> bool {
        self.owned_page(address & !(PAGE_SIZE - 1))
            .is_some_and(|p| {
                p.beyond_eof && (p.permissions.read || p.permissions.write || p.permissions.execute)
            })
    }
    #[cfg(feature = "user-probe")]
    pub fn probe_vm_table_budget(&mut self, budget: usize) {
        self.vm_table_budget = Some(budget);
    }
}

#[cfg(all(test, not(target_arch = "loongarch64")))]
mod tests {
    use super::*;
    use crate::boot::{Region, Regions};
    use crate::mm::FrameAllocator;
    use alloc::vec;

    #[repr(C, align(4096))]
    #[derive(Clone, Copy)]
    struct AlignedPage([u8; PAGE_SIZE]);

    fn with_test_arena(
        page_count: usize,
        bitmap: &mut [u64],
        f: impl FnOnce(&FramePool<'_>, &IdentityRam, &PageTables, &OwnedTableStore<'_, '_>),
    ) {
        let backing = vec![AlignedPage([0; PAGE_SIZE]); page_count];
        let start = backing.as_ptr() as usize;
        let end = start + page_count * PAGE_SIZE;
        let mut regions = Regions::default();
        regions.push(Region { start, end }).unwrap();
        let allocator = FrameAllocator::new(regions, bitmap).unwrap();
        let pool = FramePool::new(allocator);
        // SAFETY: `backing` is page-aligned host RAM with `DIRECT_MAP_BASE == 0`
        // that outlives the callback and all `UserAddressSpace` instances.
        let ram = unsafe { IdentityRam::new() };
        let mut kstore = OwnedTableStore::new(&pool, &ram);
        let mut ktables = PageTables::new(Format::Sv39, &mut kstore).unwrap();
        ktables
            .map(
                &mut kstore,
                VirtAddr(0xffff_ffc0_8000_0000),
                PhysAddr(0x8020_0000),
                PAGE_SIZE,
                Permissions::RW,
            )
            .unwrap();
        f(&pool, &ram, &ktables, &kstore);
        drop(ktables);
        drop(kstore);
        assert_eq!(pool.free_frames(), page_count);
    }

    #[test]
    fn shared_anonymous_shares_across_fork_and_reclaims_on_last_drop() {
        let mut bitmap = [0u64; 2];
        with_test_arena(96, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut parent = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                parent.share_kernel_half(ktables, kstore).unwrap();
                // SAFETY: host test operates offline with no active hardware tables.
                unsafe {
                    parent
                        .map_region(MMAP_BASE, 2 * PAGE_SIZE, Permissions::RW, false, |_, _| {
                            Ok(MemoryBacking::SharedAnonymous)
                        })
                        .unwrap();
                }
                let paddr0 = parent.mapping_at(MMAP_BASE).unwrap().physical;
                let paddr1 = parent.mapping_at(MMAP_BASE + PAGE_SIZE).unwrap().physical;
                let mut buf = [0u8; 6];
                parent.copy_from_user(MMAP_BASE, &mut buf).unwrap();
                assert_eq!(buf, [0; 6]);
                parent.copy_to_user(MMAP_BASE, b"parent").unwrap();

                let mut child = parent.fork_copy(ktables, kstore).unwrap();
                assert_eq!(child.mapping_at(MMAP_BASE).unwrap().physical, paddr0);
                assert_eq!(
                    child.mapping_at(MMAP_BASE + PAGE_SIZE).unwrap().physical,
                    paddr1
                );
                child.copy_from_user(MMAP_BASE, &mut buf).unwrap();
                assert_eq!(&buf, b"parent");
                child.copy_to_user(MMAP_BASE, b"child!").unwrap();
                parent.copy_from_user(MMAP_BASE, &mut buf).unwrap();
                assert_eq!(&buf, b"child!");

                // SAFETY: offline test space, no hardware TLB active.
                unsafe {
                    child.unmap_region(MMAP_BASE, PAGE_SIZE).unwrap();
                }
                assert_eq!(parent.mapping_at(MMAP_BASE).unwrap().physical, paddr0);
                parent.copy_from_user(MMAP_BASE, &mut buf).unwrap();
                assert_eq!(&buf, b"child!");

                drop(child);
                assert!(pool.free_frames() < baseline);
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn shared_anonymous_protections_and_allocation_rollback() {
        let mut bitmap = [0u64; 1];
        with_test_arena(24, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut parent = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                parent.share_kernel_half(ktables, kstore).unwrap();
                let no_access = Permissions {
                    read: false,
                    write: false,
                    execute: false,
                    user: true,
                    device: false,
                };
                // SAFETY: host test operates offline with no active hardware tables.
                unsafe {
                    parent
                        .map_region(MMAP_BASE, PAGE_SIZE, no_access, false, |_, _| {
                            Ok(MemoryBacking::SharedAnonymous)
                        })
                        .unwrap();
                }
                assert_eq!(
                    parent.check_readable(MMAP_BASE, 4),
                    Err(UserError::NotMapped)
                );
                // SAFETY: host test operates offline.
                unsafe {
                    parent
                        .protect_region(MMAP_BASE, PAGE_SIZE, Permissions::RW)
                        .unwrap();
                }
                parent.copy_to_user(MMAP_BASE, b"ok").unwrap();
                assert_eq!(parent.sync_mapped_range(MMAP_BASE, PAGE_SIZE), Ok(()));

                let mut child = parent.fork_copy(ktables, kstore).unwrap();
                // SAFETY: host test operates offline.
                unsafe {
                    child
                        .protect_region(MMAP_BASE, PAGE_SIZE, Permissions::READ)
                        .unwrap();
                }
                assert_eq!(
                    child.copy_to_user(MMAP_BASE, b"no"),
                    Err(UserError::NotWritable)
                );
                parent.copy_to_user(MMAP_BASE, b"hi").unwrap();
                let mut got = [0u8; 2];
                child.copy_from_user(MMAP_BASE, &mut got).unwrap();
                assert_eq!(&got, b"hi");
                drop(child);

                // Force allocation exhaustion partway through a multi-page shared map:
                // remaining frames are below 32 pages, so NoFrames must roll back.
                let frames_before = pool.free_frames();
                let too_many = (frames_before + 4) * PAGE_SIZE;
                assert_eq!(
                    // SAFETY: host test operates offline.
                    unsafe {
                        parent.map_region(
                            MMAP_BASE + PAGE_SIZE,
                            too_many,
                            Permissions::RW,
                            false,
                            |_, _| Ok(MemoryBacking::SharedAnonymous),
                        )
                    },
                    Err(UserError::NoFrames)
                );
                assert_eq!(pool.free_frames(), frames_before);
                assert_eq!(parent.mapping_at(MMAP_BASE + PAGE_SIZE), None);
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }
}
