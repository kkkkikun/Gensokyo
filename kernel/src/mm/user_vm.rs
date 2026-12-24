//! Inactive-space VM transactions. Private frames own their storage; shared
//! anonymous pages share reference-counted pool frames across fork; shared file
//! pages retain canonical inode leases. All use the same atomic table swap; page
//! tables are copied into a private candidate, mutated, then swapped only
//! after every fallible step succeeded. This favors rollback clarity over
//! fine-grained page-table journals at the current bounded scale.

use super::*;

pub const MMAP_BASE: usize = 0x3000_0000;
const MMAP_END: usize = STACK_GROW_LOW;
pub const MAX_MAP_BYTES: usize = 128 * 1024 * 1024;
pub(super) const MAX_VM_PAGES: usize = 65536;

pub enum MemoryBacking {
    Anonymous,
    SharedAnonymous,
    FileShared(crate::fs::ramfs::SharedFilePage),
    FilePrivate { beyond_eof: bool },
}

impl UserPage<'_, '_> {
    pub(super) fn visible(&self) -> bool {
        !self.beyond_eof
            && !matches!(self.frame, UserFrame::Reserved)
            && (self.permissions.read || self.permissions.write || self.permissions.execute)
    }

    /// Hardware PTE permissions for this page: `Cow` frames always keep the
    /// hardware write bit cleared until a write fault or kernel copy-to-user
    /// promotes the page back to `UserFrame::Private`.
    pub(super) fn effective_pte_permissions(&self) -> Permissions {
        if matches!(self.frame, UserFrame::Cow(_)) {
            Permissions {
                write: false,
                ..self.permissions
            }
        } else {
            self.permissions
        }
    }
}

impl<'pool, 'storage> UserAddressSpace<'pool, 'storage> {
    /// Virtual, resident, and private writable memory totals in KiB.
    pub fn memory_stats_kib(&self) -> (u64, u64, u64) {
        let mut virt = 0u64;
        let mut rss = 0u64;
        let mut dirty = 0u64;
        for page in self
            .pages
            .iter()
            .chain(self.heap.iter().flat_map(|h| h.pages.iter()))
        {
            virt += 4;
            if page.visible() {
                rss += 4;
                if page.permissions.write
                    && matches!(page.frame, UserFrame::Private(_) | UserFrame::Cow(_))
                {
                    dirty += 4;
                }
            }
        }
        (virt, rss, dirty)
    }
    /// Install one private RX page at a free VA. VM replacement and
    /// protection operations leave this mapping intact until exec or drop.
    /// Returns `(address, newly_installed)` so callers can flush translations
    /// and synchronize instruction fetch when a new mapping was created.
    ///
    /// # Safety
    /// Sole hart with interrupts disabled. When `newly_installed` is true,
    /// the caller must flush translations if this space's root is active and
    /// synchronize instruction fetch before user reentry.
    pub unsafe fn install_signal_restorer(
        &mut self,
        code: &[u8; 8],
    ) -> Result<(usize, bool), UserError> {
        if let Some(address) = self.signal_restorer {
            return Ok((address, false));
        }
        let address = self.find_mapping(0, PAGE_SIZE)?;
        let frame = self.map_user_page(address, Permissions::RX)?;
        // SAFETY: this is a newly allocated private RAM frame. The copy
        // initializes only its first eight bytes before any user fetch.
        unsafe { phys::copy_to_identity(self.store.ram, frame, code) };
        self.signal_restorer = Some(address);
        Ok((address, true))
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

    /// Apply Linux `madvise(2)` semantics on a page-aligned mapped range at
    /// the inactive root. When `dontneed` is true (`MADV_DONTNEED`), zero
    /// private anonymous pages (excluding `signal_restorer`); always validate
    /// alignment and full range mapping before mutating any page.
    pub fn madvise_range(
        &mut self,
        address: usize,
        length: usize,
        dontneed: bool,
    ) -> Result<(), UserError> {
        self.madvise_range_ex(address, length, dontneed, false)
    }

    pub fn madvise_free_range(&mut self, address: usize, length: usize) -> Result<(), UserError> {
        self.madvise_range_ex(address, length, false, true)
    }

    pub fn locked_pages(&self) -> usize {
        let a = self.pages.iter().filter(|p| p.locked).count();
        let b = self
            .heap
            .as_ref()
            .map_or(0, |h| h.pages.iter().filter(|p| p.locked).count());
        a + b
    }

    /// Return `Some(true)` if `va` is resident (or mlocked), `Some(false)` if
    /// mapped as demand-zero (`Reserved`) and not locked, or `None` if unmapped.
    pub fn mincore_page(&self, va: usize) -> Option<bool> {
        let page_va = va & !(PAGE_SIZE - 1);
        if let Ok(idx) = self.pages.binary_search_by_key(&page_va, |p| p.address) {
            let p = &self.pages[idx];
            return Some(p.locked || !matches!(p.frame, UserFrame::Reserved));
        }
        if let Some(h) = self.heap.as_ref() {
            if let Ok(idx) = h.pages.binary_search_by_key(&page_va, |p| p.address) {
                let p = &h.pages[idx];
                return Some(p.locked || !matches!(p.frame, UserFrame::Reserved));
            }
        }
        None
    }

    pub fn mlock_range(
        &mut self,
        addr: usize,
        len: usize,
        onfault: bool,
        rlimit_memlock: u64,
        is_root: bool,
    ) -> Result<(), i64> {
        if len == 0 {
            return Ok(());
        }
        let start = addr & !(PAGE_SIZE - 1);
        let raw_end = addr.checked_add(len).ok_or(-12i64)?;
        let end = raw_end.checked_add(PAGE_SIZE - 1).ok_or(-12i64)? & !(PAGE_SIZE - 1);
        if end <= start {
            return Err(-12);
        }
        validate_user_range(start, end - start).map_err(|_| -12i64)?;
        let count = (end - start) / PAGE_SIZE;
        let lo = self.pages.partition_point(|p| p.address < start);
        let hi = self.pages.partition_point(|p| p.address < end);
        let (hlo, hhi) = self.heap.as_ref().map_or((0, 0), |h| {
            (
                h.pages.partition_point(|p| p.address < start),
                h.pages.partition_point(|p| p.address < end),
            )
        });
        if (hi - lo) + (hhi - hlo) != count {
            return Err(-12);
        }
        let will_lock = |p: &UserPage<'_, '_>| -> bool {
            !p.locked && (!onfault || !matches!(p.frame, UserFrame::Reserved))
        };
        let newly_locked = self.pages[lo..hi].iter().filter(|p| will_lock(p)).count()
            + self.heap.as_ref().map_or(0, |h| {
                h.pages[hlo..hhi].iter().filter(|p| will_lock(p)).count()
            });
        if !is_root {
            if rlimit_memlock == 0 {
                return Err(-1);
            }
            let total_bytes = (self.locked_pages() + newly_locked) as u64 * PAGE_SIZE as u64;
            if total_bytes > rlimit_memlock {
                return Err(-12);
            }
        }
        let apply = |p: &mut UserPage<'_, '_>| {
            if onfault {
                if !matches!(p.frame, UserFrame::Reserved) {
                    p.locked = true;
                    p.lock_onfault = false;
                } else {
                    p.lock_onfault = true;
                }
            } else {
                p.locked = true;
                p.lock_onfault = false;
            }
        };
        for p in &mut self.pages[lo..hi] {
            apply(p);
        }
        if let Some(h) = self.heap.as_mut() {
            for p in &mut h.pages[hlo..hhi] {
                apply(p);
            }
        }
        Ok(())
    }

    pub fn munlock_range(&mut self, addr: usize, len: usize) -> Result<(), i64> {
        if len == 0 {
            return Ok(());
        }
        let start = addr & !(PAGE_SIZE - 1);
        let raw_end = addr.checked_add(len).ok_or(-12i64)?;
        let end = raw_end.checked_add(PAGE_SIZE - 1).ok_or(-12i64)? & !(PAGE_SIZE - 1);
        if end <= start {
            return Err(-12);
        }
        validate_user_range(start, end - start).map_err(|_| -12i64)?;
        let count = (end - start) / PAGE_SIZE;
        let lo = self.pages.partition_point(|p| p.address < start);
        let hi = self.pages.partition_point(|p| p.address < end);
        let (hlo, hhi) = self.heap.as_ref().map_or((0, 0), |h| {
            (
                h.pages.partition_point(|p| p.address < start),
                h.pages.partition_point(|p| p.address < end),
            )
        });
        if (hi - lo) + (hhi - hlo) != count {
            return Err(-12);
        }
        for p in &mut self.pages[lo..hi] {
            p.locked = false;
            p.lock_onfault = false;
        }
        if let Some(h) = self.heap.as_mut() {
            for p in &mut h.pages[hlo..hhi] {
                p.locked = false;
                p.lock_onfault = false;
            }
        }
        Ok(())
    }

    pub fn mlockall(&mut self, flags: i32, rlimit_memlock: u64, is_root: bool) -> Result<(), i64> {
        const MCL_CURRENT: i32 = 1;
        const MCL_FUTURE: i32 = 2;
        const MCL_ONFAULT: i32 = 4;
        if flags == 0 || (flags & !7) != 0 || (flags & MCL_ONFAULT != 0 && flags & 3 == 0) {
            return Err(-22);
        }
        let onfault = flags & MCL_ONFAULT != 0;
        if flags & MCL_CURRENT != 0 {
            let will_lock = |p: &UserPage<'_, '_>| -> bool {
                !p.locked && (!onfault || !matches!(p.frame, UserFrame::Reserved))
            };
            let newly_locked = self.pages.iter().filter(|p| will_lock(p)).count()
                + self
                    .heap
                    .as_ref()
                    .map_or(0, |h| h.pages.iter().filter(|p| will_lock(p)).count());
            if !is_root {
                let total_bytes = (self.locked_pages() + newly_locked) as u64 * PAGE_SIZE as u64;
                if total_bytes > rlimit_memlock {
                    return Err(-12);
                }
            }
            for p in &mut self.pages {
                if onfault {
                    if !matches!(p.frame, UserFrame::Reserved) {
                        p.locked = true;
                        p.lock_onfault = false;
                    } else {
                        p.lock_onfault = true;
                    }
                } else {
                    p.locked = true;
                    p.lock_onfault = false;
                }
            }
            if let Some(h) = self.heap.as_mut() {
                for p in &mut h.pages {
                    if onfault {
                        if !matches!(p.frame, UserFrame::Reserved) {
                            p.locked = true;
                            p.lock_onfault = false;
                        } else {
                            p.lock_onfault = true;
                        }
                    } else {
                        p.locked = true;
                        p.lock_onfault = false;
                    }
                }
            }
        }
        if flags & MCL_FUTURE != 0 {
            self.mlock_future = true;
            self.mlock_future_onfault = onfault;
        }
        Ok(())
    }

    pub fn munlockall(&mut self) {
        self.mlock_future = false;
        self.mlock_future_onfault = false;
        for p in &mut self.pages {
            p.locked = false;
            p.lock_onfault = false;
        }
        if let Some(h) = self.heap.as_mut() {
            for p in &mut h.pages {
                p.locked = false;
                p.lock_onfault = false;
            }
        }
    }

    fn madvise_range_ex(
        &mut self,
        address: usize,
        length: usize,
        dontneed: bool,
        free_advice: bool,
    ) -> Result<(), UserError> {
        if !address.is_multiple_of(PAGE_SIZE) {
            return Err(UserError::OutOfRange);
        }
        if length == 0 {
            return Ok(());
        }
        let rounded = length
            .checked_add(PAGE_SIZE - 1)
            .ok_or(UserError::OutOfRange)?
            & !(PAGE_SIZE - 1);
        validate_user_range(address, rounded).map_err(|_| UserError::NotMapped)?;
        let end = address + rounded;
        let count = rounded / PAGE_SIZE;
        let lo = self.pages.partition_point(|p| p.address < address);
        let hi = self.pages.partition_point(|p| p.address < end);
        let (hlo, hhi) = self.heap.as_ref().map_or((0, 0), |h| {
            (
                h.pages.partition_point(|p| p.address < address),
                h.pages.partition_point(|p| p.address < end),
            )
        });
        if (hi - lo) + (hhi - hlo) != count {
            return Err(UserError::NotMapped);
        }
        if free_advice {
            // Linux madvise(MADV_FREE) requires private anonymous pages.
            let invalid = self.pages[lo..hi].iter().any(|p| {
                !p.anonymous || matches!(p.frame, UserFrame::Shared(_) | UserFrame::SharedAnon(_))
            }) || self.heap.as_ref().is_some_and(|h| {
                h.pages[hlo..hhi].iter().any(|p| {
                    !p.anonymous
                        || matches!(p.frame, UserFrame::Shared(_) | UserFrame::SharedAnon(_))
                })
            });
            if invalid {
                return Err(UserError::OutOfRange);
            }
            return Ok(());
        }
        if dontneed {
            // Linux madvise(MADV_DONTNEED) fails with EINVAL on mlock'd pages.
            if self.pages[lo..hi].iter().any(|p| p.locked)
                || self
                    .heap
                    .as_ref()
                    .is_some_and(|h| h.pages[hlo..hhi].iter().any(|p| p.locked))
            {
                return Err(UserError::OutOfRange);
            }
            let eager = self.eager_anonymous();
            if !eager {
                const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
                let mut l0_base = usize::MAX;
                let mut l0_table = PhysAddr(0);
                let mut unmap_lo = usize::MAX;
                let mut unmap_hi = 0usize;
                let mut unmapped_any = false;
                let pool = self.store.pool;
                let mut free_batch = [crate::mm::FrameRange {
                    start: PhysAddr(0),
                    count: 0,
                }; 64];
                let mut free_len = 0usize;
                let use_shadow = self.use_shadow_tables();
                let signal_restorer = self.signal_restorer;
                let mut clear_slice =
                    |pages: &mut [UserPage<'pool, 'storage>]| -> Result<(), UserError> {
                        for p in pages {
                            if signal_restorer == Some(p.address) || !p.anonymous || p.beyond_eof {
                                continue;
                            }
                            if !matches!(p.frame, UserFrame::Reserved) {
                                if p.mapped {
                                    let va = p.address;
                                    if !use_shadow {
                                        let base = va & L0_MASK;
                                        let slot = (va >> 12) & 511;
                                        if base == l0_base {
                                            // SAFETY: `l0_table` ownership was verified when cached
                                            // and `slot < 512` on the inactive sole-hart user root.
                                            unsafe {
                                                self.store.clear_slot_verified(l0_table, slot)
                                            };
                                        } else if let Ok((table, _)) =
                                            self.tables.find_l0_table(&self.store, VirtAddr(va))
                                        {
                                            self.store
                                                .verify_owned_table(table)
                                                .map_err(UserError::Page)?;
                                            l0_base = base;
                                            l0_table = table;
                                            // SAFETY: `l0_table` ownership was just verified and
                                            // `slot < 512` on the inactive sole-hart user root.
                                            unsafe {
                                                self.store.clear_slot_verified(l0_table, slot)
                                            };
                                        } else {
                                            self.tables
                                                .unmap(&mut self.store, VirtAddr(va))
                                                .map_err(UserError::Page)?;
                                        }
                                    } else {
                                        self.tables
                                            .unmap(&mut self.store, VirtAddr(va))
                                            .map_err(UserError::Page)?;
                                    }
                                    p.mapped = false;
                                    unmapped_any = true;
                                    if va < unmap_lo {
                                        unmap_lo = va;
                                    }
                                    if va > unmap_hi {
                                        unmap_hi = va;
                                    }
                                }
                                let old = core::mem::replace(&mut p.frame, UserFrame::Reserved);
                                if let UserFrame::Private(owned) = old {
                                    free_batch[free_len] = owned.into_raw_range();
                                    free_len += 1;
                                    if free_len == free_batch.len() {
                                        // SAFETY: PTEs for these frames were cleared above;
                                        // every range came from `self.store.pool`.
                                        unsafe { pool.deallocate_ranges(&free_batch[..free_len]) };
                                        free_len = 0;
                                    }
                                }
                            }
                        }
                        Ok(())
                    };
                let res_pages = clear_slice(&mut self.pages[lo..hi]);
                let res_heap = if res_pages.is_ok() {
                    if let Some(h) = self.heap.as_mut() {
                        clear_slice(&mut h.pages[hlo..hhi])
                    } else {
                        Ok(())
                    }
                } else {
                    Ok(())
                };
                if free_len != 0 {
                    // SAFETY: PTEs for these frames were cleared above;
                    // every range came from `self.store.pool`.
                    unsafe { pool.deallocate_ranges(&free_batch[..free_len]) };
                }
                if unmapped_any {
                    #[cfg(any(target_arch = "loongarch64", target_arch = "riscv64"))]
                    {
                        self.clear_tlb_cache();
                        self.record_va_flush(unmap_lo, unmap_hi);
                    }
                    #[cfg(not(any(target_arch = "loongarch64", target_arch = "riscv64")))]
                    {
                        let _ = (unmap_lo, unmap_hi);
                        self.mark_tlb_dirty();
                    }
                }
                res_pages?;
                res_heap?;
                return Ok(());
            }
            for va in (address..end).step_by(PAGE_SIZE) {
                if self.signal_restorer == Some(va) {
                    continue;
                }
                let page = if let Ok(idx) = self.pages.binary_search_by_key(&va, |p| p.address) {
                    Some(&mut self.pages[idx])
                } else if let Some(heap) = self.heap.as_mut() {
                    heap.pages
                        .binary_search_by_key(&va, |p| p.address)
                        .ok()
                        .map(|idx| &mut heap.pages[idx])
                } else {
                    None
                };
                let Some(page) = page else {
                    continue;
                };
                if !page.anonymous || page.beyond_eof {
                    continue;
                }
                if let UserFrame::Private(frame) = &page.frame {
                    // SAFETY: caller runs on the sole hart with the user root
                    // inactive and no live user references; `frame` owns a
                    // full aligned identity-mapped RAM page.
                    unsafe {
                        phys::zero_identity(self.store.ram, frame.address(), PAGE_SIZE);
                    }
                } else if let UserFrame::Cow(rc) = &page.frame {
                    if Rc::strong_count(rc) == 1 {
                        // SAFETY: unique owner on the sole hart with user root inactive.
                        unsafe {
                            phys::zero_identity(self.store.ram, rc.address(), PAGE_SIZE);
                        }
                    } else {
                        let was_mapped = page.mapped;
                        let perms = page.permissions;
                        let owned = self.allocate_user_frame()?;
                        let dst = owned.address();
                        if was_mapped {
                            self.tables
                                .remap_page(&mut self.store, VirtAddr(va), dst, perms)
                                .map_err(UserError::Page)?;
                            self.mark_tlb_dirty();
                        }
                        let page =
                            if let Ok(idx) = self.pages.binary_search_by_key(&va, |p| p.address) {
                                &mut self.pages[idx]
                            } else {
                                let h = self.heap.as_mut().expect("heap page");
                                let idx = h
                                    .pages
                                    .binary_search_by_key(&va, |p| p.address)
                                    .expect("validated heap page");
                                &mut h.pages[idx]
                            };
                        page.frame = UserFrame::Private(owned);
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn data_pages(&self) -> usize {
        self.pages.len() + self.heap.as_ref().map_or(0, |h| h.pages.len())
    }
    pub(super) fn owned_page(&self, address: usize) -> Option<&UserPage<'pool, 'storage>> {
        if let Ok(index) = self.pages.binary_search_by_key(&address, |p| p.address) {
            return Some(&self.pages[index]);
        }
        let heap = self.heap.as_ref()?;
        let index = heap
            .pages
            .binary_search_by_key(&address, |p| p.address)
            .ok()?;
        Some(&heap.pages[index])
    }

    pub(super) fn eager_anonymous(&self) -> bool {
        #[cfg(any(test, feature = "user-probe"))]
        {
            true
        }
        #[cfg(not(any(test, feature = "user-probe")))]
        {
            false
        }
    }

    pub(super) fn use_shadow_tables(&self) -> bool {
        #[cfg(feature = "user-probe")]
        {
            self.vm_table_budget.is_some()
        }
        #[cfg(not(feature = "user-probe"))]
        {
            false
        }
    }
    pub(super) fn verify_owned_page(&self, page: &UserPage<'_, '_>) -> Result<(), UserError> {
        if !page.permissions.user || page.permissions.device {
            return Err(UserError::HeapInvariant);
        }
        if matches!(page.frame, UserFrame::Reserved)
            && (!page.anonymous || page.beyond_eof || page.visible())
        {
            return Err(UserError::HeapInvariant);
        }
        #[cfg(any(test, feature = "user-probe"))]
        match self.tables.translate(&self.store, VirtAddr(page.address)) {
            Ok(m)
                if page.mapped
                    && page.visible()
                    && m.size == PAGE_SIZE
                    && page.frame.address() == Some(m.physical)
                    && m.permissions == page.effective_pte_permissions() =>
            {
                Ok(())
            }
            Err(PageError::NotMapped) if !page.mapped => Ok(()),
            _ => Err(UserError::HeapInvariant),
        }
        #[cfg(not(any(test, feature = "user-probe")))]
        Ok(())
    }
    pub(super) fn publish_owned_page(
        &mut self,
        address: usize,
        physical: Option<PhysAddr>,
        permissions: Permissions,
        beyond_eof: bool,
    ) -> Result<(), UserError> {
        if !beyond_eof && (permissions.read || permissions.write || permissions.execute) {
            if let Some(physical) = physical {
                self.tables
                    .map(
                        &mut self.store,
                        VirtAddr(address),
                        physical,
                        PAGE_SIZE,
                        permissions,
                    )
                    .map_err(UserError::Page)?;
            } else if self.eager_anonymous() {
                return Err(UserError::HeapInvariant);
            }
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
    fn page_range_free(&self, address: usize, end: usize) -> bool {
        let lo = self.pages.partition_point(|p| p.address < address);
        if self.pages.get(lo).is_some_and(|p| p.address < end) {
            return false;
        }
        if let Some(h) = &self.heap {
            if address < h.limit && h.start < end {
                return false;
            }
        }
        true
    }
    fn region_free(&self, address: usize, length: usize) -> bool {
        let Ok(end) = Self::vm_range(address, length) else {
            return false;
        };
        if address < USER_VA_START || !self.page_range_free(address, end) {
            return false;
        }
        // Same ownership invariant as next_free_in_window: the mmap window
        // has no unowned leaves. Keep the hardware check for probes and hints
        // crossing either boundary.
        self.owned_mmap_window(address, end)
            || (address..end)
                .step_by(PAGE_SIZE)
                .all(|a| self.mapping_at(a).is_none())
    }
    fn owned_mmap_window(&self, start: usize, end: usize) -> bool {
        !self.eager_anonymous() && start >= MMAP_BASE && end <= MMAP_END
    }
    fn next_free_in_window(
        &self,
        window_low: usize,
        window_high: usize,
        rounded: usize,
        align: usize,
    ) -> Option<usize> {
        let mut cursor = window_low.checked_next_multiple_of(align)?;
        let mut idx = self.pages.partition_point(|p| p.address < cursor);
        while cursor
            .checked_add(rounded)
            .is_some_and(|end| end <= window_high)
        {
            let end = cursor + rounded;
            if let Some(h) = &self.heap {
                if cursor < h.limit && h.start < end {
                    let next = page_ceil(h.limit).checked_next_multiple_of(align)?;
                    if next <= cursor {
                        return None;
                    }
                    cursor = next;
                    while self.pages.get(idx).is_some_and(|p| p.address < cursor) {
                        idx += 1;
                    }
                    continue;
                }
            }
            if let Some(page) = self.pages.get(idx) {
                if page.address < end {
                    cursor = page
                        .address
                        .checked_add(PAGE_SIZE)?
                        .checked_next_multiple_of(align)?;
                    idx += 1;
                    while self.pages.get(idx).is_some_and(|p| p.address < cursor) {
                        idx += 1;
                    }
                    continue;
                }
            }
            // `[MMAP_BASE, MMAP_END)` never contains kernel or unowned mappings
            // once `self.pages` and `self.heap` have been checked, avoiding a
            // 16,384-page hardware page-table walk on 64 MiB glibc arena mmaps.
            let skip_pt_scan = self.owned_mmap_window(cursor, end);
            if !skip_pt_scan {
                if let Some(conflict) = (cursor..end)
                    .step_by(PAGE_SIZE)
                    .find(|&a| self.mapping_at(a).is_some())
                {
                    cursor = conflict
                        .checked_add(PAGE_SIZE)?
                        .checked_next_multiple_of(align)?;
                    while self.pages.get(idx).is_some_and(|p| p.address < cursor) {
                        idx += 1;
                    }
                    continue;
                }
            }
            return Some(cursor);
        }
        None
    }
    pub fn find_mapping(&self, hint: usize, length: usize) -> Result<usize, UserError> {
        if length == 0 || length > MAX_MAP_BYTES {
            return Err(UserError::OutOfRange);
        }
        let hint = hint & !(PAGE_SIZE - 1);
        if hint != 0
            && !(STACK_GROW_LOW..USER_VA_END).contains(&hint)
            && self.region_free(hint, length)
        {
            return Ok(hint);
        }
        let rounded = length
            .checked_add(PAGE_SIZE - 1)
            .ok_or(UserError::Overflow)?
            & !(PAGE_SIZE - 1);
        let cursor = self.mmap_cursor.clamp(MMAP_BASE, MMAP_END);
        let windows = [
            (cursor, MMAP_END),
            (MMAP_BASE, cursor),
            (USER_VA_START, MMAP_BASE),
        ];
        if rounded >= 64 * 1024 * 1024 && rounded.is_power_of_two() {
            let align = 64 * 1024 * 1024;
            for (low, high) in windows {
                if low < high {
                    if let Some(address) = self.next_free_in_window(low, high, rounded, align) {
                        return Ok(address);
                    }
                }
            }
        }
        for (low, high) in windows {
            if low < high {
                if let Some(address) = self.next_free_in_window(low, high, rounded, PAGE_SIZE) {
                    return Ok(address);
                }
            }
        }
        Err(UserError::NoFrames)
    }

    fn commit_fresh_pages(
        &mut self,
        address: usize,
        end: usize,
        fresh: Vec<UserPage<'pool, 'storage>>,
    ) {
        let lo = self.pages.partition_point(|p| p.address < address);
        let hi = self.pages.partition_point(|p| p.address < end);
        let overlaps_heap = self
            .heap
            .as_ref()
            .is_some_and(|h| address < page_ceil(h.break_address) && end > h.start);
        if overlaps_heap {
            self.pages.drain(lo..hi);
            let h = self.heap.as_mut().expect("heap range");
            let hlo = h.pages.partition_point(|p| p.address < address);
            let hhi = h.pages.partition_point(|p| p.address < end);
            h.pages.drain(hlo..hhi);
            let hstart = h.start;
            let hbrk = page_ceil(h.break_address);
            for page in fresh {
                if page.address >= hstart && page.address < hbrk {
                    Self::insert_page_sorted(&mut self.heap.as_mut().expect("heap").pages, page);
                } else {
                    Self::insert_page_sorted(&mut self.pages, page);
                }
            }
        } else if lo == hi {
            let count = fresh.len();
            if count != 0 {
                let old_len = self.pages.len();
                let tail_elems = old_len - lo;
                // SAFETY: caller reserved at least `count` spare slots in `self.pages`.
                // Moving `lo..old_len` up by `count` and moving all `count` initialized
                // `UserPage` values from `fresh` into `lo..lo + count`, then setting
                // `fresh`'s length to 0, transfers ownership without dropping duplicates.
                unsafe {
                    let base = self.pages.as_mut_ptr();
                    if tail_elems != 0 {
                        core::ptr::copy(base.add(lo), base.add(lo + count), tail_elems);
                    }
                    core::ptr::copy_nonoverlapping(fresh.as_ptr(), base.add(lo), count);
                    self.pages.set_len(old_len + count);
                    let mut fresh = fresh;
                    fresh.set_len(0);
                }
            }
        } else {
            self.pages.splice(lo..hi, fresh);
        }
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
        let skip_overlap_scan = !replace
            && !self.eager_anonymous()
            && address >= MMAP_BASE
            && end <= MMAP_END
            && self.page_range_free(address, end);
        if !skip_overlap_scan {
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
        if count >= 1024 {
            self.pages
                .try_reserve_exact(count)
                .map_err(|_| UserError::OutOfMemory)?;
        } else {
            self.pages
                .try_reserve(count)
                .map_err(|_| UserError::OutOfMemory)?;
        }
        if let Some(heap) = self.heap.as_mut() {
            let hi = page_ceil(heap.break_address).min(end);
            let lo = heap.start.max(address);
            if lo < hi {
                heap.pages
                    .try_reserve((hi - lo) / PAGE_SIZE)
                    .map_err(|_| UserError::OutOfMemory)?;
            }
        }
        let no_access = !permissions.read && !permissions.write && !permissions.execute;
        let mut fresh = Vec::new();
        fresh
            .try_reserve_exact(count)
            .map_err(|_| UserError::OutOfMemory)?;
        let mut buffer = [0u8; PAGE_SIZE];
        for (index, a) in (address..end).step_by(PAGE_SIZE).enumerate() {
            let backing = initialize(index * PAGE_SIZE, &mut buffer)?;
            let anonymous = matches!(backing, MemoryBacking::Anonymous);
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
                    self.has_shared_file_pages = true;
                    UserFrame::Shared(p)
                }
                MemoryBacking::Anonymous if no_access || !self.eager_anonymous() => {
                    UserFrame::Reserved
                }
                MemoryBacking::Anonymous | MemoryBacking::SharedAnonymous => {
                    let frame = self.allocate_user_frame()?;
                    if matches!(backing, MemoryBacking::SharedAnonymous) {
                        UserFrame::SharedAnon(
                            Rc::try_new(frame).map_err(|_| UserError::OutOfMemory)?,
                        )
                    } else {
                        UserFrame::Private(frame)
                    }
                }
                MemoryBacking::FilePrivate { .. } => {
                    let frame = self.allocate_user_frame_uninit()?;
                    // SAFETY: new unique full aligned initialized RAM page,
                    // separate kernel buffer; inactive-root contract holds.
                    unsafe {
                        phys::copy_to_identity(self.store.ram, frame.address(), &buffer);
                    }
                    buffer.fill(0);
                    UserFrame::Private(frame)
                }
            };
            let is_res = !matches!(frame, UserFrame::Reserved);
            fresh.push(UserPage {
                address: a,
                frame,
                permissions,
                beyond_eof,
                anonymous,
                mapped: false,
                locked: self.mlock_future && (!self.mlock_future_onfault || is_res),
                lock_onfault: self.mlock_future && self.mlock_future_onfault && !is_res,
            });
        }
        self.commit_mapped_pages(address, end, replace, old_count, fresh)
    }

    /// Fast path for `MAP_SHARED` RAMFS file mappings (`lmbench lat_mmap`,
    /// `bw_mmap_rd`): skips the 4 KiB stack zero-buffer and per-page closure
    /// overhead of `map_region`, then commits PTEs via L0-table cursor.
    ///
    /// # Safety
    /// Same inactive-root / sole-hart / flushed-TLB contract as `map_region`.
    pub unsafe fn map_shared_file_pages(
        &mut self,
        address: usize,
        length: usize,
        mut permissions: Permissions,
        replace: bool,
        pages: Vec<crate::fs::ramfs::SharedFilePage>,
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
        }
        let count = (end - address) / PAGE_SIZE;
        if pages.len() != count {
            return Err(UserError::OutOfRange);
        }
        let mut old_count = 0;
        let skip_overlap_scan = !replace
            && !self.eager_anonymous()
            && address >= MMAP_BASE
            && end <= MMAP_END
            && self.page_range_free(address, end);
        if !skip_overlap_scan {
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
        }
        if self
            .data_pages()
            .checked_sub(old_count)
            .and_then(|n| n.checked_add(count))
            .is_none_or(|n| n > MAX_VM_PAGES)
        {
            return Err(UserError::OutOfMemory);
        }
        if count >= 1024 {
            self.pages
                .try_reserve_exact(count)
                .map_err(|_| UserError::OutOfMemory)?;
        } else {
            self.pages
                .try_reserve(count)
                .map_err(|_| UserError::OutOfMemory)?;
        }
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
        for (index, p) in pages.into_iter().enumerate() {
            if permissions.write && !p.writable {
                return Err(UserError::AccessDenied);
            }
            let beyond_eof = p.beyond_eof();
            self.has_shared_file_pages = true;
            fresh.push(UserPage {
                address: address + index * PAGE_SIZE,
                frame: UserFrame::Shared(p),
                permissions,
                beyond_eof,
                anonymous: false,
                mapped: false,
                locked: self.mlock_future,
                lock_onfault: false,
            });
        }
        self.commit_mapped_pages(address, end, replace, old_count, fresh)
    }

    /// Fast path for `MAP_PRIVATE` (and read-only lower) file mappings: reads
    /// file bytes directly into freshly allocated user frames without a 4 KiB
    /// stack bounce buffer or redundant zero-fill, then commits PTEs via L0 cursor.
    ///
    /// # Safety
    /// Same inactive-root / sole-hart / flushed-TLB contract as `map_region`.
    /// `read_at` must touch only the provided destination slice and backing
    /// storage, never user virtual addresses or this `UserAddressSpace`.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn map_file_private_direct(
        &mut self,
        address: usize,
        length: usize,
        mut permissions: Permissions,
        replace: bool,
        file_offset: u64,
        file_size: u64,
        mut read_at: impl FnMut(u64, &mut [u8]) -> Result<(), UserError>,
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
        }
        let mut old_count = 0;
        let skip_overlap_scan = !replace
            && !self.eager_anonymous()
            && address >= MMAP_BASE
            && end <= MMAP_END
            && self.page_range_free(address, end);
        if !skip_overlap_scan {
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
        if count >= 1024 {
            self.pages
                .try_reserve_exact(count)
                .map_err(|_| UserError::OutOfMemory)?;
        } else {
            self.pages
                .try_reserve(count)
                .map_err(|_| UserError::OutOfMemory)?;
        }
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
        for index in 0..count {
            let page_va = address + index * PAGE_SIZE;
            let position = file_offset
                .checked_add((index * PAGE_SIZE) as u64)
                .ok_or(UserError::Overflow)?;
            let beyond_eof = position >= file_size;
            let frame = if beyond_eof {
                self.allocate_user_frame()?
            } else {
                let frame = self.allocate_user_frame_uninit()?;
                let read_len = (file_size - position).min(PAGE_SIZE as u64) as usize;
                // SAFETY: `frame` is a newly allocated exclusive aligned RAM
                // page with no active user mapping or aliases; `read_at` fills
                // `[..read_len]` and we zero `[read_len..PAGE_SIZE]`.
                unsafe {
                    phys::with_identity_slice_mut(
                        self.store.ram,
                        frame.address(),
                        PAGE_SIZE,
                        |page_slice| -> Result<(), UserError> {
                            read_at(position, &mut page_slice[..read_len])?;
                            if read_len < PAGE_SIZE {
                                phys::fast_zero_bytes(
                                    page_slice.as_mut_ptr().add(read_len),
                                    PAGE_SIZE - read_len,
                                );
                            }
                            Ok(())
                        },
                    )?;
                }
                frame
            };
            fresh.push(UserPage {
                address: page_va,
                frame: UserFrame::Private(frame),
                permissions,
                beyond_eof,
                anonymous: false,
                mapped: false,
                locked: self.mlock_future,
                lock_onfault: false,
            });
        }
        self.commit_mapped_pages(address, end, replace, old_count, fresh)
    }

    /// Fast path for lazy `MAP_PRIVATE | MAP_ANONYMOUS` mappings: avoids the
    /// 4 KiB stack zero-buffer, temporary `Vec` allocation, and page-table
    /// visibility scan when inserting `Reserved` pages into an empty mmap hole.
    ///
    /// # Safety
    /// Same inactive-root/TLB/sole-hart contract as `map_region`.
    pub unsafe fn map_anonymous_private(
        &mut self,
        address: usize,
        length: usize,
        mut permissions: Permissions,
        replace: bool,
    ) -> Result<(), UserError> {
        if self.eager_anonymous() || replace {
            // SAFETY: caller upholds the inactive-root/TLB/sole-hart contract.
            return unsafe {
                self.map_region(address, length, permissions, replace, |_, _| {
                    Ok(MemoryBacking::Anonymous)
                })
            };
        }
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
        }
        if address < MMAP_BASE || end > MMAP_END || !self.page_range_free(address, end) {
            // SAFETY: caller upholds the inactive-root/TLB/sole-hart contract.
            return unsafe {
                self.map_region(address, length, permissions, replace, |_, _| {
                    Ok(MemoryBacking::Anonymous)
                })
            };
        }
        let count = (end - address) / PAGE_SIZE;
        if self
            .data_pages()
            .checked_add(count)
            .is_none_or(|n| n > MAX_VM_PAGES)
        {
            return Err(UserError::OutOfMemory);
        }
        let overlaps_heap = self
            .heap
            .as_ref()
            .is_some_and(|h| address < page_ceil(h.break_address) && end > h.start);
        if overlaps_heap {
            // SAFETY: caller upholds the inactive-root/TLB/sole-hart contract.
            return unsafe {
                self.map_region(address, length, permissions, replace, |_, _| {
                    Ok(MemoryBacking::Anonymous)
                })
            };
        }
        if count >= 1024 {
            self.pages
                .try_reserve_exact(count)
                .map_err(|_| UserError::OutOfMemory)?;
        } else {
            self.pages
                .try_reserve(count)
                .map_err(|_| UserError::OutOfMemory)?;
        }
        let locked = self.mlock_future && !self.mlock_future_onfault;
        let lock_onfault = self.mlock_future && self.mlock_future_onfault;
        let lo = self.pages.partition_point(|p| p.address < address);
        let old_len = self.pages.len();
        let tail_elems = old_len - lo;
        // SAFETY: `try_reserve`/`try_reserve_exact` above guarantees capacity
        // >= `old_len + count`. Moving `lo..old_len` to `lo + count..old_len + count`
        // and initializing all `count` `Reserved` entries leaves `0..old_len + count`
        // fully initialized before `set_len` commits the new length.
        unsafe {
            let base = self.pages.as_mut_ptr();
            if tail_elems != 0 {
                core::ptr::copy(base.add(lo), base.add(lo + count), tail_elems);
            }
            for i in 0..count {
                base.add(lo + i).write(UserPage {
                    address: address + i * PAGE_SIZE,
                    frame: UserFrame::Reserved,
                    permissions,
                    beyond_eof: false,
                    anonymous: true,
                    mapped: false,
                    locked,
                    lock_onfault,
                });
            }
            self.pages.set_len(old_len + count);
        }
        if end - address < 64 * 1024 * 1024
            || address == self.mmap_cursor.clamp(MMAP_BASE, MMAP_END)
        {
            self.mmap_cursor = if end == MMAP_END { MMAP_BASE } else { end };
        }
        Ok(())
    }

    /// Resize a contiguous private anonymous range with uniform permissions.
    /// The brk reservation, shared/file mappings and the signal restorer are
    /// excluded. A move preserves frame ownership and contents. Only the new
    /// tail allocates zeroed frames; a failed move leaves the old PTEs intact.
    ///
    /// # Safety
    /// Same inactive-root, flushed-TLB and sole-hart contract as map_region.
    /// Synchronize instruction fetch before returning to a relocated mapping.
    pub unsafe fn remap_private_anonymous(
        &mut self,
        address: usize,
        old_length: usize,
        new_length: usize,
        may_move: bool,
    ) -> Result<usize, UserError> {
        if old_length.max(new_length) > MAX_MAP_BYTES {
            return Err(UserError::NoFrames);
        }
        let old_end = Self::vm_range(address, old_length)?;
        validate_user_range(address, old_end - address)?;
        self.check_restorer_overlap(address, old_end)?;
        if new_length == 0 {
            return Err(UserError::OutOfRange);
        }
        let old_size = old_end - address;
        let new_size = page_ceil(new_length);
        let lo = self.pages.partition_point(|page| page.address < address);
        let hi = self.pages.partition_point(|page| page.address < old_end);
        let source = &self.pages[lo..hi];
        if source.len() != old_size / PAGE_SIZE
            || self
                .heap
                .as_ref()
                .is_some_and(|heap| address < heap.limit && heap.start < old_end)
        {
            return Err(UserError::NotMapped);
        }
        let permissions = source[0].permissions;
        for (index, page) in source.iter().enumerate() {
            if page.address != address + index * PAGE_SIZE
                || !page.anonymous
                || page.permissions != permissions
            {
                return Err(UserError::NotMapped);
            }
            self.verify_owned_page(page)?;
        }
        if new_size < old_size {
            // SAFETY: the validated tail belongs to the same inactive root.
            unsafe { self.unmap_region(address + new_size, old_size - new_size)? };
            return Ok(address);
        }
        if new_size == old_size {
            return Ok(address);
        }
        let extra = (new_size - old_size) / PAGE_SIZE;
        if self.data_pages() + extra > MAX_VM_PAGES {
            return Err(UserError::OutOfMemory);
        }
        let target = if validate_user_range(address, new_size).is_ok()
            && self.region_free(old_end, new_size - old_size)
        {
            address
        } else if may_move {
            self.find_mapping(0, new_size)?
        } else {
            return Err(UserError::NoFrames);
        };
        self.check_restorer_overlap(target, target + new_size)?;
        self.pages
            .try_reserve(extra)
            .map_err(|_| UserError::OutOfMemory)?;
        let mut tail = Vec::new();
        tail.try_reserve_exact(extra)
            .map_err(|_| UserError::OutOfMemory)?;
        let visible = permissions.read || permissions.write || permissions.execute;
        let eager = self.eager_anonymous();
        for index in 0..extra {
            let frame = if visible && eager {
                UserFrame::Private(self.allocate_user_frame()?)
            } else {
                UserFrame::Reserved
            };
            let is_res = !matches!(frame, UserFrame::Reserved);
            tail.push(UserPage {
                address: target + old_size + index * PAGE_SIZE,
                frame,
                permissions,
                beyond_eof: false,
                anonymous: true,
                mapped: false,
                locked: self.mlock_future && (!self.mlock_future_onfault || is_res),
                lock_onfault: self.mlock_future && self.mlock_future_onfault && !is_res,
            });
        }
        if target == address {
            self.commit_mapped_pages(old_end, address + new_size, false, 0, tail)?;
        } else {
            self.move_anonymous_pages(lo..hi, target, tail)?;
        }
        Ok(target)
    }

    fn move_anonymous_pages(
        &mut self,
        source: core::ops::Range<usize>,
        target: usize,
        mut tail: Vec<UserPage<'pool, 'storage>>,
    ) -> Result<(), UserError> {
        // The destination is free. Stage both the removals and additions in
        // candidate tables so failure cannot publish aliases or lose pages.
        let (mut tables, mut store) = self.shadow_tables()?;
        for (index, page) in self.pages[source.clone()].iter().enumerate() {
            if page.mapped {
                let physical = page.frame.address().ok_or(UserError::HeapInvariant)?;
                tables
                    .unmap(&mut store, VirtAddr(page.address))
                    .map_err(UserError::Page)?;
                tables
                    .map(
                        &mut store,
                        VirtAddr(target + index * PAGE_SIZE),
                        physical,
                        PAGE_SIZE,
                        page.effective_pte_permissions(),
                    )
                    .map_err(UserError::Page)?;
            }
        }
        for page in &mut tail {
            if page.visible() {
                let physical = page.frame.address().ok_or(UserError::HeapInvariant)?;
                tables
                    .map(
                        &mut store,
                        VirtAddr(page.address),
                        physical,
                        PAGE_SIZE,
                        page.permissions,
                    )
                    .map_err(UserError::Page)?;
                page.mapped = true;
            }
        }
        self.tables = tables;
        let old_store = core::mem::replace(&mut self.store, store);
        // Capacity for the tail was reserved before preparing the tables.
        // Only addresses change; the original page records keep their frames.
        for (index, page) in self.pages[source].iter_mut().enumerate() {
            page.address = target + index * PAGE_SIZE;
        }
        self.pages.extend(tail);
        self.pages.sort_unstable_by_key(|page| page.address);
        drop(old_store);
        self.record_resident_peak();
        Ok(())
    }

    /// Map existing reference-counted pool frames (for SysV shared memory) into
    /// `[address, address + pages.len() * PAGE_SIZE)`.
    ///
    /// # Safety
    /// Same inactive-root / sole-hart / flushed-TLB contract as `map_region`.
    pub unsafe fn map_shared_frames(
        &mut self,
        address: usize,
        pages: &[Rc<OwnedFrames<'pool, 'storage>>],
        mut permissions: Permissions,
        replace: bool,
    ) -> Result<(), UserError> {
        let length = pages
            .len()
            .checked_mul(PAGE_SIZE)
            .ok_or(UserError::Overflow)?;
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
        }
        let mut old_count = 0;
        let skip_overlap_scan = !replace
            && !self.eager_anonymous()
            && address >= MMAP_BASE
            && end <= MMAP_END
            && self.page_range_free(address, end);
        if !skip_overlap_scan {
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
        }
        let count = pages.len();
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
        for (index, frame) in pages.iter().enumerate() {
            fresh.push(UserPage {
                address: address + index * PAGE_SIZE,
                frame: UserFrame::SharedAnon(Rc::clone(frame)),
                permissions,
                beyond_eof: false,
                anonymous: false,
                mapped: false,
                locked: self.mlock_future,
                lock_onfault: false,
            });
        }
        self.commit_mapped_pages(address, end, replace, old_count, fresh)
    }

    fn commit_mapped_pages(
        &mut self,
        address: usize,
        end: usize,
        replace: bool,
        old_count: usize,
        mut fresh: Vec<UserPage<'pool, 'storage>>,
    ) -> Result<(), UserError> {
        if self.use_shadow_tables() {
            let (mut tables, mut store) = self.shadow_tables()?;
            for a in (address..end).step_by(PAGE_SIZE) {
                if self.owned_page(a).is_some_and(|p| p.mapped) {
                    tables
                        .unmap(&mut store, VirtAddr(a))
                        .map_err(UserError::Page)?;
                }
            }
            for page in &mut fresh {
                if page.visible() {
                    let phys = page.frame.address().ok_or(UserError::HeapInvariant)?;
                    tables
                        .map(
                            &mut store,
                            VirtAddr(page.address),
                            phys,
                            PAGE_SIZE,
                            page.permissions,
                        )
                        .map_err(UserError::Page)?;
                    page.mapped = true;
                }
            }
            self.tables = tables;
            let old_store = core::mem::replace(&mut self.store, store);
            self.commit_fresh_pages(address, end, fresh);
            self.mark_tlb_dirty();
            drop(old_store);
        } else {
            let mut replaced_visible = Vec::new();
            if replace && old_count > 0 {
                replaced_visible
                    .try_reserve_exact(old_count)
                    .map_err(|_| UserError::OutOfMemory)?;
                for a in (address..end).step_by(PAGE_SIZE) {
                    if let Some(page) = self.owned_page(a) {
                        if page.mapped {
                            let phys = page.frame.address().ok_or(UserError::HeapInvariant)?;
                            replaced_visible.push((a, phys, page.effective_pte_permissions()));
                        }
                    }
                }
                for &(addr, _, _) in &replaced_visible {
                    self.tables
                        .unmap(&mut self.store, VirtAddr(addr))
                        .map_err(UserError::Page)?;
                }
            }
            const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
            let mut l0_base = usize::MAX;
            let mut l0_table = PhysAddr(0);
            let mut mapped_any = false;
            let mut map_lo = usize::MAX;
            let mut map_hi = 0usize;
            for idx in 0..fresh.len() {
                if fresh[idx].visible() {
                    let phys = fresh[idx].frame.address().ok_or(UserError::HeapInvariant)?;
                    let va = fresh[idx].address;
                    let perm = fresh[idx].permissions;
                    let base = va & L0_MASK;
                    let map_res = if base == l0_base {
                        let slot = (va >> 12) & 511;
                        // SAFETY: `l0_table` ownership was verified when cached
                        // below, and `slot < 512` on the sole hart with SIE=0.
                        if unsafe { self.store.read_slot_verified(l0_table, slot) } & 1 != 0 {
                            Err(PageError::AlreadyMapped)
                        } else {
                            match self.tables.encode_l0_leaf(phys, perm) {
                                Ok(encoded) => {
                                    // SAFETY: `l0_table` ownership verified and `slot < 512`.
                                    unsafe {
                                        self.store.write_slot_verified(l0_table, slot, encoded)
                                    };
                                    Ok(())
                                }
                                Err(err) => Err(err),
                            }
                        }
                    } else {
                        match self
                            .tables
                            .map_page_l0(&mut self.store, VirtAddr(va), phys, perm)
                        {
                            Ok(tbl) => {
                                if self.store.verify_owned_table(tbl).is_ok() {
                                    l0_base = base;
                                    l0_table = tbl;
                                }
                                Ok(())
                            }
                            Err(err) => Err(err),
                        }
                    };
                    if let Err(err) = map_res {
                        for prev in &fresh[..idx] {
                            if prev.mapped {
                                let _ = self.tables.unmap(&mut self.store, VirtAddr(prev.address));
                            }
                        }
                        for &(addr, phys, perm) in &replaced_visible {
                            self.tables
                                .map(&mut self.store, VirtAddr(addr), phys, PAGE_SIZE, perm)
                                .expect("restore replaced mapping");
                        }
                        return Err(UserError::Page(err));
                    }
                    fresh[idx].mapped = true;
                    mapped_any = true;
                    if va < map_lo {
                        map_lo = va;
                    }
                    if va > map_hi {
                        map_hi = va;
                    }
                }
            }
            if !replaced_visible.is_empty() {
                self.mark_tlb_dirty();
            } else if mapped_any {
                #[cfg(target_arch = "riscv64")]
                {
                    // Sv39 never caches invalid (`V=0`) PTEs in the hardware TLB,
                    // so fresh `V=0 -> V=1` mappings need no `sfence.vma`.
                    let _ = (map_lo, map_hi);
                    self.clear_tlb_cache();
                }
                #[cfg(target_arch = "loongarch64")]
                {
                    self.clear_tlb_cache();
                    self.record_va_flush(map_lo, map_hi);
                }
                #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
                {
                    let _ = (map_lo, map_hi);
                    self.mark_tlb_dirty();
                }
            }
            self.commit_fresh_pages(address, end, fresh);
        }
        if !replace
            && address >= MMAP_BASE
            && end <= MMAP_END
            && (end - address < 64 * 1024 * 1024
                || address == self.mmap_cursor.clamp(MMAP_BASE, MMAP_END))
        {
            self.mmap_cursor = if end == MMAP_END { MMAP_BASE } else { end };
        }
        self.record_resident_peak();
        Ok(())
    }

    /// # Safety
    /// Same inactive-root/TLB/sole-hart contract as map_region. Holes are
    /// harmless; only owned user frames are removed, never kernel leaves.
    pub unsafe fn unmap_region(&mut self, address: usize, length: usize) -> Result<(), UserError> {
        let end = Self::vm_range(address, length)?;
        self.check_restorer_overlap(address, end)?;
        let lo = self.pages.partition_point(|p| p.address < address);
        let hi = self.pages.partition_point(|p| p.address < end);
        let (hlo, hhi) = self.heap.as_ref().map_or((0, 0), |h| {
            (
                h.pages.partition_point(|p| p.address < address),
                h.pages.partition_point(|p| p.address < end),
            )
        });
        if lo == hi && hlo == hhi {
            return Ok(());
        }
        for p in &self.pages[lo..hi] {
            self.verify_owned_page(p)?;
        }
        if let Some(h) = &self.heap {
            for p in &h.pages[hlo..hhi] {
                self.verify_owned_page(p)?;
            }
        }
        if self.use_shadow_tables() {
            let (mut tables, mut store) = self.shadow_tables()?;
            for p in self.pages[lo..hi]
                .iter()
                .chain(self.heap.iter().flat_map(|h| h.pages[hlo..hhi].iter()))
            {
                if p.mapped {
                    tables
                        .unmap(&mut store, VirtAddr(p.address))
                        .map_err(UserError::Page)?;
                }
            }
            self.tables = tables;
            let old_store = core::mem::replace(&mut self.store, store);
            self.pages.drain(lo..hi);
            if let Some(h) = self.heap.as_mut() {
                h.pages.drain(hlo..hhi);
            }
            self.mark_tlb_dirty();
            drop(old_store);
        } else {
            const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
            let mut l0_base = usize::MAX;
            let mut l0_table = PhysAddr(0);
            let mut unmapped_count = 0usize;
            let mut unmap_lo = usize::MAX;
            let mut unmap_hi = 0usize;
            for p in self.pages[lo..hi]
                .iter()
                .chain(self.heap.iter().flat_map(|h| h.pages[hlo..hhi].iter()))
            {
                if p.mapped {
                    let va = p.address;
                    let base = va & L0_MASK;
                    let slot = (va >> 12) & 511;
                    if base == l0_base {
                        // SAFETY: `l0_table` ownership was verified when cached and `slot < 512`.
                        unsafe { self.store.clear_slot_verified(l0_table, slot) };
                    } else if let Ok((table, _)) =
                        self.tables.find_l0_table(&self.store, VirtAddr(va))
                    {
                        self.store
                            .verify_owned_table(table)
                            .map_err(UserError::Page)?;
                        l0_base = base;
                        l0_table = table;
                        // SAFETY: `l0_table` ownership just verified and `slot < 512`.
                        unsafe { self.store.clear_slot_verified(l0_table, slot) };
                    } else {
                        self.tables
                            .unmap(&mut self.store, VirtAddr(va))
                            .map_err(UserError::Page)?;
                    }
                    unmapped_count += 1;
                    if va < unmap_lo {
                        unmap_lo = va;
                    }
                    if va > unmap_hi {
                        unmap_hi = va;
                    }
                }
            }
            // Batch-free `UserFrame::Private` physical frames under a single
            // `FramePool` borrow per 64 pages, and shift the remaining tail
            // with 256-byte unrolled `fast_shift_left_aligned` (2.4x fewer
            // instructions than `compiler_builtins::memmove` on large `munmap`).
            let pool = self.store.pool;
            let mut free_batch = [crate::mm::FrameRange {
                start: PhysAddr(0),
                count: 0,
            }; 64];
            let mut free_len = 0usize;
            let mut drain_fast =
                |vec: &mut Vec<UserPage<'pool, 'storage>>, dlo: usize, dhi: usize| {
                    let removed = dhi - dlo;
                    if removed == 0 {
                        return;
                    }
                    let old_len = vec.len();
                    let tail_elems = old_len - dhi;
                    // SAFETY: `dlo < dhi <= old_len`; every element in `dlo..dhi`
                    // is read out once, the tail `dhi..old_len` is moved down to
                    // `dlo`, and `vec.set_len(old_len - removed)` commits the new
                    // length before dropping or freeing anything.
                    unsafe {
                        let base = vec.as_mut_ptr();
                        for i in dlo..dhi {
                            let page = core::ptr::read(base.add(i));
                            if let UserFrame::Private(owned) = page.frame {
                                free_batch[free_len] = owned.into_raw_range();
                                free_len += 1;
                                if free_len == free_batch.len() {
                                    pool.deallocate_ranges(&free_batch[..free_len]);
                                    free_len = 0;
                                }
                            }
                        }
                        if tail_elems != 0 {
                            let elem_size = core::mem::size_of::<UserPage<'pool, 'storage>>();
                            let gap_bytes = removed * elem_size;
                            let dst = base.add(dlo).cast::<u8>();
                            let src = base.add(dhi).cast::<u8>();
                            let bytes = tail_elems * elem_size;
                            if elem_size >= 32
                                && elem_size.is_multiple_of(8)
                                && gap_bytes >= 32
                                && (dst as usize).is_multiple_of(8)
                            {
                                phys::fast_shift_left_aligned(dst, src, bytes);
                            } else {
                                core::ptr::copy(base.add(dhi), base.add(dlo), tail_elems);
                            }
                        }
                        vec.set_len(old_len - removed);
                    }
                };
            drain_fast(&mut self.pages, lo, hi);
            if let Some(h) = self.heap.as_mut() {
                drain_fast(&mut h.pages, hlo, hhi);
            }
            if free_len != 0 {
                // SAFETY: PTEs cleared above; frames were owned by `self.store.pool`.
                unsafe { pool.deallocate_ranges(&free_batch[..free_len]) };
            }
            if unmapped_count > 0 {
                #[cfg(target_arch = "loongarch64")]
                {
                    self.clear_tlb_cache();
                    self.record_va_flush(unmap_lo, unmap_hi);
                }
                #[cfg(not(target_arch = "loongarch64"))]
                {
                    let _ = (unmap_lo, unmap_hi);
                    self.mark_tlb_dirty();
                }
            }
        }
        // Rewind `mmap_cursor` on LIFO tail unmaps (e.g. pthread stacks) so
        // repeated mmap/munmap cycles reuse the same L0 page-table subtree
        // instead of marching across hundreds of fresh 2 MiB table pages.
        if address >= MMAP_BASE && end == self.mmap_cursor {
            self.mmap_cursor = address;
        }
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
        let new_visible = permissions.read || permissions.write || permissions.execute;
        // Single-page fast path (e.g. `lmbench lat_sig prot` toggling PROT_NONE <-> RW):
        // one binary search, in-place `remap_page`, and targeted 1-page VA TLB flush.
        if !self.use_shadow_tables() && !self.eager_anonymous() && end - address == PAGE_SIZE {
            let in_pages = self
                .pages
                .binary_search_by_key(&address, |p| p.address)
                .ok();
            let in_heap = if in_pages.is_none() {
                self.heap
                    .as_ref()
                    .and_then(|h| h.pages.binary_search_by_key(&address, |p| p.address).ok())
            } else {
                None
            };
            let (was_mapped, old_pte_perm, new_pte_perm, phys, beyond_eof) = {
                let page = if let Some(idx) = in_pages {
                    &self.pages[idx]
                } else if let Some(idx) = in_heap {
                    &self.heap.as_ref().expect("heap").pages[idx]
                } else {
                    return Err(UserError::NotMapped);
                };
                self.verify_owned_page(page)?;
                if permissions.write && !page.frame.may_write() {
                    return Err(UserError::AccessDenied);
                }
                let new_pte = if matches!(page.frame, UserFrame::Cow(_)) {
                    Permissions {
                        write: false,
                        ..permissions
                    }
                } else {
                    permissions
                };
                (
                    page.mapped,
                    page.effective_pte_permissions(),
                    new_pte,
                    page.frame.address(),
                    page.beyond_eof,
                )
            };
            let new_vis_page = !beyond_eof && new_visible && phys.is_some();
            let mut next_mapped = was_mapped;
            if was_mapped {
                if !new_vis_page {
                    self.tables
                        .unmap(&mut self.store, VirtAddr(address))
                        .map_err(UserError::Page)?;
                    next_mapped = false;
                    self.clear_tlb_cache();
                    #[cfg(any(target_arch = "loongarch64", target_arch = "riscv64"))]
                    self.record_va_flush(address, address);
                    #[cfg(not(any(target_arch = "loongarch64", target_arch = "riscv64")))]
                    {
                        self.tlb_dirty = true;
                    }
                } else if old_pte_perm != new_pte_perm {
                    let phys = phys.ok_or(UserError::HeapInvariant)?;
                    self.tables
                        .remap_page(&mut self.store, VirtAddr(address), phys, new_pte_perm)
                        .map_err(UserError::Page)?;
                    self.clear_tlb_cache();
                    #[cfg(any(target_arch = "loongarch64", target_arch = "riscv64"))]
                    self.record_va_flush(address, address);
                    #[cfg(not(any(target_arch = "loongarch64", target_arch = "riscv64")))]
                    {
                        self.tlb_dirty = true;
                    }
                }
            } else if new_vis_page {
                // Re-mapping a previously unmapped (e.g. PROT_NONE) page with an
                // existing frame directly avoids taking an extra demand fault.
                let phys = phys.ok_or(UserError::HeapInvariant)?;
                self.tables
                    .map(
                        &mut self.store,
                        VirtAddr(address),
                        phys,
                        PAGE_SIZE,
                        new_pte_perm,
                    )
                    .map_err(UserError::Page)?;
                next_mapped = true;
                self.clear_tlb_cache();
                #[cfg(target_arch = "loongarch64")]
                self.record_va_flush(address, address);
            }
            let page = if let Some(idx) = in_pages {
                &mut self.pages[idx]
            } else {
                &mut self.heap.as_mut().expect("heap").pages[in_heap.expect("heap idx")]
            };
            page.permissions = permissions;
            page.mapped = next_mapped;
            return Ok(());
        }
        // Contiguous unmapped fast path (e.g. `musl`/`glibc` `pthread_create`
        // `mprotect(PROT_NONE -> RW)` on freshly reserved lazy thread stacks):
        // one `partition_point`, zero binary searches, zero PTE/TLB work.
        if !self.use_shadow_tables() && !self.eager_anonymous() {
            let count = (end - address) / PAGE_SIZE;
            let lo = self.pages.partition_point(|p| p.address < address);
            let hi = lo + count;
            if hi <= self.pages.len()
                && self.pages[lo].address == address
                && self.pages[hi - 1].address == end - PAGE_SIZE
            {
                let mut all_unmapped_contiguous = true;
                for (i, p) in self.pages[lo..hi].iter().enumerate() {
                    if p.address != address + i * PAGE_SIZE || p.mapped {
                        all_unmapped_contiguous = false;
                        break;
                    }
                    self.verify_owned_page(p)?;
                    if permissions.write && !p.frame.may_write() {
                        return Err(UserError::AccessDenied);
                    }
                }
                if all_unmapped_contiguous {
                    for p in &mut self.pages[lo..hi] {
                        p.permissions = permissions;
                    }
                    return Ok(());
                }
            }
        }
        let mut reserved_to_promote = 0usize;
        for a in (address..end).step_by(PAGE_SIZE) {
            let page = self.owned_page(a).ok_or(UserError::NotMapped)?;
            self.verify_owned_page(page)?;
            if permissions.write && !page.frame.may_write() {
                return Err(UserError::AccessDenied);
            }
            if self.eager_anonymous()
                && new_visible
                && !page.beyond_eof
                && matches!(page.frame, UserFrame::Reserved)
            {
                reserved_to_promote += 1;
            }
        }
        let mut promoted = Vec::new();
        if reserved_to_promote > 0 {
            promoted
                .try_reserve_exact(reserved_to_promote)
                .map_err(|_| UserError::OutOfMemory)?;
            for a in (address..end).step_by(PAGE_SIZE) {
                let page = self.owned_page(a).expect("validated protection page");
                if !page.beyond_eof && matches!(page.frame, UserFrame::Reserved) {
                    promoted.push((a, self.allocate_user_frame()?));
                }
            }
        }
        let used_shadow = self.use_shadow_tables();
        if used_shadow {
            let (mut tables, mut store) = self.shadow_tables()?;
            for a in (address..end).step_by(PAGE_SIZE) {
                let page = self.owned_page(a).expect("validated protection page");
                if page.mapped {
                    tables
                        .unmap(&mut store, VirtAddr(a))
                        .map_err(UserError::Page)?;
                }
                if !page.beyond_eof && new_visible {
                    let phys = page.frame.address().unwrap_or_else(|| {
                        let p_idx = promoted
                            .binary_search_by_key(&a, |&(va, _)| va)
                            .expect("promoted reserved page");
                        promoted[p_idx].1.address()
                    });
                    let pte_perms = if matches!(page.frame, UserFrame::Cow(_)) {
                        Permissions {
                            write: false,
                            ..permissions
                        }
                    } else {
                        permissions
                    };
                    tables
                        .map(&mut store, VirtAddr(a), phys, PAGE_SIZE, pte_perms)
                        .map_err(UserError::Page)?;
                }
            }
            self.tables = tables;
            let old_store = core::mem::replace(&mut self.store, store);
            self.mark_tlb_dirty();
            drop(old_store);
        } else {
            let count = (end - address) / PAGE_SIZE;
            let mut mutated_pte = false;
            for idx in 0..count {
                let a = address + idx * PAGE_SIZE;
                let (was_mapped, old_pte_perm, new_pte_perm, phys, beyond_eof) = {
                    let page = self.owned_page(a).expect("validated protection page");
                    let phys = if !page.beyond_eof && new_visible {
                        page.frame.address().or_else(|| {
                            promoted
                                .binary_search_by_key(&a, |&(va, _)| va)
                                .ok()
                                .map(|p_idx| promoted[p_idx].1.address())
                        })
                    } else {
                        page.frame.address()
                    };
                    let new_pte = if matches!(page.frame, UserFrame::Cow(_)) {
                        Permissions {
                            write: false,
                            ..permissions
                        }
                    } else {
                        permissions
                    };
                    (
                        page.mapped,
                        page.effective_pte_permissions(),
                        new_pte,
                        phys,
                        page.beyond_eof,
                    )
                };
                let new_vis_page = !beyond_eof && new_visible && phys.is_some();
                if !was_mapped && !self.eager_anonymous() {
                    // Lazily unmapped page (Reserved or lazy-forked): leave unmapped;
                    // `resolve_demand_fault` will install PTE with new permissions on touch.
                    continue;
                }
                if was_mapped == new_vis_page && (!was_mapped || old_pte_perm == new_pte_perm) {
                    continue;
                }
                if was_mapped {
                    self.tables
                        .unmap(&mut self.store, VirtAddr(a))
                        .map_err(UserError::Page)?;
                    mutated_pte = true;
                }
                if new_vis_page {
                    let phys = phys.ok_or(UserError::HeapInvariant)?;
                    if let Err(err) =
                        self.tables
                            .map(&mut self.store, VirtAddr(a), phys, PAGE_SIZE, new_pte_perm)
                    {
                        for j in 0..=idx {
                            let ra = address + j * PAGE_SIZE;
                            let (orig_mapped, orig_phys, orig_perm) = {
                                let p = self.owned_page(ra).expect("rollback page");
                                (p.mapped, p.frame.address(), p.effective_pte_permissions())
                            };
                            let _ = self.tables.unmap(&mut self.store, VirtAddr(ra));
                            if orig_mapped {
                                self.tables
                                    .map(
                                        &mut self.store,
                                        VirtAddr(ra),
                                        orig_phys.expect("mapped page has frame"),
                                        PAGE_SIZE,
                                        orig_perm,
                                    )
                                    .expect("restore protected mapping");
                            }
                        }
                        if mutated_pte {
                            self.mark_tlb_dirty();
                        }
                        return Err(UserError::Page(err));
                    }
                    mutated_pte = true;
                }
            }
            if mutated_pte {
                self.mark_tlb_dirty();
            }
        }
        if !promoted.is_empty() {
            for (va, owned) in promoted {
                let page = if let Ok(idx) = self.pages.binary_search_by_key(&va, |p| p.address) {
                    &mut self.pages[idx]
                } else if let Some(heap) = self.heap.as_mut() {
                    let idx = heap
                        .pages
                        .binary_search_by_key(&va, |p| p.address)
                        .expect("validated heap protection page");
                    &mut heap.pages[idx]
                } else {
                    unreachable!("validated protection page");
                };
                page.frame = UserFrame::Private(owned);
            }
        }
        let eager = self.eager_anonymous();
        let lo = self.pages.partition_point(|p| p.address < address);
        let hi = self.pages.partition_point(|p| p.address < end);
        for p in &mut self.pages[lo..hi] {
            p.permissions = permissions;
            let now_vis = !p.beyond_eof && new_visible && p.frame.address().is_some();
            if used_shadow || eager {
                p.mapped = now_vis;
            } else if p.mapped && !now_vis {
                p.mapped = false;
            }
        }
        if let Some(h) = self.heap.as_mut() {
            let hlo = h.pages.partition_point(|p| p.address < address);
            let hhi = h.pages.partition_point(|p| p.address < end);
            for p in &mut h.pages[hlo..hhi] {
                p.permissions = permissions;
                let now_vis = !p.beyond_eof && new_visible && p.frame.address().is_some();
                if used_shadow || eager {
                    p.mapped = now_vis;
                } else if p.mapped && !now_vis {
                    p.mapped = false;
                }
            }
        }
        if reserved_to_promote > 0 {
            self.record_resident_peak();
        }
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
    fn anonymous_remap_table_failure_keeps_source_and_frames() {
        let mut bitmap = [0u64; 1];
        with_test_arena(32, &mut bitmap, |pool, ram, _, _| {
            let mut space = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
            let source = MMAP_BASE;
            // SAFETY: host test owns these inactive roots and all frames.
            unsafe {
                space
                    .map_region(source, 2 * PAGE_SIZE, Permissions::RW, false, |_, _| {
                        Ok(MemoryBacking::Anonymous)
                    })
                    .unwrap();
            }
            space.copy_to_user(source, b"anchor").unwrap();
            let before = space.mapping_at(source).unwrap().physical;
            let baseline = pool.free_frames();
            let mut held = Vec::new();
            while pool.free_frames() > 1 {
                held.push(pool.allocate().unwrap());
            }
            // One free frame funds the tail, then the candidate root fails.
            // SAFETY: these are still inactive test roots with no address aliases.
            let result =
                unsafe { space.remap_private_anonymous(source, PAGE_SIZE, 2 * PAGE_SIZE, true) };
            assert!(matches!(result, Err(UserError::Page(PageError::NoFrames))));
            assert_eq!(pool.free_frames(), 1);
            assert_eq!(space.mapping_at(source).unwrap().physical, before);
            let mut marker = [0; 6];
            space.copy_from_user(source, &mut marker).unwrap();
            assert_eq!(&marker, b"anchor");
            drop(held);
            assert_eq!(pool.free_frames(), baseline);
            // SAFETY: the source root remains inactive and uniquely owned.
            let target =
                unsafe { space.remap_private_anonymous(source, PAGE_SIZE, 2 * PAGE_SIZE, true) }
                    .unwrap();
            assert_ne!(target, source);
            assert!(space.mapping_at(source).is_none());
            assert_eq!(space.mapping_at(target).unwrap().physical, before);
            space.copy_from_user(target, &mut marker).unwrap();
            assert_eq!(&marker, b"anchor");
            space
                .copy_from_user(target + PAGE_SIZE, &mut marker)
                .unwrap();
            assert_eq!(marker, [0; 6]);
        });
    }

    #[test]
    fn shared_futex_lease_retains_the_frame_after_the_address_space_is_dropped() {
        let mut bitmap = [0u64; 1];
        with_test_arena(32, &mut bitmap, |pool, ram, _, _| {
            let baseline = pool.free_frames();
            let mut space = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
            // SAFETY: host test operates offline with no active hardware tables.
            unsafe {
                space
                    .map_region(MMAP_BASE, PAGE_SIZE, Permissions::RW, false, |_, _| {
                        Ok(MemoryBacking::SharedAnonymous)
                    })
                    .unwrap();
            }
            let lease = space.shared_futex_page(MMAP_BASE + 4).unwrap();
            drop(space);
            assert_eq!(pool.free_frames(), baseline - 1);
            drop(lease);
            assert_eq!(pool.free_frames(), baseline);
        });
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

    #[test]
    fn sorted_pages_cursor_and_gap_find_mapping() {
        let mut bitmap = [0u64; 32];
        with_test_arena(1100, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut space = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                space.share_kernel_half(ktables, kstore).unwrap();
                for i in 0..1024usize {
                    let addr = space.find_mapping(0, PAGE_SIZE).unwrap();
                    assert_eq!(addr, MMAP_BASE + i * PAGE_SIZE);
                    // SAFETY: host test operates offline.
                    unsafe {
                        space
                            .map_region(addr, PAGE_SIZE, Permissions::RW, false, |_, _| {
                                Ok(MemoryBacking::Anonymous)
                            })
                            .unwrap();
                    }
                }
                assert!(space.pages.windows(2).all(|w| w[0].address < w[1].address));
                // Unmap a 2-page hole near MMAP_BASE and confirm wrap-around finds it.
                // SAFETY: host test operates offline.
                unsafe {
                    space
                        .unmap_region(MMAP_BASE + 10 * PAGE_SIZE, 2 * PAGE_SIZE)
                        .unwrap();
                }
                space.mmap_cursor = MMAP_END - PAGE_SIZE;
                let hole = space.find_mapping(0, 2 * PAGE_SIZE).unwrap();
                assert_eq!(hole, MMAP_BASE + 10 * PAGE_SIZE);
                let (virt, rss, dirty) = space.memory_stats_kib();
                assert_eq!((virt, rss, dirty), (1022 * 4, 1022 * 4, 1022 * 4));
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn grow_stack_page_honors_bounds_and_prot_none() {
        let mut bitmap = [0u64; 1];
        with_test_arena(32, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut space = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                space.share_kernel_half(ktables, kstore).unwrap();
                let target = STACK_GROW_LOW + PAGE_SIZE;
                space.grow_stack_page(target + 128).unwrap();
                assert_eq!(space.grow_stack_page(target), Err(UserError::AlreadyMapped));
                assert_eq!(
                    space.grow_stack_page(STACK_GROW_LOW - PAGE_SIZE),
                    Err(UserError::OutOfRange)
                );
                let no_access = Permissions {
                    read: false,
                    write: false,
                    execute: false,
                    user: true,
                    device: false,
                };
                // SAFETY: host test operates offline.
                unsafe {
                    space
                        .map_region(STACK_GROW_LOW, PAGE_SIZE, no_access, false, |_, _| {
                            Ok(MemoryBacking::Anonymous)
                        })
                        .unwrap();
                }
                assert_eq!(
                    space.grow_stack_page(STACK_GROW_LOW),
                    Err(UserError::AlreadyMapped)
                );
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn inplace_map_protect_unmap_rollback_preserves_frames() {
        let mut bitmap = [0u64; 1];
        with_test_arena(32, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut space = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                space.share_kernel_half(ktables, kstore).unwrap();
                // SAFETY: host test operates offline.
                unsafe {
                    space
                        .map_region(MMAP_BASE, 2 * PAGE_SIZE, Permissions::RW, false, |_, _| {
                            Ok(MemoryBacking::Anonymous)
                        })
                        .unwrap();
                    space
                        .protect_region(MMAP_BASE, 2 * PAGE_SIZE, Permissions::READ)
                        .unwrap();
                }
                assert_eq!(
                    space.copy_to_user(MMAP_BASE, b"x"),
                    Err(UserError::NotWritable)
                );
                // Force frame exhaustion inside replace=true map_region after consuming frames.
                let free = pool.free_frames();
                assert_eq!(
                    // SAFETY: host test operates offline.
                    unsafe {
                        space.map_region(
                            MMAP_BASE,
                            (free + 2) * PAGE_SIZE,
                            Permissions::RW,
                            true,
                            |_, _| Ok(MemoryBacking::Anonymous),
                        )
                    },
                    Err(UserError::NoFrames)
                );
                assert!(space.mapping_at(MMAP_BASE).is_some());
                // SAFETY: host test operates offline.
                unsafe {
                    space.unmap_region(MMAP_BASE, 2 * PAGE_SIZE).unwrap();
                }
                assert_eq!(space.mapping_at(MMAP_BASE), None);
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn madvise_dontneed_zeroes_private_anon_and_rejects_unmapped() {
        let mut bitmap = [0u64; 1];
        with_test_arena(32, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut space = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                space.share_kernel_half(ktables, kstore).unwrap();
                // SAFETY: host test operates offline.
                unsafe {
                    space
                        .map_region(MMAP_BASE, 2 * PAGE_SIZE, Permissions::RW, false, |_, _| {
                            Ok(MemoryBacking::Anonymous)
                        })
                        .unwrap();
                    space
                        .map_region(
                            MMAP_BASE + 3 * PAGE_SIZE,
                            PAGE_SIZE,
                            Permissions::RW,
                            false,
                            |_, _| Ok(MemoryBacking::SharedAnonymous),
                        )
                        .unwrap();
                }
                space.map_user_page(USER_VA_START, Permissions::RW).unwrap();
                space.copy_to_user(MMAP_BASE, &[0xaa; 16]).unwrap();
                space
                    .copy_to_user(MMAP_BASE + PAGE_SIZE, &[0xbb; 16])
                    .unwrap();
                space
                    .copy_to_user(MMAP_BASE + 3 * PAGE_SIZE, &[0xcc; 16])
                    .unwrap();
                space.copy_to_user(USER_VA_START, &[0xdd; 16]).unwrap();

                assert_eq!(
                    space.madvise_range(MMAP_BASE + 1, PAGE_SIZE, true),
                    Err(UserError::OutOfRange)
                );
                // Gap at MMAP_BASE + 2*PAGE_SIZE fails before zeroing mapped prefix.
                assert_eq!(
                    space.madvise_range(MMAP_BASE, 3 * PAGE_SIZE, true),
                    Err(UserError::NotMapped)
                );
                let mut sample = [0u8; 16];
                space.copy_from_user(MMAP_BASE, &mut sample).unwrap();
                assert_eq!(sample, [0xaa; 16]);

                // Non-dontneed preserves private anonymous bytes.
                space.madvise_range(MMAP_BASE, PAGE_SIZE, false).unwrap();
                space.copy_from_user(MMAP_BASE, &mut sample).unwrap();
                assert_eq!(sample, [0xaa; 16]);

                // MADV_DONTNEED zeroes only target private anonymous page 0.
                space.madvise_range(MMAP_BASE, PAGE_SIZE, true).unwrap();
                space.copy_from_user(MMAP_BASE, &mut sample).unwrap();
                assert_eq!(sample, [0u8; 16]);
                space
                    .copy_from_user(MMAP_BASE + PAGE_SIZE, &mut sample)
                    .unwrap();
                assert_eq!(sample, [0xbb; 16]);

                // SharedAnonymous and non-anonymous map_user_page stay intact.
                space
                    .madvise_range(MMAP_BASE + 3 * PAGE_SIZE, PAGE_SIZE, true)
                    .unwrap();
                space
                    .copy_from_user(MMAP_BASE + 3 * PAGE_SIZE, &mut sample)
                    .unwrap();
                assert_eq!(sample, [0xcc; 16]);
                space.madvise_range(USER_VA_START, PAGE_SIZE, true).unwrap();
                space.copy_from_user(USER_VA_START, &mut sample).unwrap();
                assert_eq!(sample, [0xdd; 16]);
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn heap_peak_survives_shrink_and_only_grows_past_previous_maximum() {
        let mut bitmap = [0u64; 1];
        with_test_arena(24, &mut bitmap, |pool, ram, ktables, kstore| {
            let free = pool.free_frames();
            {
                let mut space = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                space.share_kernel_half(ktables, kstore).unwrap();
                space
                    .set_heap(MMAP_BASE, MMAP_BASE + 4 * PAGE_SIZE)
                    .unwrap();
                for (pages, peak) in [(2, 2), (0, 2), (1, 2), (3, 3)] {
                    let end = MMAP_BASE + pages * PAGE_SIZE;
                    space.set_break(end).unwrap();
                    assert_eq!(space.break_address(), Some(end));
                    assert_eq!(space.peak_resident_pages(), peak);
                    // SAFETY: host-only arena, no active page tables, TLB or other readers.
                    unsafe { space.release_retired() };
                }
            }
            assert_eq!(pool.free_frames(), free);
        });
    }

    #[test]
    fn lazy_prot_none_reserves_zero_frames_and_promotes_on_mprotect() {
        let mut bitmap = [0u64; 1];
        with_test_arena(24, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut space = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                space.share_kernel_half(ktables, kstore).unwrap();
                let frames_after_pt = pool.free_frames();
                let no_access = Permissions {
                    read: false,
                    write: false,
                    execute: false,
                    user: true,
                    device: false,
                };
                // 32 pages of PROT_NONE exceeds remaining pool frames (which is < 24)
                // and must succeed while allocating zero physical frames.
                // SAFETY: host test operates offline with no active hardware tables.
                unsafe {
                    space
                        .map_region(MMAP_BASE, 32 * PAGE_SIZE, no_access, false, |_, _| {
                            Ok(MemoryBacking::Anonymous)
                        })
                        .unwrap();
                }
                assert_eq!(pool.free_frames(), frames_after_pt);
                assert_eq!(space.memory_stats_kib(), (32 * 4, 0, 0));
                assert_eq!(space.peak_resident_pages(), 0);
                assert_eq!(
                    space.check_readable(MMAP_BASE, 4),
                    Err(UserError::NotMapped)
                );

                // fork preserves Reserved pages with zero data frames copied.
                let frames_before_fork = pool.free_frames();
                {
                    let child = space.fork_copy(ktables, kstore).unwrap();
                    assert_eq!(child.memory_stats_kib(), (32 * 4, 0, 0));
                    assert!(pool.free_frames() < frames_before_fork);
                }
                assert_eq!(pool.free_frames(), frames_before_fork);

                // Promote a 2-page subrange to RW: consumes 2 data frames (+ new leaf PT frames) and zeroes them.
                let pt_before_promote = space.table_pages();
                // SAFETY: host test operates offline.
                unsafe {
                    space
                        .protect_region(MMAP_BASE + PAGE_SIZE, 2 * PAGE_SIZE, Permissions::RW)
                        .unwrap();
                }
                let pt_delta = space.table_pages() - pt_before_promote;
                assert_eq!(pool.free_frames(), frames_before_fork - 2 - pt_delta);
                assert_eq!(space.memory_stats_kib(), (32 * 4, 8, 8));
                assert_eq!(space.peak_resident_pages(), 2);
                let mut buf = [0xaa; 8];
                space
                    .copy_from_user(MMAP_BASE + PAGE_SIZE, &mut buf)
                    .unwrap();
                assert_eq!(buf, [0u8; 8]);
                space
                    .copy_to_user(MMAP_BASE + PAGE_SIZE, b"lazyok!")
                    .unwrap();

                // MADV_DONTNEED across mixed Reserved + Private pages zeroes promoted page.
                space.madvise_range(MMAP_BASE, 3 * PAGE_SIZE, true).unwrap();
                space
                    .copy_from_user(MMAP_BASE + PAGE_SIZE, &mut buf)
                    .unwrap();
                assert_eq!(buf, [0u8; 8]);

                // Demoting an OOM promotion range must roll back before allocating any partial PTE.
                let remaining = pool.free_frames();
                assert_eq!(
                    // SAFETY: host test operates offline.
                    unsafe {
                        space.protect_region(
                            MMAP_BASE + 3 * PAGE_SIZE,
                            (remaining + 2) * PAGE_SIZE,
                            Permissions::RW,
                        )
                    },
                    Err(UserError::NoFrames)
                );
                assert_eq!(pool.free_frames(), remaining);
                assert_eq!(space.mapping_at(MMAP_BASE + 3 * PAGE_SIZE), None);
                assert_eq!(space.memory_stats_kib(), (32 * 4, 8, 8));
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn fork_cow_shares_breaks_on_write_and_reclaims_frames() {
        let mut bitmap = [0u64; 1];
        with_test_arena(48, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut parent = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                parent.share_kernel_half(ktables, kstore).unwrap();
                let rw_va = MMAP_BASE;
                let ro_va = MMAP_BASE + PAGE_SIZE;
                // SAFETY: offline host test.
                unsafe {
                    parent
                        .map_region(rw_va, PAGE_SIZE, Permissions::RW, false, |_, _| {
                            Ok(MemoryBacking::Anonymous)
                        })
                        .unwrap();
                    parent
                        .map_region(ro_va, PAGE_SIZE, Permissions::RW, false, |_, _| {
                            Ok(MemoryBacking::Anonymous)
                        })
                        .unwrap();
                }
                parent.copy_to_user(rw_va, b"parent1").unwrap();
                parent.copy_to_user(ro_va, b"readonly").unwrap();
                // SAFETY: offline host test.
                unsafe {
                    parent
                        .protect_region(
                            ro_va,
                            PAGE_SIZE,
                            Permissions {
                                write: false,
                                ..Permissions::RW
                            },
                        )
                        .unwrap();
                }

                let mut child = parent.fork_cow(ktables, kstore).unwrap();
                assert!(parent.take_tlb_dirty());
                // Both RW and RO pages share physical frames right after fork_cow.
                let p_rw = parent.mapping_at(rw_va).unwrap();
                let c_rw = child.mapping_at(rw_va).unwrap();
                assert_eq!(p_rw.physical, c_rw.physical);
                assert!(!p_rw.permissions.write);
                assert!(!c_rw.permissions.write);
                assert!(parent.check_writable(rw_va, 7).is_ok());
                assert!(child.check_writable(rw_va, 7).is_ok());
                assert!(child.check_writable(ro_va, 8).is_err());

                // Child write fault breaks COW with a fresh physical frame; parent stays intact.
                assert_eq!(child.resolve_cow_fault(rw_va), Ok(true));
                assert!(child.take_tlb_dirty());
                assert_ne!(
                    parent.mapping_at(rw_va).unwrap().physical,
                    child.mapping_at(rw_va).unwrap().physical
                );
                child.copy_to_user(rw_va, b"child22").unwrap();
                let mut p_buf = [0u8; 7];
                let mut c_buf = [0u8; 7];
                parent.copy_from_user(rw_va, &mut p_buf).unwrap();
                child.copy_from_user(rw_va, &mut c_buf).unwrap();
                assert_eq!(&p_buf, b"parent1");
                assert_eq!(&c_buf, b"child22");

                // Dropping child makes parent the unique owner; next write promotes in-place (0 extra frames).
                drop(child);
                let free_before_promote = pool.free_frames();
                let p_phys_before = parent.mapping_at(rw_va).unwrap().physical;
                parent.copy_to_user(rw_va, b"unique!").unwrap();
                assert_eq!(pool.free_frames(), free_before_promote);
                assert_eq!(parent.mapping_at(rw_va).unwrap().physical, p_phys_before);
                assert!(parent.mapping_at(rw_va).unwrap().permissions.write);
                // Read-only COW page must still reject writes.
                assert_eq!(parent.resolve_cow_fault(ro_va), Ok(false));
                assert!(parent.copy_to_user(ro_va, b"nope").is_err());
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn find_mapping_aligns_64m_and_128m_requests() {
        let mut bitmap = [0u64; 1];
        with_test_arena(32, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut space = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                space.share_kernel_half(ktables, kstore).unwrap();
                // Occupy the first page at MMAP_BASE so cursor moves past 0x3000_0000.
                // SAFETY: host test operates offline.
                unsafe {
                    space
                        .map_region(MMAP_BASE, PAGE_SIZE, Permissions::RW, false, |_, _| {
                            Ok(MemoryBacking::Anonymous)
                        })
                        .unwrap();
                }
                let align64 = 64 * 1024 * 1024;
                let a128 = space.find_mapping(0, 128 * 1024 * 1024).unwrap();
                assert_eq!(a128, 0x3400_0000);
                assert_eq!(a128 % align64, 0);
                let a64 = space.find_mapping(0, 64 * 1024 * 1024).unwrap();
                assert_eq!(a64, 0x3400_0000);
                assert_eq!(a64 % align64, 0);
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn cow_stream_borrow_and_install_preserves_isolation_and_frame_balance() {
        let mut bitmap = [0u64; 1];
        with_test_arena(48, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut sender = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                sender.share_kernel_half(ktables, kstore).unwrap();
                let mut receiver = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                receiver.share_kernel_half(ktables, kstore).unwrap();
                let va = MMAP_BASE;
                let len = 4 * PAGE_SIZE;
                // SAFETY: host test operates offline on `with_test_arena`.
                unsafe {
                    sender
                        .map_region(va, len, Permissions::RW, false, |_, _| {
                            Ok(MemoryBacking::Anonymous)
                        })
                        .unwrap();
                    receiver
                        .map_region(va, len, Permissions::RW, false, |_, _| {
                            Ok(MemoryBacking::Anonymous)
                        })
                        .unwrap();
                }
                let mut payload = [0u8; 4 * PAGE_SIZE];
                for (i, b) in payload.iter_mut().enumerate() {
                    *b = ((i * 37) ^ (i >> 8)) as u8;
                }
                sender.copy_to_user(va, &payload).unwrap();
                let _ = sender.take_tlb_dirty();

                let mut queue = alloc::collections::VecDeque::new();
                // SAFETY: `queue` drops before `pool` returns.
                assert_eq!(
                    unsafe { sender.try_borrow_cow_pages(va, 4, &mut queue) },
                    Ok(true)
                );
                assert_eq!(queue.len(), 4);
                assert!(sender.take_tlb_dirty());
                // Second borrow of already-COW pages requires zero TLB flushes.
                let mut queue2 = alloc::collections::VecDeque::new();
                assert_eq!(
                    unsafe { sender.try_borrow_cow_pages(va, 4, &mut queue2) },
                    Ok(true)
                );
                assert!(!sender.take_tlb_dirty());

                // Install into receiver (first time maps & dirties TLB).
                assert_eq!(
                    unsafe { receiver.try_install_cow_pages(va, &queue, 4) },
                    Ok(true)
                );
                assert!(receiver.take_tlb_dirty());
                let mut got = [0u8; 4 * PAGE_SIZE];
                receiver.copy_from_user(va, &mut got).unwrap();
                assert_eq!(got, payload);

                // Steady-state re-install of identical COW frames does zero PTE/TLB work.
                assert_eq!(
                    unsafe { receiver.try_install_cow_pages(va, &queue2, 4) },
                    Ok(true)
                );
                assert!(!receiver.take_tlb_dirty());

                // Sender write breaks COW transparently; receiver & queued frames stay intact.
                sender.copy_to_user(va, b"MUTATED!").unwrap();
                let mut rx_head = [0u8; 8];
                receiver.copy_from_user(va, &mut rx_head).unwrap();
                assert_eq!(&rx_head, &payload[..8]);

                // Receiver write breaks COW transparently too.
                receiver.copy_to_user(va + PAGE_SIZE, b"RXWRITE!").unwrap();
                let mut rx_p1 = [0u8; 8];
                receiver.copy_from_user(va + PAGE_SIZE, &mut rx_p1).unwrap();
                assert_eq!(&rx_p1, b"RXWRITE!");
                let mut tx_p1 = [0u8; 8];
                sender.copy_from_user(va + PAGE_SIZE, &mut tx_p1).unwrap();
                assert_eq!(&tx_p1, &payload[PAGE_SIZE..PAGE_SIZE + 8]);

                drop(queue);
                drop(queue2);
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn single_page_protect_region_toggles_prot_none_and_rw() {
        let mut bitmap = [0u64; 1];
        with_test_arena(24, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut space = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                space.share_kernel_half(ktables, kstore).unwrap();
                let va = MMAP_BASE;
                // SAFETY: host test operates offline on `with_test_arena`.
                unsafe {
                    space
                        .map_region(va, 2 * PAGE_SIZE, Permissions::RW, false, |_, _| {
                            Ok(MemoryBacking::Anonymous)
                        })
                        .unwrap();
                }
                space.copy_to_user(va, b"PROTECT!").unwrap();
                let _ = space.take_tlb_dirty();

                let perm_none = Permissions {
                    read: false,
                    write: false,
                    execute: false,
                    user: true,
                    device: false,
                };
                // Toggle single page RW -> PROT_NONE -> RW via single-page fast path.
                unsafe {
                    space.protect_region(va, PAGE_SIZE, perm_none).unwrap();
                }
                assert!(space.take_tlb_dirty());
                assert!(space.translate_user(va).is_err());

                unsafe {
                    space
                        .protect_region(va, PAGE_SIZE, Permissions::RW)
                        .unwrap();
                }
                let mapped = space.translate_user(va).unwrap();
                assert!(mapped.permissions.read && mapped.permissions.write);
                let mut got = [0u8; 8];
                space.copy_from_user(va, &mut got).unwrap();
                assert_eq!(&got, b"PROTECT!");

                // Toggle single page RW -> RO -> RW via in-place remap_page.
                unsafe {
                    space
                        .protect_region(va, PAGE_SIZE, Permissions::READ)
                        .unwrap();
                }
                assert!(space.take_tlb_dirty());
                let mapped_ro = space.translate_user(va).unwrap();
                assert!(mapped_ro.permissions.read && !mapped_ro.permissions.write);

                unsafe {
                    space
                        .protect_region(va, PAGE_SIZE, Permissions::RW)
                        .unwrap();
                }
                assert!(space.take_tlb_dirty());
                space.copy_to_user(va, b"UPDATED!").unwrap();
                space.copy_from_user(va, &mut got).unwrap();
                assert_eq!(&got, b"UPDATED!");

                // Unmapped address returns NotMapped.
                assert_eq!(
                    unsafe { space.protect_region(va + 4 * PAGE_SIZE, PAGE_SIZE, Permissions::RW) },
                    Err(UserError::NotMapped)
                );
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn unaligned_cow_pipe_roundtrip_and_fallback_materialization() {
        let mut bitmap = [0u64; 2];
        with_test_arena(64, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut sender = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                sender.share_kernel_half(ktables, kstore).unwrap();
                let mut receiver = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                receiver.share_kernel_half(ktables, kstore).unwrap();
                // Map 5 pages in each space; transfer 16 KiB starting at +16 (4080B lead + 3 COW pages + 16B tail).
                let base = MMAP_BASE;
                let unaligned = base + 16;
                let len = 4 * PAGE_SIZE;
                // SAFETY: offline host test arena.
                unsafe {
                    sender
                        .map_region(base, 5 * PAGE_SIZE, Permissions::RW, false, |_, _| {
                            Ok(MemoryBacking::Anonymous)
                        })
                        .unwrap();
                    receiver
                        .map_region(base, 5 * PAGE_SIZE, Permissions::RW, false, |_, _| {
                            Ok(MemoryBacking::Anonymous)
                        })
                        .unwrap();
                }
                let mut payload = vec![0u8; len];
                for (i, b) in payload.iter_mut().enumerate() {
                    *b = ((i * 53) ^ (i >> 7) ^ 0x5a) as u8;
                }
                sender.copy_to_user(unaligned, &payload).unwrap();
                // Pre-fault receiver's lead and tail pages so resolve_private_write_page succeeds.
                receiver.copy_to_user(unaligned, &[0u8; 16]).unwrap();
                receiver
                    .copy_to_user(unaligned + len - 16, &[0u8; 16])
                    .unwrap();

                let (read, write) = crate::pipe::pair().unwrap();
                // 1. Matching-offset unaligned zero-copy COW write + read.
                assert_eq!(
                    unsafe { write.try_write_cow(&mut sender, unaligned, len) },
                    Ok(Some(len))
                );
                assert_eq!(read.readable_bytes(), len);
                assert_eq!(
                    unsafe { read.try_read_cow(&mut receiver, unaligned, len) },
                    Ok(Some(len))
                );
                assert_eq!(read.readable_bytes(), 0);
                let mut got = vec![0u8; len];
                receiver.copy_from_user(unaligned, &mut got).unwrap();
                assert_eq!(got, payload);

                // 2. Steady-state second transfer: COW pages already shared -> zero TLB dirty on both sides.
                let _ = sender.take_tlb_dirty();
                let _ = receiver.take_tlb_dirty();
                assert_eq!(
                    unsafe { write.try_write_cow(&mut sender, unaligned, len) },
                    Ok(Some(len))
                );
                assert!(!sender.take_tlb_dirty());
                assert_eq!(
                    unsafe { read.try_read_cow(&mut receiver, unaligned, len) },
                    Ok(Some(len))
                );
                assert!(!receiver.take_tlb_dirty());

                // 3. Mismatched-offset / partial read falls back cleanly via materialize_cow.
                assert_eq!(
                    unsafe { write.try_write_cow(&mut sender, unaligned, len) },
                    Ok(Some(len))
                );
                // Mismatched offset returns Ok(None) without consuming.
                assert_eq!(
                    unsafe { read.try_read_cow(&mut receiver, unaligned + 8, len) },
                    Ok(None)
                );
                assert_eq!(read.readable_bytes(), len);
                // Ordinary peek + partial discard materializes lead + COW pages + tail in FIFO order.
                let mut part1 = vec![0u8; 5000];
                assert_eq!(read.peek(&mut part1), Ok(5000));
                assert_eq!(&part1[..], &payload[..5000]);
                read.discard(5000).unwrap();
                let mut rest = vec![0u8; len - 5000];
                assert_eq!(read.peek(&mut rest), Ok(len - 5000));
                assert_eq!(&rest[..], &payload[5000..]);
                read.discard(len - 5000).unwrap();
                assert_eq!(read.readable_bytes(), 0);
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }
}
