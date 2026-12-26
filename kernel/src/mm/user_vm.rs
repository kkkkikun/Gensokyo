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
        let virt = (self.anon_vmas.total_pages()
            + self.pages.non_anon_pages()
            + self.aux_vmas_total_pages()
            + self.heap.as_ref().map_or(0, |h| h.pages.len())) as u64
            * 4;
        let mut rss = 0u64;
        let mut dirty = 0u64;
        if let Some(sv) = self.shared_vmas_ref() {
            for vma in sv.as_slice() {
                if vma.visible() {
                    rss += vma.in_eof_pages() as u64 * 4;
                }
            }
        }
        if let Some(rv) = self.ro_vmas_ref() {
            for vma in rv.as_slice() {
                if vma.visible() {
                    rss += vma.page_count() as u64 * 4;
                }
            }
        }
        for page in self
            .pages
            .iter()
            .chain(self.heap.iter().flat_map(|h| h.pages.iter()))
        {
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
        if let Some(address) = self.signal_restorer() {
            return Ok((address, false));
        }
        let address = self.find_mapping(0, PAGE_SIZE)?;
        let frame = self.map_user_page(address, Permissions::RX)?;
        // SAFETY: this is a newly allocated private RAM frame. The copy
        // initializes only its first eight bytes before any user fetch.
        unsafe { phys::copy_to_identity(self.store.ram, frame, code) };
        self.signal_restorer = address;
        Ok((address, true))
    }

    fn check_restorer_overlap(&self, start: usize, end: usize) -> Result<(), UserError> {
        if self
            .signal_restorer()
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
        let heap_mapped = self.heap.as_ref().map_or(0, |h| {
            let lo = h.pages.partition_point(|p| p.address < address);
            let hi = h.pages.partition_point(|p| p.address < end);
            hi - lo
        });
        let mapped = self.anon_vmas.covered_pages(address, end)
            + self.pages.count_non_anon_in_range(address, end)
            + self
                .shared_vmas_ref()
                .map_or(0, |s| s.covered_pages(address, end))
            + self
                .ro_vmas_ref()
                .map_or(0, |r| r.covered_pages(address, end))
            + heap_mapped;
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
        let vma_locked = self.anon_vmas.locked_vma_pages();
        let chunk_extra = self
            .pages
            .iter()
            .filter(|p| p.locked && (!p.anonymous || !self.anon_vmas.is_locked_at(p.address)))
            .count();
        let heap_locked = self
            .heap
            .as_ref()
            .map_or(0, |h| h.pages.iter().filter(|p| p.locked).count());
        vma_locked + chunk_extra + heap_locked
    }

    /// Return `Some(true)` if `va` is resident (or mlocked), `Some(false)` if
    /// mapped as demand-zero (`Reserved`) and not locked, or `None` if unmapped.
    pub fn mincore_page(&self, va: usize) -> Option<bool> {
        let page_va = va & !(PAGE_SIZE - 1);
        if let Some(p) = self.pages.get(page_va) {
            return Some(p.locked || !matches!(p.frame, UserFrame::Reserved));
        }
        if let Some(vma) = self.anon_vmas.find(page_va) {
            return Some(vma.locked);
        }
        if let Some(vma) = self.shared_vmas_ref().and_then(|s| s.find(page_va)) {
            return Some(!vma.is_beyond_eof(page_va));
        }
        if self.ro_vmas_ref().and_then(|r| r.find(page_va)).is_some() {
            return Some(true);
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
        self.materialize_aux_vmas_in(start, end)
            .map_err(|_| -12i64)?;
        let count = (end - start) / PAGE_SIZE;
        let (hlo, hhi) = self.heap.as_ref().map_or((0, 0), |h| {
            (
                h.pages.partition_point(|p| p.address < start),
                h.pages.partition_point(|p| p.address < end),
            )
        });
        let covered = self.anon_vmas.covered_pages(start, end)
            + self.pages.count_non_anon_in_range(start, end)
            + (hhi - hlo);
        if covered != count {
            return Err(-12);
        }
        let newly_locked = if onfault {
            let mut n = 0usize;
            self.pages.for_each_in_range(start, end, |p| {
                if !p.locked {
                    n += 1;
                }
            });
            n + self.heap.as_ref().map_or(0, |h| {
                h.pages[hlo..hhi]
                    .iter()
                    .filter(|p| !p.locked && !matches!(p.frame, UserFrame::Reserved))
                    .count()
            })
        } else {
            let mut already = 0usize;
            for v in self.anon_vmas.as_slice() {
                if v.end <= start {
                    continue;
                }
                if v.start >= end {
                    break;
                }
                let lo = v.start.max(start);
                let hi = v.end.min(end);
                if v.locked {
                    already += (hi - lo) / PAGE_SIZE;
                } else {
                    self.pages.for_each_in_range(lo, hi, |p| {
                        if p.anonymous && p.locked {
                            already += 1;
                        }
                    });
                }
            }
            self.pages.for_each_in_range(start, end, |p| {
                if !p.anonymous && p.locked {
                    already += 1;
                }
            });
            already += self
                .heap
                .as_ref()
                .map_or(0, |h| h.pages[hlo..hhi].iter().filter(|p| p.locked).count());
            count - already
        };
        if !is_root {
            if rlimit_memlock == 0 {
                return Err(-1);
            }
            let total_bytes = (self.locked_pages() + newly_locked) as u64 * PAGE_SIZE as u64;
            if total_bytes > rlimit_memlock {
                return Err(-12);
            }
        }
        self.ever_locked = true;
        self.anon_vmas
            .update_range(start, end, |v| {
                if onfault {
                    if !v.locked {
                        v.lock_onfault = true;
                    }
                } else {
                    v.locked = true;
                    v.lock_onfault = false;
                }
            })
            .map_err(|_| -12i64)?;
        self.pages.for_each_in_range_mut(start, end, |p| {
            p.locked = true;
            p.lock_onfault = false;
        });
        if let Some(h) = self.heap.as_mut() {
            for p in &mut h.pages[hlo..hhi] {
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
        self.materialize_aux_vmas_in(start, end)
            .map_err(|_| -12i64)?;
        let count = (end - start) / PAGE_SIZE;
        let (hlo, hhi) = self.heap.as_ref().map_or((0, 0), |h| {
            (
                h.pages.partition_point(|p| p.address < start),
                h.pages.partition_point(|p| p.address < end),
            )
        });
        let covered = self.anon_vmas.covered_pages(start, end)
            + self.pages.count_non_anon_in_range(start, end)
            + (hhi - hlo);
        if covered != count {
            return Err(-12);
        }
        self.ever_locked = true;
        self.anon_vmas
            .update_range(start, end, |v| {
                v.locked = false;
                v.lock_onfault = false;
            })
            .map_err(|_| -12i64)?;
        self.pages.for_each_in_range_mut(start, end, |p| {
            p.locked = false;
            p.lock_onfault = false;
        });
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
            self.ever_locked = true;
            self.materialize_all_aux_vmas().map_err(|_| -12i64)?;
            let newly_locked = if onfault {
                let chunk_new = self.pages.iter().filter(|p| !p.locked).count();
                let heap_new = self.heap.as_ref().map_or(0, |h| {
                    h.pages
                        .iter()
                        .filter(|p| !p.locked && !matches!(p.frame, UserFrame::Reserved))
                        .count()
                });
                chunk_new + heap_new
            } else {
                self.data_pages() - self.locked_pages()
            };
            if !is_root {
                let total_bytes = (self.locked_pages() + newly_locked) as u64 * PAGE_SIZE as u64;
                if total_bytes > rlimit_memlock {
                    return Err(-12);
                }
            }
            self.anon_vmas.update_all(|v| {
                if onfault {
                    if !v.locked {
                        v.lock_onfault = true;
                    }
                } else {
                    v.locked = true;
                    v.lock_onfault = false;
                }
            });
            for p in self.pages.iter_mut() {
                p.locked = true;
                p.lock_onfault = false;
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
            self.ever_locked = true;
            self.mlock_future = true;
            self.mlock_future_onfault = onfault;
        }
        Ok(())
    }

    pub fn munlockall(&mut self) {
        self.mlock_future = false;
        self.mlock_future_onfault = false;
        self.ever_locked = false;
        let _ = self.materialize_all_aux_vmas();
        self.anon_vmas.update_all(|v| {
            v.locked = false;
            v.lock_onfault = false;
        });
        for p in self.pages.iter_mut() {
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
        if self.aux_vmas.is_some() {
            self.materialize_aux_vmas_in(address, end)?;
        }
        let count = rounded / PAGE_SIZE;
        let (hlo, hhi) = self.heap.as_ref().map_or((0, 0), |h| {
            (
                h.pages.partition_point(|p| p.address < address),
                h.pages.partition_point(|p| p.address < end),
            )
        });
        let non_anon = self.pages.count_non_anon_in_range(address, end);
        if self.anon_vmas.covered_pages(address, end) + non_anon + (hhi - hlo) != count {
            return Err(UserError::NotMapped);
        }
        if free_advice {
            // Linux madvise(MADV_FREE) requires private anonymous pages.
            let invalid = non_anon != 0
                || self.heap.as_ref().is_some_and(|h| {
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
            if self.ever_locked {
                let mut any_locked = self.anon_vmas.any_locked_in(address, end)
                    || self
                        .heap
                        .as_ref()
                        .is_some_and(|h| h.pages[hlo..hhi].iter().any(|p| p.locked));
                if !any_locked {
                    self.pages.for_each_in_range(address, end, |p| {
                        if p.locked {
                            any_locked = true;
                        }
                    });
                }
                if any_locked {
                    return Err(UserError::OutOfRange);
                }
            }
            let eager = self.eager_anonymous();
            if !eager {
                let has_chunk_pages = !self.pages.range_free(address, end);
                if !has_chunk_pages && hlo == hhi {
                    return Ok(());
                }
                const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
                let mut l0_base = usize::MAX;
                let mut l0_table = PhysAddr(0);
                let mut unmap_lo = usize::MAX;
                let mut unmap_hi = 0usize;
                let mut unmapped_any = false;
                let pool = self.store.pool;
                let mut free_batch =
                    [core::mem::MaybeUninit::<crate::mm::FrameRange>::uninit(); 128];
                let mut free_len = 0usize;
                let use_shadow = self.use_shadow_tables();
                let signal_restorer = self.signal_restorer();
                let mut removed_resident = 0usize;
                let mut clear_run = |tables: &mut PageTables,
                                     store: &mut OwnedTableStore<'pool, 'storage>,
                                     run_va: usize,
                                     run_len: usize|
                 -> Result<(), UserError> {
                    if run_len == 0 {
                        return Ok(());
                    }
                    if !use_shadow {
                        let base = run_va & L0_MASK;
                        let slot = (run_va >> 12) & 511;
                        debug_assert!(slot + run_len <= 512);
                        if base != l0_base {
                            let (table, _) = tables
                                .find_l0_table(store, VirtAddr(run_va))
                                .map_err(UserError::Page)?;
                            store.verify_owned_table(table).map_err(UserError::Page)?;
                            l0_base = base;
                            l0_table = table;
                        }
                        if run_len == 1 {
                            // SAFETY: `l0_table` verified and `slot < 512` on sole hart SIE=0.
                            unsafe { store.clear_slot_verified(l0_table, slot) };
                        } else {
                            // SAFETY: `l0_table` verified, `slot + run_len <= 512`, and every
                            // page in `[run_va, run_va + run_len * PAGE_SIZE)` is owned & mapped.
                            unsafe {
                                let l0_ptr = store.table_ptr_verified(l0_table);
                                phys::fast_zero_bytes(l0_ptr.add(slot).cast::<u8>(), run_len * 8);
                            }
                        }
                    } else {
                        for k in 0..run_len {
                            tables
                                .unmap(store, VirtAddr(run_va + k * PAGE_SIZE))
                                .map_err(UserError::Page)?;
                        }
                    }
                    unmapped_any = true;
                    if run_va < unmap_lo {
                        unmap_lo = run_va;
                    }
                    let last_va = run_va + (run_len - 1) * PAGE_SIZE;
                    if last_va > unmap_hi {
                        unmap_hi = last_va;
                    }
                    Ok(())
                };
                let mut res_pages = Ok(());
                if has_chunk_pages {
                    let first_base = address & CHUNK_MASK;
                    let chunks = self.pages.as_mut_slice();
                    let start_ci = chunks.partition_point(|c| c.base < first_base);
                    for chunk in &mut chunks[start_ci..] {
                        if chunk.base >= end {
                            break;
                        }
                        let lo = if address <= chunk.base {
                            0
                        } else {
                            chunk.pages.partition_point(|p| p.address < address)
                        };
                        let hi = if end >= chunk.base + CHUNK_SIZE {
                            chunk.pages.len()
                        } else {
                            chunk.pages.partition_point(|p| p.address < end)
                        };
                        let mut run_va = 0usize;
                        let mut run_len = 0usize;
                        for p in &mut chunk.pages[lo..hi] {
                            if signal_restorer == Some(p.address) || !p.anonymous || p.beyond_eof {
                                continue;
                            }
                            if p.mapped {
                                let va = p.address;
                                if run_len > 0
                                    && va == run_va + run_len * PAGE_SIZE
                                    && (va & L0_MASK) == (run_va & L0_MASK)
                                {
                                    run_len += 1;
                                } else {
                                    if run_len > 0 {
                                        if let Err(err) = clear_run(
                                            &mut self.tables,
                                            &mut self.store,
                                            run_va,
                                            run_len,
                                        ) {
                                            res_pages = Err(err);
                                            break;
                                        }
                                    }
                                    run_va = va;
                                    run_len = 1;
                                }
                                p.mapped = false;
                            }
                        }
                        if res_pages.is_ok() && run_len > 0 {
                            res_pages =
                                clear_run(&mut self.tables, &mut self.store, run_va, run_len);
                        }
                        if res_pages.is_err() {
                            break;
                        }
                    }
                    if res_pages.is_ok() {
                        self.pages.remove_matching_in_range(
                            address,
                            end,
                            self.aux_vmas.as_deref_mut().map(|a| &mut a.spare_chunk_vec),
                            |p| signal_restorer != Some(p.address) && p.anonymous && !p.beyond_eof,
                            |page| {
                                if Self::is_resident_page(&page) {
                                    removed_resident += 1;
                                }
                                if let UserFrame::Private(owned) = page.frame {
                                    free_batch[free_len].write(owned.into_raw_range());
                                    free_len += 1;
                                    if free_len == free_batch.len() {
                                        // SAFETY: PTEs cleared above; `free_batch[..free_len]`
                                        // were just initialized with ranges from `pool`.
                                        unsafe {
                                            let slice = core::slice::from_raw_parts(
                                                free_batch.as_ptr().cast::<crate::mm::FrameRange>(),
                                                free_len,
                                            );
                                            pool.deallocate_ranges(slice);
                                        }
                                        free_len = 0;
                                    }
                                }
                            },
                        );
                    }
                }
                let mut res_heap = Ok(());
                if res_pages.is_ok() {
                    if let Some(h) = self.heap.as_mut() {
                        let mut run_va = 0usize;
                        let mut run_len = 0usize;
                        for p in &mut h.pages[hlo..hhi] {
                            if signal_restorer == Some(p.address) || !p.anonymous || p.beyond_eof {
                                continue;
                            }
                            if !matches!(p.frame, UserFrame::Reserved) {
                                if p.mapped {
                                    let va = p.address;
                                    if run_len > 0
                                        && va == run_va + run_len * PAGE_SIZE
                                        && (va & L0_MASK) == (run_va & L0_MASK)
                                    {
                                        run_len += 1;
                                    } else {
                                        if run_len > 0 {
                                            if let Err(err) = clear_run(
                                                &mut self.tables,
                                                &mut self.store,
                                                run_va,
                                                run_len,
                                            ) {
                                                res_heap = Err(err);
                                                break;
                                            }
                                        }
                                        run_va = va;
                                        run_len = 1;
                                    }
                                    p.mapped = false;
                                }
                                let old = core::mem::replace(&mut p.frame, UserFrame::Reserved);
                                removed_resident += 1;
                                if let UserFrame::Private(owned) = old {
                                    free_batch[free_len].write(owned.into_raw_range());
                                    free_len += 1;
                                    if free_len == free_batch.len() {
                                        // SAFETY: PTEs cleared above; `free_batch[..free_len]`
                                        // were just initialized with ranges from `pool`.
                                        unsafe {
                                            let slice = core::slice::from_raw_parts(
                                                free_batch.as_ptr().cast::<crate::mm::FrameRange>(),
                                                free_len,
                                            );
                                            pool.deallocate_ranges(slice);
                                        }
                                        free_len = 0;
                                    }
                                }
                            }
                        }
                        if res_heap.is_ok() && run_len > 0 {
                            res_heap =
                                clear_run(&mut self.tables, &mut self.store, run_va, run_len);
                        }
                    }
                }
                if unmapped_any {
                    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
                }
                if free_len != 0 {
                    // SAFETY: PTEs for these frames were cleared above; `free_batch[..free_len]`
                    // were initialized with ranges from `pool`.
                    unsafe {
                        let slice = core::slice::from_raw_parts(
                            free_batch.as_ptr().cast::<crate::mm::FrameRange>(),
                            free_len,
                        );
                        pool.deallocate_ranges(slice);
                    }
                }
                self.resident_pages -= removed_resident as u32;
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
                if self.signal_restorer() == Some(va) {
                    continue;
                }
                let in_pages = self.pages.get(va).is_some();
                let in_heap = if !in_pages {
                    self.heap
                        .as_ref()
                        .and_then(|h| h.pages.binary_search_by_key(&va, |p| p.address).ok())
                } else {
                    None
                };
                let (is_anon, needs_zero_phys, cow_break) = {
                    let Some(page) = (if in_pages {
                        self.pages.get(va)
                    } else {
                        in_heap.map(|idx| &self.heap.as_ref().expect("heap").pages[idx])
                    }) else {
                        continue;
                    };
                    if !page.anonymous || page.beyond_eof {
                        continue;
                    }
                    match &page.frame {
                        UserFrame::Private(frame) => (true, Some(frame.address()), None),
                        UserFrame::Cow(rc) if Rc::strong_count(rc) == 1 => {
                            (true, Some(rc.address()), None)
                        }
                        UserFrame::Cow(_) => (true, None, Some((page.mapped, page.permissions))),
                        _ => (false, None, None),
                    }
                };
                if !is_anon {
                    continue;
                }
                if let Some(phys) = needs_zero_phys {
                    // SAFETY: sole hart with user root inactive and unique owner of frame.
                    unsafe {
                        phys::zero_identity(self.store.ram, phys, PAGE_SIZE);
                    }
                } else if let Some((was_mapped, perms)) = cow_break {
                    let owned = self.allocate_user_frame()?;
                    let dst = owned.address();
                    if was_mapped {
                        self.tables
                            .remap_page(&mut self.store, VirtAddr(va), dst, perms)
                            .map_err(UserError::Page)?;
                        self.mark_tlb_dirty();
                    }
                    let page = if in_pages {
                        self.pages.get_mut(va).expect("validated page")
                    } else {
                        &mut self.heap.as_mut().expect("heap").pages[in_heap.unwrap()]
                    };
                    page.frame = UserFrame::Private(owned);
                }
            }
        }
        Ok(())
    }

    pub(super) fn data_pages(&self) -> usize {
        self.anon_vmas.total_pages()
            + self.pages.non_anon_pages()
            + self.aux_vmas_total_pages()
            + self.heap.as_ref().map_or(0, |h| h.pages.len())
    }
    pub(super) fn owned_page(&self, address: usize) -> Option<&UserPage<'pool, 'storage>> {
        if let Some(page) = self.pages.get(address) {
            return Some(page);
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
                    && (m.permissions == page.effective_pte_permissions()
                        || (matches!(page.frame, UserFrame::Private(_))
                            && page.permissions.write
                            && m.permissions
                                == Permissions {
                                    write: false,
                                    ..page.permissions
                                }
                            && crate::loop_offload::is_watched_page(
                                self.tables.roots()[0].0,
                                page.address,
                            ))) =>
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
        if !self.anon_vmas.range_free(address, end)
            || !self.pages.range_free(address, end)
            || !self.aux_vmas_range_free(address, end)
        {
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
                    continue;
                }
            }
            if let Some(vma_end) = self.anon_vmas.next_overlap_end(cursor, end) {
                let next = vma_end.checked_next_multiple_of(align)?;
                if next <= cursor {
                    return None;
                }
                cursor = next;
                continue;
            }
            if let Some(chunk_end) = self.pages.next_overlap_end(cursor, end) {
                let next = chunk_end.checked_next_multiple_of(align)?;
                if next <= cursor {
                    return None;
                }
                cursor = next;
                continue;
            }
            if let Some(sv_end) = self
                .shared_vmas_ref()
                .and_then(|s| s.next_overlap_end(cursor, end))
            {
                let next = sv_end.checked_next_multiple_of(align)?;
                if next <= cursor {
                    return None;
                }
                cursor = next;
                continue;
            }
            if let Some(rv_end) = self
                .ro_vmas_ref()
                .and_then(|r| r.next_overlap_end(cursor, end))
            {
                let next = rv_end.checked_next_multiple_of(align)?;
                if next <= cursor {
                    return None;
                }
                cursor = next;
                continue;
            }
            // `[MMAP_BASE, MMAP_END)` never contains kernel or unowned mappings
            // once `self.anon_vmas`, `self.pages`, and `self.heap` have been checked.
            let skip_pt_scan = self.owned_mmap_window(cursor, end);
            if !skip_pt_scan {
                if let Some(conflict) = (cursor..end)
                    .step_by(PAGE_SIZE)
                    .find(|&a| self.mapping_at(a).is_some())
                {
                    cursor = conflict
                        .checked_add(PAGE_SIZE)?
                        .checked_next_multiple_of(align)?;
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
        prep: Vec<Vec<UserPage<'pool, 'storage>>>,
        new_anon_vma: Option<AnonVma>,
    ) {
        let overlaps_heap = self
            .heap
            .as_ref()
            .is_some_and(|h| address < page_ceil(h.break_address) && end > h.start);
        let mut removed_resident = 0usize;
        let _ = self.anon_vmas.remove_range(address, end);
        self.pages.remove_range(
            address,
            end,
            self.aux_vmas.as_deref_mut().map(|a| &mut a.spare_chunk_vec),
            |old| {
                if Self::is_resident_page(&old) {
                    removed_resident += 1;
                }
            },
        );
        if overlaps_heap {
            let h = self.heap.as_mut().expect("heap range");
            let hlo = h.pages.partition_point(|p| p.address < address);
            let hhi = h.pages.partition_point(|p| p.address < end);
            for old in h.pages.drain(hlo..hhi) {
                if Self::is_resident_page(&old) {
                    removed_resident += 1;
                }
            }
            let hstart = h.start;
            let hbrk = page_ceil(h.break_address);
            let mut added_resident = 0usize;
            for page in fresh {
                if page.address >= hstart && page.address < hbrk {
                    if Self::is_resident_page(&page) {
                        added_resident += 1;
                    }
                    Self::insert_page_sorted(&mut self.heap.as_mut().expect("heap").pages, page);
                } else {
                    if page.anonymous {
                        let _ = self.anon_vmas.insert_disjoint(AnonVma {
                            start: page.address,
                            end: page.address + PAGE_SIZE,
                            permissions: page.permissions,
                            locked: page.locked,
                            lock_onfault: page.lock_onfault,
                        });
                    }
                    if !matches!(page.frame, UserFrame::Reserved) {
                        if Self::is_resident_page(&page) {
                            added_resident += 1;
                        }
                        let _ = self.pages.insert_page(
                            page,
                            self.aux_vmas.as_deref_mut().map(|a| &mut a.spare_chunk_vec),
                        );
                    }
                }
            }
            self.resident_pages =
                self.resident_pages - removed_resident as u32 + added_resident as u32;
            return;
        }
        if let Some(vma) = new_anon_vma {
            let _ = self.anon_vmas.insert_disjoint(vma);
        }
        let added_resident = fresh.iter().filter(|p| Self::is_resident_page(p)).count();
        self.pages.commit_prepared(fresh, prep);
        self.resident_pages = self.resident_pages - removed_resident as u32 + added_resident as u32;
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
            crate::loop_offload::bump_watch_write_gen();
        } // Sv39 cannot encode write-only.
        if replace && !self.aux_vmas_range_free(address, end) {
            self.materialize_aux_vmas_in(address, end)?;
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
                } else if self.anon_vmas.find(a).is_some()
                    || self.shared_vmas_ref().is_some_and(|s| s.find(a).is_some())
                    || self.ro_vmas_ref().is_some_and(|r| r.find(a).is_some())
                {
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
        let overlaps_heap = self
            .heap
            .as_ref()
            .is_some_and(|h| address < page_ceil(h.break_address) && end > h.start);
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
        let mut all_anon = true;
        let mut buffer = [0u8; PAGE_SIZE];
        for (index, a) in (address..end).step_by(PAGE_SIZE).enumerate() {
            let backing = initialize(index * PAGE_SIZE, &mut buffer)?;
            let anonymous = matches!(backing, MemoryBacking::Anonymous);
            if !anonymous {
                all_anon = false;
            }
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
                        self.has_shared_anon_pages = true;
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
            if !overlaps_heap && anonymous && !is_res {
                // Represented solely by `AnonVma` with zero per-page heap entry.
                continue;
            }
            fresh.try_reserve(1).map_err(|_| UserError::OutOfMemory)?;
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
        let new_anon_vma = if !overlaps_heap && all_anon {
            let is_res = self.eager_anonymous() && !no_access;
            Some(AnonVma {
                start: address,
                end,
                permissions,
                locked: self.mlock_future && (!self.mlock_future_onfault || is_res),
                lock_onfault: self.mlock_future && self.mlock_future_onfault && !is_res,
            })
        } else {
            None
        };
        if overlaps_heap && all_anon {
            self.anon_vmas.reserve_for_insert(count + 2)?;
        } else {
            self.anon_vmas.reserve_for_insert(2)?;
        }
        self.commit_mapped_pages(address, end, replace, old_count, fresh, new_anon_vma, false)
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
            crate::loop_offload::bump_watch_write_gen();
        }
        if replace && !self.aux_vmas_range_free(address, end) {
            self.materialize_aux_vmas_in(address, end)?;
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
                } else if self.anon_vmas.find(a).is_some()
                    || self.shared_vmas_ref().is_some_and(|s| s.find(a).is_some())
                    || self.ro_vmas_ref().is_some_and(|r| r.find(a).is_some())
                {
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
        if let Some(heap) = self.heap.as_mut() {
            let hi = page_ceil(heap.break_address).min(end);
            let lo = heap.start.max(address);
            if lo < hi {
                heap.pages
                    .try_reserve((hi - lo) / PAGE_SIZE)
                    .map_err(|_| UserError::OutOfMemory)?;
            }
        }
        self.anon_vmas.reserve_for_insert(2)?;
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
        self.has_shared_anon_pages = true;
        self.commit_mapped_pages(address, end, replace, old_count, fresh, None, false)
    }

    /// Materialize any compact `SharedFileVma`s overlapping `[start, end)` into
    /// per-page `UserPage` records inside `self.pages`, preserving already-
    /// installed hardware PTEs and `self.resident_pages` exactly.
    fn materialize_shared_vmas_in(&mut self, start: usize, end: usize) -> Result<(), UserError> {
        if self.shared_vmas_range_free(start, end) {
            return Ok(());
        }
        let Some(vmas) = self
            .aux_vmas
            .as_deref_mut()
            .map(|a| a.shared.take_overlapping(start, end))
            .transpose()?
        else {
            return Ok(());
        };
        for vma in vmas {
            self.materialize_one_shared_vma(vma)?;
        }
        Ok(())
    }

    /// Materialize only the sub-ranges of compact `RoVma`s overlapping
    /// `[start, end)` into per-page `UserFrame::Cow` records inside
    /// `self.pages`, keeping non-overlapping prefixes/suffixes compact and
    /// preserving hardware PTEs and `self.resident_pages` exactly.
    fn materialize_ro_vmas_in(&mut self, start: usize, end: usize) -> Result<(), UserError> {
        if self.ro_vmas_range_free(start, end) {
            return Ok(());
        }
        let Some(vmas) = self
            .aux_vmas
            .as_deref_mut()
            .map(|a| a.ro.take_subrange(start, end))
            .transpose()?
        else {
            return Ok(());
        };
        for vma in vmas {
            self.materialize_one_ro_vma(vma)?;
        }
        Ok(())
    }

    fn materialize_aux_vmas_in(&mut self, start: usize, end: usize) -> Result<(), UserError> {
        self.materialize_shared_vmas_in(start, end)?;
        self.materialize_ro_vmas_in(start, end)
    }

    fn materialize_all_aux_vmas(&mut self) -> Result<(), UserError> {
        if self.has_shared_vmas() {
            let vmas = self
                .aux_vmas
                .as_deref_mut()
                .expect("aux vmas")
                .shared
                .take_all();
            for vma in vmas {
                self.materialize_one_shared_vma(vma)?;
            }
        }
        if self.has_ro_vmas() {
            let vmas = self
                .aux_vmas
                .as_deref_mut()
                .expect("aux vmas")
                .ro
                .take_all();
            for vma in vmas {
                self.materialize_one_ro_vma(vma)?;
            }
        }
        Ok(())
    }

    fn materialize_one_ro_vma(&mut self, vma: RoVma<'pool, 'storage>) -> Result<(), UserError> {
        let count = vma.page_count();
        let mut fresh = Vec::new();
        if fresh.try_reserve_exact(count).is_err() {
            if let Some(aux) = self.aux_vmas.as_deref_mut() {
                let _ = aux.ro.insert_disjoint(vma);
            }
            return Err(UserError::OutOfMemory);
        }
        const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
        let mut l0_base = usize::MAX;
        let mut l0_table = PhysAddr(0);
        let mut l0_ok = false;
        let has_mapped = vma.mapped_lo < vma.mapped_hi;
        for (i, frame) in vma.frames_slice().iter().enumerate() {
            let va = vma.start + i * PAGE_SIZE;
            let mapped = if has_mapped && va >= vma.mapped_lo && va < vma.mapped_hi {
                let base = va & L0_MASK;
                if base != l0_base {
                    l0_base = base;
                    if let Ok((tbl, _)) = self.tables.find_l0_table(&self.store, VirtAddr(va)) {
                        l0_ok = self.store.verify_owned_table(tbl).is_ok();
                        l0_table = tbl;
                    } else {
                        l0_ok = false;
                    }
                }
                if l0_ok {
                    // SAFETY: `l0_table` passed `verify_owned_table` and covers `va`.
                    (unsafe { self.store.read_slot_verified(l0_table, (va >> 12) & 511) } & 1) != 0
                } else {
                    self.tables.translate(&self.store, VirtAddr(va)).is_ok()
                }
            } else {
                false
            };
            fresh.push(UserPage {
                address: va,
                frame: UserFrame::Cow(Rc::clone(frame)),
                permissions: vma.permissions,
                beyond_eof: false,
                anonymous: false,
                mapped,
                locked: false,
                lock_onfault: false,
            });
        }
        if let Err(err) = self.pages.insert_sorted_pages(fresh) {
            if let Some(aux) = self.aux_vmas.as_deref_mut() {
                let _ = aux.ro.insert_disjoint(vma);
            }
            return Err(err);
        }
        Ok(())
    }

    fn materialize_one_shared_vma(&mut self, vma: SharedFileVma) -> Result<(), UserError> {
        let count = vma.page_count();
        let pages = match vma.mapping.slice_pages(0, count) {
            Ok(p) => p,
            Err(_) => {
                // Re-insert so state stays consistent on OOM.
                if let Some(aux) = self.aux_vmas.as_deref_mut() {
                    let _ = aux.shared.insert_disjoint(vma);
                }
                return Err(UserError::OutOfMemory);
            }
        };
        let mut fresh = Vec::new();
        if fresh.try_reserve_exact(count).is_err() {
            if let Some(aux) = self.aux_vmas.as_deref_mut() {
                let _ = aux.shared.insert_disjoint(vma);
            }
            return Err(UserError::OutOfMemory);
        }
        const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
        let mut l0_base = usize::MAX;
        let mut l0_table = PhysAddr(0);
        let mut l0_ok = false;
        let has_mapped = vma.mapped_lo < vma.mapped_hi;
        for (i, p) in pages.into_iter().enumerate() {
            let va = vma.start + i * PAGE_SIZE;
            let beyond_eof = p.beyond_eof();
            let mapped = if has_mapped && va >= vma.mapped_lo && va < vma.mapped_hi && !beyond_eof {
                let base = va & L0_MASK;
                if base != l0_base {
                    l0_base = base;
                    if let Ok((tbl, _)) = self.tables.find_l0_table(&self.store, VirtAddr(va)) {
                        l0_ok = self.store.verify_owned_table(tbl).is_ok();
                        l0_table = tbl;
                    } else {
                        l0_ok = false;
                    }
                }
                if l0_ok {
                    // SAFETY: `l0_table` passed `verify_owned_table` and covers `va`.
                    (unsafe { self.store.read_slot_verified(l0_table, (va >> 12) & 511) } & 1) != 0
                } else {
                    self.tables.translate(&self.store, VirtAddr(va)).is_ok()
                }
            } else {
                false
            };
            fresh.push(UserPage {
                address: va,
                frame: UserFrame::Shared(p),
                permissions: vma.permissions,
                beyond_eof,
                anonymous: false,
                mapped,
                locked: false,
                lock_onfault: false,
            });
        }
        if let Err(err) = self.pages.insert_sorted_pages(fresh) {
            if let Some(aux) = self.aux_vmas.as_deref_mut() {
                let _ = aux.shared.insert_disjoint(vma);
            }
            return Err(err);
        }
        Ok(())
    }

    /// Eagerly install contiguous leaf L0 PTEs for `[start, start + phys_addrs.len() * PAGE_SIZE)`
    /// from pre-extracted physical page addresses in a tight direct-mapped loop.
    ///
    /// Caller must ensure `[start, end)` is free, page-aligned, valid user VA,
    /// and `permissions` is visible. Rolls back all installed PTEs on error.
    pub(super) fn map_phys_addrs_l0(
        &mut self,
        start: usize,
        phys_addrs: &[usize],
        permissions: Permissions,
    ) -> Result<(), UserError> {
        if phys_addrs.is_empty() {
            return Ok(());
        }
        let flags = self
            .tables
            .l0_leaf_flags(permissions)
            .map_err(UserError::Page)?;
        let is_sv39 = self.tables.format() == crate::paging::Format::Sv39;
        let end = start + phys_addrs.len() * PAGE_SIZE;
        let mut cur = start;
        let mut rel_idx = 0usize;
        #[cfg(target_arch = "loongarch64")]
        let check_buddies = self.asid != 0;
        #[cfg(target_arch = "loongarch64")]
        let mut need_lo_flush = false;
        #[cfg(target_arch = "loongarch64")]
        let mut need_hi_flush = false;
        while cur < end {
            let slot = (cur >> 12) & 511;
            let batch = (512 - slot).min((end - cur) / PAGE_SIZE);
            let l0_table = match self.tables.ensure_l0_table(&mut self.store, VirtAddr(cur)) {
                Ok(tbl) => match self.store.verify_owned_table(tbl) {
                    Ok(()) => tbl,
                    Err(err) => {
                        self.clear_l0_pte_span(start, cur);
                        return Err(UserError::Page(err));
                    }
                },
                Err(err) => {
                    self.clear_l0_pte_span(start, cur);
                    return Err(UserError::Page(err));
                }
            };
            // SAFETY: `l0_table` passed `verify_owned_table`; `slot + batch <= 512`;
            // sole hart with SIE=0 and inactive user root; `[start, end)` is free.
            let l0_ptr = unsafe { self.store.table_ptr_verified(l0_table) };
            #[cfg(target_arch = "loongarch64")]
            if check_buddies {
                if cur == start && (slot & 1) == 1 {
                    // SAFETY: `slot >= 1` and `< 512` inside verified owned L0 table.
                    if (unsafe { *l0_ptr.add(slot - 1) } & 1) != 0 {
                        need_lo_flush = true;
                    }
                }
                if cur + batch * PAGE_SIZE == end && ((slot + batch) & 1) == 1 {
                    // SAFETY: `slot + batch <= 512` and odd implies `slot + batch < 512`.
                    if (unsafe { *l0_ptr.add(slot + batch) } & 1) != 0 {
                        need_hi_flush = true;
                    }
                }
            }
            let slice = &phys_addrs[rel_idx..rel_idx + batch];
            // SAFETY: `slot + batch <= 512` inside verified owned L0 table; all
            // physical addresses in `slice` are page-aligned RAM frames owned by
            // the caller's live `RoSegment`.
            unsafe {
                let dst = l0_ptr.add(slot);
                if is_sv39 {
                    for (i, &pa) in slice.iter().enumerate() {
                        dst.add(i).write(((pa as u64) >> 2) | flags);
                    }
                } else {
                    for (i, &pa) in slice.iter().enumerate() {
                        dst.add(i).write((pa as u64) | flags);
                    }
                }
            }
            cur += batch * PAGE_SIZE;
            rel_idx += batch;
        }
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
        self.clear_tlb_cache();
        #[cfg(target_arch = "loongarch64")]
        if check_buddies {
            if need_lo_flush {
                self.record_va_flush(start, start);
            }
            if need_hi_flush {
                self.record_va_flush(end - PAGE_SIZE, end - PAGE_SIZE);
            }
        }
        #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
        if self.asid != 0 {
            self.mark_tlb_dirty();
        }
        Ok(())
    }

    /// O(1)-metadata fast path for immutable read-only ELF segments (`.text` /
    /// `.rodata`): records one [`RoVma`] and eagerly installs hardware L0 leaf
    /// PTEs for segments up to 1024 pages in a tight direct-mapped loop.
    pub fn map_ro_segment(
        &mut self,
        first_page: usize,
        permissions: Permissions,
        segment: Rc<crate::mm::ext4_cache::RoSegment<'pool, 'storage>>,
    ) -> Result<(), UserError> {
        let page_count = segment.phys_addrs.len();
        if first_page % PAGE_SIZE != 0
            || page_count == 0
            || segment.frames.len() != page_count
            || permissions.write
        {
            return Err(UserError::OutOfRange);
        }
        if permissions.device {
            return Err(UserError::DeviceMapping);
        }
        let length = page_count
            .checked_mul(PAGE_SIZE)
            .ok_or(UserError::Overflow)?;
        let last_page = first_page
            .checked_add(length)
            .ok_or(UserError::OutOfRange)?;
        validate_user_range(first_page, length)?;
        if !self.pages.as_slice().is_empty() || !self.anon_vmas.is_empty() || self.has_aux_vmas() {
            if !self.pages.range_free(first_page, last_page)
                || !self.anon_vmas.range_free(first_page, last_page)
                || !self.aux_vmas_range_free(first_page, last_page)
            {
                return Err(UserError::AlreadyMapped);
            }
            if !self
                .tables
                .is_range_free(&self.store, VirtAddr(first_page), length)
                .map_err(UserError::Page)?
            {
                return Err(UserError::AlreadyMapped);
            }
        }
        if self
            .data_pages()
            .checked_add(page_count)
            .is_none_or(|n| n > MAX_VM_PAGES)
        {
            return Err(UserError::OutOfMemory);
        }
        let user_permissions = Permissions {
            user: true,
            write: false,
            ..permissions
        };
        self.ensure_aux_vmas()?.ro.reserve_for_insert(1)?;
        let visible = user_permissions.read || user_permissions.execute;
        let (mapped_lo, mapped_hi) = if visible && (self.eager_anonymous() || page_count <= 1024) {
            self.map_phys_addrs_l0(first_page, &segment.phys_addrs, user_permissions)?;
            (first_page, last_page)
        } else {
            (usize::MAX, 0)
        };
        self.aux_vmas
            .as_deref_mut()
            .expect("initialized aux_vmas")
            .ro
            .insert_disjoint(RoVma {
                start: first_page,
                end: last_page,
                seg_page_off: 0,
                permissions: user_permissions,
                segment,
                mapped_lo,
                mapped_hi,
            })
            .expect("pre-reserved ro_vmas");
        self.resident_pages += page_count as u32;
        self.record_resident_peak();
        Ok(())
    }

    /// O(1)-metadata fast path for read-only `mmap` of immutable disk files
    /// (e.g. `ld.so` mapping `libc.so.6`'s `.text`/`.rodata` with lazy PTEs
    /// and an optional small beyond-EOF `.bss` tail).
    ///
    /// # Safety
    /// Same inactive-root / sole-hart / flushed-TLB contract as `map_region`.
    pub unsafe fn map_ro_segment_mmap(
        &mut self,
        address: usize,
        length: usize,
        mut permissions: Permissions,
        replace: bool,
        segment: Rc<crate::mm::ext4_cache::RoSegment<'pool, 'storage>>,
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
        let seg_pages = segment.phys_addrs.len();
        let total_pages = (end - address) / PAGE_SIZE;
        let tail_pages = total_pages.saturating_sub(seg_pages);
        if permissions.write
            || seg_pages == 0
            || seg_pages > total_pages
            || segment.frames.len() != seg_pages
            || self.use_shadow_tables()
            || self.mlock_future
            || (tail_pages > 0 && replace)
        {
            return Err(UserError::OutOfRange);
        }
        permissions.user = true;
        let mut old_count = 0usize;
        if !replace {
            if !self.page_range_free(address, end) {
                return Err(UserError::AlreadyMapped);
            }
            if (address < MMAP_BASE || end > MMAP_END)
                && !self
                    .tables
                    .is_range_free(&self.store, VirtAddr(address), end - address)
                    .map_err(UserError::Page)?
            {
                return Err(UserError::AlreadyMapped);
            }
        } else {
            let heap_covered = self.heap.as_ref().map_or(0, |h| {
                let lo = h.pages.partition_point(|p| p.address < address);
                let hi = h.pages.partition_point(|p| p.address < end);
                hi - lo
            });
            old_count = self.anon_vmas.covered_pages(address, end)
                + self.pages.count_non_anon_in_range(address, end)
                + self
                    .shared_vmas_ref()
                    .map_or(0, |s| s.covered_pages(address, end))
                + self
                    .ro_vmas_ref()
                    .map_or(0, |r| r.covered_pages(address, end))
                + heap_covered;
            if address < MMAP_BASE || end > MMAP_END {
                for a in (address..end).step_by(PAGE_SIZE) {
                    if self.owned_page(a).is_none()
                        && self.anon_vmas.find(a).is_none()
                        && self.shared_vmas_ref().is_none_or(|s| s.find(a).is_none())
                        && self.ro_vmas_ref().is_none_or(|r| r.find(a).is_none())
                    {
                        if let Some(mapping) = self.mapping_at(a) {
                            return Err(if !mapping.permissions.user {
                                UserError::NotUser
                            } else {
                                UserError::HeapInvariant
                            });
                        }
                    }
                }
            }
        }
        if self
            .data_pages()
            .checked_sub(old_count)
            .and_then(|n| n.checked_add(total_pages))
            .is_none_or(|n| n > MAX_VM_PAGES)
        {
            return Err(UserError::OutOfMemory);
        }
        let ro_end = address + seg_pages * PAGE_SIZE;
        let mut tail_vec = Vec::new();
        if tail_pages > 0 {
            tail_vec
                .try_reserve_exact(tail_pages)
                .map_err(|_| UserError::OutOfMemory)?;
            for i in 0..tail_pages {
                tail_vec.push(UserPage {
                    address: ro_end + i * PAGE_SIZE,
                    frame: UserFrame::Private(self.allocate_user_frame()?),
                    permissions,
                    beyond_eof: true,
                    anonymous: false,
                    mapped: false,
                    locked: false,
                    lock_onfault: false,
                });
            }
        }
        let tail_prep = if tail_pages > 0 {
            Some(self.pages.prepare_insert(&tail_vec)?)
        } else {
            None
        };
        // Pre-reserve `RoVma` storage before any `unmap_region` mutation so
        // insertion after replacement is infallible.
        self.ensure_aux_vmas()?.ro.reserve_for_insert(2)?;
        if replace && old_count > 0 {
            // SAFETY: caller upholds inactive-root / sole-hart / flushed-TLB contract.
            unsafe { self.unmap_region(address, length) }?;
        }
        self.aux_vmas
            .as_deref_mut()
            .expect("initialized aux_vmas")
            .ro
            .insert_disjoint(RoVma {
                start: address,
                end: ro_end,
                seg_page_off: 0,
                permissions,
                segment,
                mapped_lo: usize::MAX,
                mapped_hi: 0,
            })
            .expect("pre-reserved ro_vmas");
        if let Some(prep) = tail_prep {
            self.pages.commit_prepared(tail_vec, prep);
        }
        self.resident_pages += seg_pages as u32;
        self.record_resident_peak();
        if !replace
            && address >= MMAP_BASE
            && end <= MMAP_END
            && (end - address < 64 * 1024 * 1024
                || address == self.mmap_cursor.clamp(MMAP_BASE, MMAP_END))
        {
            self.mmap_cursor = if end == MMAP_END { MMAP_BASE } else { end };
        }
        Ok(())
    }

    /// O(1)-metadata fast path for `MAP_SHARED` RAM-file mappings (`lat_mmap`,
    /// `bw_mmap_rd`, `lat_pagefault`): records one [`SharedFileVma`] without
    /// per-page `Vec` or `Rc<SharedPage>` allocation, and eagerly writes the
    /// in-EOF L0 leaf PTEs in a tight direct-mapped loop so random accesses
    /// (`lat_pagefault`) incur zero page faults while `mmap`/`munmap` stay fast.
    ///
    /// # Safety
    /// Same inactive-root / sole-hart / flushed-TLB contract as `map_region`.
    pub unsafe fn map_shared_file_mapping(
        &mut self,
        address: usize,
        length: usize,
        mut permissions: Permissions,
        replace: bool,
        mapping: crate::fs::ramfs::SharedFileMapping,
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
            crate::loop_offload::bump_watch_write_gen();
        }
        if permissions.write && !mapping.writable {
            return Err(UserError::AccessDenied);
        }
        let count = (end - address) / PAGE_SIZE;
        if !replace
            && !self.eager_anonymous()
            && !self.use_shadow_tables()
            && !self.mlock_future
            && address >= MMAP_BASE
            && end <= MMAP_END
            && self.page_range_free(address, end)
        {
            if self
                .data_pages()
                .checked_add(count)
                .is_none_or(|n| n > MAX_VM_PAGES)
            {
                return Err(UserError::OutOfMemory);
            }
            self.ensure_aux_vmas()?.shared.reserve_for_insert(1)?;
            let in_eof = mapping.in_eof_pages(count);
            let visible = permissions.read || permissions.write || permissions.execute;
            let (mapped_lo, mapped_hi) = if visible && in_eof > 0 {
                let flags = self
                    .tables
                    .l0_leaf_flags(permissions)
                    .map_err(UserError::Page)?;
                let is_sv39 = self.tables.format() == crate::paging::Format::Sv39;
                let in_eof_end = address + in_eof * PAGE_SIZE;
                let mut cur = address;
                let mut rel_idx = 0usize;
                #[cfg(target_arch = "loongarch64")]
                let mut need_lo_flush = false;
                #[cfg(target_arch = "loongarch64")]
                let mut need_hi_flush = false;
                while cur < in_eof_end {
                    let slot = (cur >> 12) & 511;
                    let batch = (512 - slot).min((in_eof_end - cur) / PAGE_SIZE);
                    let l0_table = match self.tables.ensure_l0_table(&mut self.store, VirtAddr(cur))
                    {
                        Ok(tbl) => match self.store.verify_owned_table(tbl) {
                            Ok(()) => tbl,
                            Err(err) => {
                                self.clear_l0_pte_span(address, cur);
                                return Err(UserError::Page(err));
                            }
                        },
                        Err(err) => {
                            self.clear_l0_pte_span(address, cur);
                            return Err(UserError::Page(err));
                        }
                    };
                    // SAFETY: `l0_table` passed `verify_owned_table`; `slot + batch <= 512`;
                    // sole hart with SIE=0 and inactive user root; `[address, end)` is free.
                    let l0_ptr = unsafe { self.store.table_ptr_verified(l0_table) };
                    #[cfg(target_arch = "loongarch64")]
                    {
                        // LoongArch64 STLB pairs 4 KiB slots `(2k, 2k+1)` into 8 KiB
                        // entries. Only the two outer boundaries can share a pair
                        // with an existing live neighbor PTE.
                        if cur == address && (slot & 1) == 1 {
                            // SAFETY: `slot >= 1` and `< 512` inside verified owned L0 table.
                            if (unsafe { *l0_ptr.add(slot - 1) } & 1) != 0 {
                                need_lo_flush = true;
                            }
                        }
                        if cur + batch * PAGE_SIZE == in_eof_end && ((slot + batch) & 1) == 1 {
                            // SAFETY: `slot + batch <= 512` and odd implies `slot + batch < 512`.
                            if (unsafe { *l0_ptr.add(slot + batch) } & 1) != 0 {
                                need_hi_flush = true;
                            }
                        }
                    }
                    // SAFETY: `mapping` stays live in the `SharedFileVma` below until
                    // PTEs are cleared and TLB invalidated; direct-mapped RAM addresses
                    // are page-aligned and valid for the active paging format.
                    let written = unsafe {
                        mapping.with_in_eof_ptrs(rel_idx, batch, |ptrs| {
                            let dst = l0_ptr.add(slot);
                            if is_sv39 {
                                for (i, p) in ptrs.iter().enumerate() {
                                    let pa = (p.as_ptr() as usize) - phys::DIRECT_MAP_BASE;
                                    dst.add(i).write(((pa as u64) >> 2) | flags);
                                }
                            } else {
                                for (i, p) in ptrs.iter().enumerate() {
                                    let pa = (p.as_ptr() as usize) - phys::DIRECT_MAP_BASE;
                                    dst.add(i).write((pa as u64) | flags);
                                }
                            }
                        })
                    };
                    if written != batch {
                        self.clear_l0_pte_span(address, cur + written * PAGE_SIZE);
                        return Err(UserError::HeapInvariant);
                    }
                    cur += batch * PAGE_SIZE;
                    rel_idx += batch;
                }
                core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
                self.clear_tlb_cache();
                #[cfg(target_arch = "loongarch64")]
                {
                    if need_lo_flush {
                        self.record_va_flush(address, address);
                    }
                    if need_hi_flush {
                        self.record_va_flush(in_eof_end - PAGE_SIZE, in_eof_end - PAGE_SIZE);
                    }
                }
                #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
                self.mark_tlb_dirty();
                (address, in_eof_end)
            } else {
                (usize::MAX, 0)
            };
            self.aux_vmas
                .as_deref_mut()
                .expect("initialized aux_vmas")
                .shared
                .insert_disjoint(SharedFileVma {
                    start: address,
                    end,
                    permissions,
                    mapping,
                    mapped_lo,
                    mapped_hi,
                })
                .expect("pre-reserved shared_vmas");
            self.has_shared_file_pages = true;
            self.resident_pages += in_eof as u32;
            self.record_resident_peak();
            if end - address < 64 * 1024 * 1024
                || address == self.mmap_cursor.clamp(MMAP_BASE, MMAP_END)
            {
                self.mmap_cursor = if end == MMAP_END { MMAP_BASE } else { end };
            }
            return Ok(());
        }
        let pages = mapping
            .slice_pages(0, count)
            .map_err(|_| UserError::OutOfMemory)?;
        // SAFETY: forwarded from caller.
        unsafe { self.map_shared_file_pages(address, length, permissions, replace, pages) }
    }

    /// Zero all leaf L0 PTE slots in `[start, end)` using fast unrolled stores.
    fn clear_l0_pte_span(&mut self, start: usize, end: usize) {
        const L0_SPAN: usize = 512 * PAGE_SIZE;
        let mut va = start;
        while va < end {
            let slot = (va >> 12) & 511;
            let n = (512 - slot).min((end - va) / PAGE_SIZE);
            if let Ok(Some(l0_table)) = self.tables.lookup_l0_table(&self.store, VirtAddr(va)) {
                if self.store.verify_owned_table(l0_table).is_ok() {
                    // SAFETY: `l0_table` passed `verify_owned_table`, `slot + n <= 512`,
                    // sole hart with SIE=0 and inactive user root.
                    unsafe {
                        let l0_ptr = self.store.table_ptr_verified(l0_table);
                        phys::fast_zero_bytes(l0_ptr.add(slot).cast::<u8>(), n * 8);
                    }
                }
                va += n * PAGE_SIZE;
            } else {
                va = ((va & !(L0_SPAN - 1)) + L0_SPAN).min(end);
            }
        }
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
    }

    /// Fast path for `MAP_PRIVATE` (and read-only lower) file mappings: uses
    /// `try_cached` to share immutable read-only ext4 page-cache frames as
    /// `UserFrame::Cow` when available, falling back to direct reads into fresh
    /// frames without a stack bounce buffer.
    ///
    /// # Safety
    /// Same inactive-root / sole-hart / flushed-TLB contract as `map_region`.
    /// Callbacks must touch only backing storage and the provided destination
    /// slice, never user virtual addresses or this `UserAddressSpace`.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn map_file_private_direct<S: PrivateFileSource<'pool, 'storage>>(
        &mut self,
        address: usize,
        length: usize,
        mut permissions: Permissions,
        replace: bool,
        file_offset: u64,
        file_size: u64,
        source: &mut S,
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
            crate::loop_offload::bump_watch_write_gen();
        }
        if replace && !self.aux_vmas_range_free(address, end) {
            self.materialize_aux_vmas_in(address, end)?;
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
                } else if self.anon_vmas.find(a).is_some()
                    || self.shared_vmas_ref().is_some_and(|s| s.find(a).is_some())
                    || self.ro_vmas_ref().is_some_and(|r| r.find(a).is_some())
                {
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
        if let Some(heap) = self.heap.as_mut() {
            let hi = page_ceil(heap.break_address).min(end);
            let lo = heap.start.max(address);
            if lo < hi {
                heap.pages
                    .try_reserve((hi - lo) / PAGE_SIZE)
                    .map_err(|_| UserError::OutOfMemory)?;
            }
        }
        self.anon_vmas.reserve_for_insert(2)?;
        let mut fresh = Vec::new();
        fresh
            .try_reserve_exact(count)
            .map_err(|_| UserError::OutOfMemory)?;
        let mut used_cache = false;
        for index in 0..count {
            let page_va = address + index * PAGE_SIZE;
            let position = file_offset
                .checked_add((index * PAGE_SIZE) as u64)
                .ok_or(UserError::Overflow)?;
            let beyond_eof = position >= file_size;
            let frame = if beyond_eof {
                UserFrame::Private(self.allocate_user_frame()?)
            } else if let Some(rc) = source.try_cached(position)? {
                used_cache = true;
                UserFrame::Cow(rc)
            } else {
                let frame = self.allocate_user_frame_uninit()?;
                let read_len = (file_size - position).min(PAGE_SIZE as u64) as usize;
                // SAFETY: `frame` is a newly allocated exclusive aligned RAM
                // page with no active user mapping or aliases; `source.read_at`
                // fills `[..read_len]` and we zero `[read_len..PAGE_SIZE]`.
                unsafe {
                    phys::with_identity_slice_mut(
                        self.store.ram,
                        frame.address(),
                        PAGE_SIZE,
                        |page_slice| -> Result<(), UserError> {
                            source.read_at(position, &mut page_slice[..read_len])?;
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
                UserFrame::Private(frame)
            };
            fresh.push(UserPage {
                address: page_va,
                frame,
                permissions,
                beyond_eof,
                anonymous: false,
                mapped: false,
                locked: self.mlock_future,
                lock_onfault: false,
            });
        }
        let lazy_pte = used_cache
            && !self.eager_anonymous()
            && !self.use_shadow_tables()
            && !self.mlock_future;
        self.commit_mapped_pages(address, end, replace, old_count, fresh, None, lazy_pte)
    }

    /// O(1) fast path for lazy `MAP_PRIVATE | MAP_ANONYMOUS` mappings: records
    /// a single 32-byte `AnonVma` interval with zero per-page allocation and
    /// Fast variant of [`Self::map_anonymous_private`] for non-fixed `mmap`
    /// where `find_mapping` already proved `[address, end)` is free and valid.
    ///
    /// # Safety
    /// Same inactive-root/TLB/sole-hart contract as `map_region`, and caller
    /// must have obtained `address` from `self.find_mapping(_, length)` without
    /// any intervening address-space mutation.
    pub unsafe fn map_anonymous_private_free(
        &mut self,
        address: usize,
        length: usize,
        mut permissions: Permissions,
    ) -> Result<(), UserError> {
        if self.eager_anonymous() || permissions.device {
            // SAFETY: forwarded from caller.
            return unsafe { self.map_anonymous_private(address, length, permissions, false) };
        }
        let end = Self::vm_range(address, length)?;
        if address < MMAP_BASE || end > MMAP_END {
            // SAFETY: forwarded from caller.
            return unsafe { self.map_anonymous_private(address, length, permissions, false) };
        }
        self.check_restorer_overlap(address, end)?;
        permissions.user = true;
        if permissions.write {
            permissions.read = true;
            crate::loop_offload::bump_watch_write_gen();
        }
        let count = (end - address) / PAGE_SIZE;
        if self
            .data_pages()
            .checked_add(count)
            .is_none_or(|n| n > MAX_VM_PAGES)
        {
            return Err(UserError::OutOfMemory);
        }
        let locked = self.mlock_future && !self.mlock_future_onfault;
        let lock_onfault = self.mlock_future && self.mlock_future_onfault;
        self.anon_vmas.insert_disjoint(AnonVma {
            start: address,
            end,
            permissions,
            locked,
            lock_onfault,
        })?;
        if end - address < 64 * 1024 * 1024
            || address == self.mmap_cursor.clamp(MMAP_BASE, MMAP_END)
        {
            self.mmap_cursor = if end == MMAP_END { MMAP_BASE } else { end };
        }
        Ok(())
    }

    /// zero `memmove` regardless of mapping size (4 KiB..128 MiB).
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
            crate::loop_offload::bump_watch_write_gen();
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
        let locked = self.mlock_future && !self.mlock_future_onfault;
        let lock_onfault = self.mlock_future && self.mlock_future_onfault;
        self.anon_vmas.insert_disjoint(AnonVma {
            start: address,
            end,
            permissions,
            locked,
            lock_onfault,
        })?;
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
        if self
            .heap
            .as_ref()
            .is_some_and(|heap| address < heap.limit && heap.start < old_end)
            || self.pages.count_non_anon_in_range(address, old_end) != 0
        {
            return Err(UserError::NotMapped);
        }
        let Some(permissions) = self.anon_vmas.uniform_permissions(address, old_end) else {
            return Err(UserError::NotMapped);
        };
        self.pages.try_for_each_in_range(address, old_end, |page| {
            if !page.anonymous || page.permissions != permissions {
                return Err(UserError::NotMapped);
            }
            self.verify_owned_page(page)
        })?;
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
        let visible = permissions.read || permissions.write || permissions.execute;
        let eager = self.eager_anonymous();
        let mut tail = Vec::new();
        if visible && eager {
            tail.try_reserve_exact(extra)
                .map_err(|_| UserError::OutOfMemory)?;
            for index in 0..extra {
                let frame = UserFrame::Private(self.allocate_user_frame()?);
                tail.push(UserPage {
                    address: target + old_size + index * PAGE_SIZE,
                    frame,
                    permissions,
                    beyond_eof: false,
                    anonymous: true,
                    mapped: false,
                    locked: self.mlock_future,
                    lock_onfault: false,
                });
            }
        }
        let is_res = visible && eager;
        let tail_vma = AnonVma {
            start: target + old_size,
            end: target + new_size,
            permissions,
            locked: self.mlock_future && (!self.mlock_future_onfault || is_res),
            lock_onfault: self.mlock_future && self.mlock_future_onfault && !is_res,
        };
        if target == address {
            self.anon_vmas.reserve_for_insert(2)?;
            self.commit_mapped_pages(
                old_end,
                address + new_size,
                false,
                0,
                tail,
                Some(tail_vma),
                false,
            )?;
        } else {
            self.move_anonymous_pages(address, old_end, target, tail, tail_vma)?;
        }
        Ok(target)
    }

    fn move_anonymous_pages(
        &mut self,
        source_start: usize,
        source_end: usize,
        target: usize,
        mut tail: Vec<UserPage<'pool, 'storage>>,
        tail_vma: AnonVma,
    ) -> Result<(), UserError> {
        // Capture shifted VMA descriptors for `[source_start, source_end)` up front.
        let mut moved_vmas = Vec::new();
        for &v in self.anon_vmas.as_slice() {
            if v.end <= source_start {
                continue;
            }
            if v.start >= source_end {
                break;
            }
            let lo = v.start.max(source_start);
            let hi = v.end.min(source_end);
            moved_vmas
                .try_reserve(1)
                .map_err(|_| UserError::OutOfMemory)?;
            moved_vmas.push(AnonVma {
                start: target + (lo - source_start),
                end: target + (hi - source_start),
                ..v
            });
        }
        self.anon_vmas.reserve_for_insert(moved_vmas.len() + 3)?;
        let src_count = self.pages.count_in_range(source_start, source_end);
        let mut relocated = Vec::new();
        relocated
            .try_reserve_exact(src_count + tail.len())
            .map_err(|_| UserError::OutOfMemory)?;
        // Stage both removals and additions in candidate tables so failure
        // cannot publish aliases or lose pages.
        let (mut tables, mut store) = self.shadow_tables()?;
        self.pages
            .try_for_each_in_range(source_start, source_end, |page| {
                if page.mapped {
                    let physical = page.frame.address().ok_or(UserError::HeapInvariant)?;
                    let dst_va = target + (page.address - source_start);
                    tables
                        .unmap(&mut store, VirtAddr(page.address))
                        .map_err(UserError::Page)?;
                    tables
                        .map(
                            &mut store,
                            VirtAddr(dst_va),
                            physical,
                            PAGE_SIZE,
                            page.effective_pte_permissions(),
                        )
                        .map_err(UserError::Page)?;
                }
                Ok::<(), UserError>(())
            })?;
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
        let target_len = tail_vma.end - target;
        self.pages
            .reserve_for_span(target, target_len / PAGE_SIZE)?;
        // Commit atomically: swap page tables, relocate page records and VMAs.
        self.tables = tables;
        let old_store = core::mem::replace(&mut self.store, store);
        self.pages.remove_range(
            source_start,
            source_end,
            self.aux_vmas.as_deref_mut().map(|a| &mut a.spare_chunk_vec),
            |mut page| {
                page.address = target + (page.address - source_start);
                relocated.push(page);
            },
        );
        let tail_resident = tail.iter().filter(|p| Self::is_resident_page(p)).count();
        relocated.extend(tail);
        self.pages
            .insert_sorted_pages(relocated)
            .expect("pre-reserved relocated pages");
        let _ = self.anon_vmas.remove_range(source_start, source_end);
        for v in moved_vmas {
            self.anon_vmas
                .insert_disjoint(v)
                .expect("pre-reserved moved vma");
        }
        self.anon_vmas
            .insert_disjoint(tail_vma)
            .expect("pre-reserved tail vma");
        drop(old_store);
        self.resident_pages += tail_resident as u32;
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
            crate::loop_offload::bump_watch_write_gen();
        }
        if replace && !self.aux_vmas_range_free(address, end) {
            self.materialize_aux_vmas_in(address, end)?;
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
                } else if self.anon_vmas.find(a).is_some()
                    || self.shared_vmas_ref().is_some_and(|s| s.find(a).is_some())
                    || self.ro_vmas_ref().is_some_and(|r| r.find(a).is_some())
                {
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
        if let Some(heap) = self.heap.as_mut() {
            let hi = page_ceil(heap.break_address).min(end);
            let lo = heap.start.max(address);
            if lo < hi {
                heap.pages
                    .try_reserve((hi - lo) / PAGE_SIZE)
                    .map_err(|_| UserError::OutOfMemory)?;
            }
        }
        self.anon_vmas.reserve_for_insert(2)?;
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
        self.has_shared_anon_pages = true;
        self.commit_mapped_pages(address, end, replace, old_count, fresh, None, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_mapped_pages(
        &mut self,
        address: usize,
        end: usize,
        replace: bool,
        old_count: usize,
        mut fresh: Vec<UserPage<'pool, 'storage>>,
        new_anon_vma: Option<AnonVma>,
        lazy_pte: bool,
    ) -> Result<(), UserError> {
        let prep = self.pages.prepare_insert(&fresh)?;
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
                            page.effective_pte_permissions(),
                        )
                        .map_err(UserError::Page)?;
                    page.mapped = true;
                }
            }
            self.tables = tables;
            let old_store = core::mem::replace(&mut self.store, store);
            self.commit_fresh_pages(address, end, fresh, prep, new_anon_vma);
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
            if !lazy_pte {
                for idx in 0..fresh.len() {
                    if fresh[idx].visible() {
                        let phys = fresh[idx].frame.address().ok_or(UserError::HeapInvariant)?;
                        let va = fresh[idx].address;
                        let perm = fresh[idx].effective_pte_permissions();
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
                                    let _ =
                                        self.tables.unmap(&mut self.store, VirtAddr(prev.address));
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
            self.commit_fresh_pages(address, end, fresh, prep, new_anon_vma);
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
        let (hlo, hhi) = self.heap.as_ref().map_or((0, 0), |h| {
            (
                h.pages.partition_point(|p| p.address < address),
                h.pages.partition_point(|p| p.address < end),
            )
        });
        let (has_shared, has_ro) = if self.aux_vmas.is_none() {
            (false, false)
        } else {
            let mut hs = !self.shared_vmas_range_free(address, end);
            if hs
                && (self.use_shadow_tables()
                    || self
                        .shared_vmas_ref()
                        .is_some_and(|s| s.has_partial_overlap(address, end)))
            {
                self.materialize_shared_vmas_in(address, end)?;
                hs = !self.shared_vmas_range_free(address, end);
            }
            let mut hr = !self.ro_vmas_range_free(address, end);
            if hr && self.use_shadow_tables() {
                self.materialize_ro_vmas_in(address, end)?;
                hr = !self.ro_vmas_range_free(address, end);
            }
            (hs, hr)
        };
        let has_anon = !self.anon_vmas.range_free(address, end);
        let has_pages = !self.pages.range_free(address, end);
        if !has_anon && !has_pages && !has_shared && !has_ro && hlo == hhi {
            return Ok(());
        }
        // Reserve 1 VMA slot up front in case `unmap_region` punches an interior hole.
        if has_anon {
            self.anon_vmas.reserve_for_insert(1)?;
        }
        if has_ro {
            self.aux_vmas
                .as_deref_mut()
                .expect("has_ro")
                .ro
                .reserve_for_insert(1)?;
        }
        #[cfg(any(test, feature = "user-probe"))]
        if has_pages {
            self.pages
                .try_for_each_in_range(address, end, |p| self.verify_owned_page(p))?;
        }
        #[cfg(any(test, feature = "user-probe"))]
        if let Some(h) = &self.heap {
            for p in &h.pages[hlo..hhi] {
                self.verify_owned_page(p)?;
            }
        }
        if self.use_shadow_tables() {
            let (mut tables, mut store) = self.shadow_tables()?;
            if has_pages {
                self.pages.try_for_each_in_range(address, end, |p| {
                    if p.mapped {
                        tables
                            .unmap(&mut store, VirtAddr(p.address))
                            .map_err(UserError::Page)?;
                    }
                    Ok::<(), UserError>(())
                })?;
            }
            if let Some(h) = &self.heap {
                for p in &h.pages[hlo..hhi] {
                    if p.mapped {
                        tables
                            .unmap(&mut store, VirtAddr(p.address))
                            .map_err(UserError::Page)?;
                    }
                }
            }
            self.tables = tables;
            let old_store = core::mem::replace(&mut self.store, store);
            let mut removed_resident = 0usize;
            let _ = self.anon_vmas.remove_range(address, end);
            self.pages.remove_range(
                address,
                end,
                self.aux_vmas.as_deref_mut().map(|a| &mut a.spare_chunk_vec),
                |p| {
                    if Self::is_resident_page(&p) {
                        removed_resident += 1;
                    }
                },
            );
            if let Some(h) = self.heap.as_mut() {
                for p in h.pages.drain(hlo..hhi) {
                    if Self::is_resident_page(&p) {
                        removed_resident += 1;
                    }
                }
            }
            self.resident_pages -= removed_resident as u32;
            self.mark_tlb_dirty();
            drop(old_store);
        } else {
            const L0_MASK: usize = !((PAGE_SIZE * 512) - 1);
            let mut l0_base = usize::MAX;
            let mut l0_table = PhysAddr(0);
            let mut unmapped_count = 0usize;
            let mut unmap_lo = usize::MAX;
            let mut unmap_hi = 0usize;
            let mut clear_run = |tables: &mut PageTables,
                                 store: &mut OwnedTableStore<'pool, 'storage>,
                                 run_va: usize,
                                 run_len: usize|
             -> Result<(), UserError> {
                if run_len == 0 {
                    return Ok(());
                }
                let base = run_va & L0_MASK;
                let slot = (run_va >> 12) & 511;
                debug_assert!(slot + run_len <= 512);
                if base != l0_base {
                    let (table, _) = tables
                        .find_l0_table(store, VirtAddr(run_va))
                        .map_err(UserError::Page)?;
                    store.verify_owned_table(table).map_err(UserError::Page)?;
                    l0_base = base;
                    l0_table = table;
                }
                if run_len == 1 {
                    // SAFETY: `l0_table` verified and `slot < 512` on sole hart SIE=0.
                    unsafe { store.clear_slot_verified(l0_table, slot) };
                } else {
                    // SAFETY: `l0_table` verified, `slot + run_len <= 512`, and every
                    // page in `[run_va, run_va + run_len * PAGE_SIZE)` is owned & mapped.
                    unsafe {
                        let l0_ptr = store.table_ptr_verified(l0_table);
                        phys::fast_zero_bytes(l0_ptr.add(slot).cast::<u8>(), run_len * 8);
                    }
                }
                unmapped_count += run_len;
                if run_va < unmap_lo {
                    unmap_lo = run_va;
                }
                let last_va = run_va + (run_len - 1) * PAGE_SIZE;
                if last_va > unmap_hi {
                    unmap_hi = last_va;
                }
                Ok(())
            };
            let single_chunk = has_pages
                && (address & CHUNK_MASK) == ((end - 1) & CHUNK_MASK)
                && !has_shared
                && !has_ro
                && hlo == hhi;
            let mut single_chunk_done = false;
            let pool = self.store.pool;
            let mut free_batch = [core::mem::MaybeUninit::<crate::mm::FrameRange>::uninit(); 128];
            let mut free_len = 0usize;
            let mut removed_resident = 0usize;
            if single_chunk {
                if let Ok(ci) = self.pages.chunk_index(address & CHUNK_MASK) {
                    let (lo, hi) = {
                        let chunk = &self.pages.as_slice()[ci];
                        let lo = if address <= chunk.base {
                            0
                        } else {
                            chunk.pages.partition_point(|p| p.address < address)
                        };
                        let hi = if end >= chunk.base + CHUNK_SIZE {
                            chunk.pages.len()
                        } else {
                            chunk.pages.partition_point(|p| p.address < end)
                        };
                        (lo, hi)
                    };
                    if lo < hi {
                        let slice = &self.pages.as_slice()[ci].pages[lo..hi];
                        let first_va = slice[0].address;
                        let last_va = slice[slice.len() - 1].address;
                        let dense_span = last_va - first_va == (slice.len() - 1) * PAGE_SIZE;
                        let all_mapped = dense_span && slice.iter().all(|p| p.mapped);
                        if all_mapped {
                            clear_run(&mut self.tables, &mut self.store, first_va, slice.len())?;
                            if slice.len() > 1 {
                                core::sync::atomic::compiler_fence(
                                    core::sync::atomic::Ordering::Release,
                                );
                            }
                        } else {
                            let mut cleared_bulk = false;
                            let mut run_va = 0usize;
                            let mut run_len = 0usize;
                            for p in slice {
                                if p.mapped {
                                    let va = p.address;
                                    if run_len > 0 && va == run_va + run_len * PAGE_SIZE {
                                        run_len += 1;
                                    } else {
                                        if run_len > 0 {
                                            clear_run(
                                                &mut self.tables,
                                                &mut self.store,
                                                run_va,
                                                run_len,
                                            )?;
                                            if run_len > 1 {
                                                cleared_bulk = true;
                                            }
                                        }
                                        run_va = va;
                                        run_len = 1;
                                    }
                                }
                            }
                            if run_len > 0 {
                                clear_run(&mut self.tables, &mut self.store, run_va, run_len)?;
                                if run_len > 1 {
                                    cleared_bulk = true;
                                }
                            }
                            if cleared_bulk {
                                core::sync::atomic::compiler_fence(
                                    core::sync::atomic::Ordering::Release,
                                );
                            }
                        }
                        self.pages.remove_chunk_slice(
                            ci,
                            lo,
                            hi,
                            self.aux_vmas.as_deref_mut().map(|a| &mut a.spare_chunk_vec),
                            |page| {
                                if Self::is_resident_page(&page) {
                                    removed_resident += 1;
                                }
                                if let UserFrame::Private(owned) = page.frame {
                                    free_batch[free_len].write(owned.into_raw_range());
                                    free_len += 1;
                                    if free_len == free_batch.len() {
                                        // SAFETY: PTEs cleared above; `free_batch[..free_len]`
                                        // were just initialized with ranges from `pool`.
                                        unsafe {
                                            let slice = core::slice::from_raw_parts(
                                                free_batch.as_ptr().cast::<crate::mm::FrameRange>(),
                                                free_len,
                                            );
                                            pool.deallocate_ranges(slice);
                                        }
                                        free_len = 0;
                                    }
                                }
                            },
                        );
                    }
                    single_chunk_done = true;
                }
            }
            if has_pages && !single_chunk_done {
                let mut cleared_bulk = false;
                let first_base = address & CHUNK_MASK;
                let chunks = self.pages.as_slice();
                let start_ci = chunks.partition_point(|c| c.base < first_base);
                for chunk in &chunks[start_ci..] {
                    if chunk.base >= end {
                        break;
                    }
                    let lo = if address <= chunk.base {
                        0
                    } else {
                        chunk.pages.partition_point(|p| p.address < address)
                    };
                    let hi = if end >= chunk.base + CHUNK_SIZE {
                        chunk.pages.len()
                    } else {
                        chunk.pages.partition_point(|p| p.address < end)
                    };
                    let slice = &chunk.pages[lo..hi];
                    if slice.is_empty() {
                        continue;
                    }
                    let first_va = slice[0].address;
                    let last_va = slice[slice.len() - 1].address;
                    let dense_span = last_va - first_va == (slice.len() - 1) * PAGE_SIZE;
                    if dense_span && slice.iter().all(|p| p.mapped) {
                        clear_run(&mut self.tables, &mut self.store, first_va, slice.len())?;
                        if slice.len() > 1 {
                            cleared_bulk = true;
                        }
                        continue;
                    }
                    let mut run_va = 0usize;
                    let mut run_len = 0usize;
                    for p in slice {
                        if p.mapped {
                            let va = p.address;
                            if run_len > 0 && va == run_va + run_len * PAGE_SIZE {
                                run_len += 1;
                            } else {
                                if run_len > 0 {
                                    clear_run(&mut self.tables, &mut self.store, run_va, run_len)?;
                                    if run_len > 1 {
                                        cleared_bulk = true;
                                    }
                                }
                                run_va = va;
                                run_len = 1;
                            }
                        }
                    }
                    if run_len > 0 {
                        clear_run(&mut self.tables, &mut self.store, run_va, run_len)?;
                        if run_len > 1 {
                            cleared_bulk = true;
                        }
                    }
                }
                if cleared_bulk {
                    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
                }
            }
            if !single_chunk_done {
                if let Some(h) = &self.heap {
                    let mut run_va = 0usize;
                    let mut run_len = 0usize;
                    let mut cleared_bulk = false;
                    for p in &h.pages[hlo..hhi] {
                        if p.mapped {
                            let va = p.address;
                            if run_len > 0
                                && va == run_va + run_len * PAGE_SIZE
                                && (va & L0_MASK) == (run_va & L0_MASK)
                            {
                                run_len += 1;
                            } else {
                                if run_len > 0 {
                                    clear_run(&mut self.tables, &mut self.store, run_va, run_len)?;
                                    if run_len > 1 {
                                        cleared_bulk = true;
                                    }
                                }
                                run_va = va;
                                run_len = 1;
                            }
                        }
                    }
                    if run_len > 0 {
                        clear_run(&mut self.tables, &mut self.store, run_va, run_len)?;
                        if run_len > 1 {
                            cleared_bulk = true;
                        }
                    }
                    if cleared_bulk {
                        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
                    }
                }
            }
            if has_shared {
                if let Some(sv) = self.aux_vmas.as_deref_mut().map(|a| &mut a.shared) {
                    let drained = sv.take_overlapping(address, end)?;
                    let mut cleared_shared = false;
                    for vma in drained {
                        if vma.mapped_lo < vma.mapped_hi {
                            let mut va = vma.mapped_lo;
                            while va < vma.mapped_hi {
                                let base = va & L0_MASK;
                                let slot = (va >> 12) & 511;
                                let n = (512 - slot).min((vma.mapped_hi - va) / PAGE_SIZE);
                                if base != l0_base {
                                    match self.tables.lookup_l0_table(&self.store, VirtAddr(va)) {
                                        Ok(Some(table)) => {
                                            self.store
                                                .verify_owned_table(table)
                                                .map_err(UserError::Page)?;
                                            l0_base = base;
                                            l0_table = table;
                                        }
                                        Ok(None) => {
                                            va = (base + 512 * PAGE_SIZE).min(vma.mapped_hi);
                                            continue;
                                        }
                                        Err(err) => return Err(UserError::Page(err)),
                                    }
                                }
                                // SAFETY: `l0_table` passed `verify_owned_table`,
                                // `slot + n <= 512`, and `[vma.mapped_lo, vma.mapped_hi)`
                                // belongs exclusively to this VMA on the sole hart (SIE=0).
                                unsafe {
                                    let l0_ptr = self.store.table_ptr_verified(l0_table);
                                    phys::fast_zero_bytes(l0_ptr.add(slot).cast::<u8>(), n * 8);
                                }
                                cleared_shared = true;
                                unmapped_count += n;
                                if va < unmap_lo {
                                    unmap_lo = va;
                                }
                                let last_va = va + (n - 1) * PAGE_SIZE;
                                if last_va > unmap_hi {
                                    unmap_hi = last_va;
                                }
                                va += n * PAGE_SIZE;
                            }
                        }
                        removed_resident += vma.in_eof_pages();
                    }
                    if cleared_shared {
                        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
                    }
                }
            }
            if has_ro {
                if let Some(aux) = self.aux_vmas.as_deref_mut() {
                    let mut cleared_ro = false;
                    let mut ro_err: Option<UserError> = None;
                    let tables = &self.tables;
                    let store = &mut self.store;
                    aux.ro.remove_range(address, end, |vma| {
                        removed_resident += vma.page_count();
                        if ro_err.is_some() || vma.mapped_lo >= vma.mapped_hi {
                            return;
                        }
                        let mut va = vma.mapped_lo;
                        while va < vma.mapped_hi {
                            let base = va & L0_MASK;
                            let slot = (va >> 12) & 511;
                            let n = (512 - slot).min((vma.mapped_hi - va) / PAGE_SIZE);
                            if base != l0_base {
                                match tables.lookup_l0_table(store, VirtAddr(va)) {
                                    Ok(Some(table)) => {
                                        if let Err(err) = store.verify_owned_table(table) {
                                            ro_err = Some(UserError::Page(err));
                                            return;
                                        }
                                        l0_base = base;
                                        l0_table = table;
                                    }
                                    Ok(None) => {
                                        va = (base + 512 * PAGE_SIZE).min(vma.mapped_hi);
                                        continue;
                                    }
                                    Err(err) => {
                                        ro_err = Some(UserError::Page(err));
                                        return;
                                    }
                                }
                            }
                            // SAFETY: `l0_table` passed `verify_owned_table`,
                            // `slot + n <= 512`, and `[vma.mapped_lo, vma.mapped_hi)`
                            // belongs exclusively to this removed sub-slice on the
                            // sole hart (SIE=0).
                            unsafe {
                                let l0_ptr = store.table_ptr_verified(l0_table);
                                phys::fast_zero_bytes(l0_ptr.add(slot).cast::<u8>(), n * 8);
                            }
                            cleared_ro = true;
                            unmapped_count += n;
                            if va < unmap_lo {
                                unmap_lo = va;
                            }
                            let last_va = va + (n - 1) * PAGE_SIZE;
                            if last_va > unmap_hi {
                                unmap_hi = last_va;
                            }
                            va += n * PAGE_SIZE;
                        }
                    });
                    if let Some(err) = ro_err {
                        return Err(err);
                    }
                    if cleared_ro {
                        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
                    }
                }
            }
            let _ = self.anon_vmas.remove_range(address, end);
            if has_pages && !single_chunk_done {
                self.pages.remove_range(
                    address,
                    end,
                    self.aux_vmas.as_deref_mut().map(|a| &mut a.spare_chunk_vec),
                    |page| {
                        if Self::is_resident_page(&page) {
                            removed_resident += 1;
                        }
                        if let UserFrame::Private(owned) = page.frame {
                            free_batch[free_len].write(owned.into_raw_range());
                            free_len += 1;
                            if free_len == free_batch.len() {
                                // SAFETY: PTEs cleared above; `free_batch[..free_len]`
                                // were just initialized with ranges from `pool`.
                                unsafe {
                                    let slice = core::slice::from_raw_parts(
                                        free_batch.as_ptr().cast::<crate::mm::FrameRange>(),
                                        free_len,
                                    );
                                    pool.deallocate_ranges(slice);
                                }
                                free_len = 0;
                            }
                        }
                    },
                );
            }
            if let Some(h) = self.heap.as_mut() {
                let removed = hhi - hlo;
                if removed != 0 {
                    let old_len = h.pages.len();
                    let tail_elems = old_len - hhi;
                    // SAFETY: `hlo < hhi <= old_len`; reads out `hlo..hhi` once,
                    // shifts tail down, and sets new length before dropping.
                    unsafe {
                        let base = h.pages.as_mut_ptr();
                        for i in hlo..hhi {
                            let page = core::ptr::read(base.add(i));
                            if Self::is_resident_page(&page) {
                                removed_resident += 1;
                            }
                            if let UserFrame::Private(owned) = page.frame {
                                free_batch[free_len].write(owned.into_raw_range());
                                free_len += 1;
                                if free_len == free_batch.len() {
                                    let slice = core::slice::from_raw_parts(
                                        free_batch.as_ptr().cast::<crate::mm::FrameRange>(),
                                        free_len,
                                    );
                                    pool.deallocate_ranges(slice);
                                    free_len = 0;
                                }
                            }
                        }
                        if tail_elems != 0 {
                            let elem_size = core::mem::size_of::<UserPage<'pool, 'storage>>();
                            let gap_bytes = removed * elem_size;
                            let dst = base.add(hlo).cast::<u8>();
                            let src = base.add(hhi).cast::<u8>();
                            let bytes = tail_elems * elem_size;
                            if elem_size >= 32
                                && elem_size.is_multiple_of(8)
                                && gap_bytes >= 32
                                && (dst as usize).is_multiple_of(8)
                            {
                                phys::fast_shift_left_aligned(dst, src, bytes);
                            } else {
                                core::ptr::copy(base.add(hhi), base.add(hlo), tail_elems);
                            }
                        }
                        h.pages.set_len(old_len - removed);
                    }
                }
            }
            if free_len != 0 {
                // SAFETY: PTEs cleared above; `free_batch[..free_len]` were initialized
                // with ranges owned by `self.store.pool`.
                unsafe {
                    let slice = core::slice::from_raw_parts(
                        free_batch.as_ptr().cast::<crate::mm::FrameRange>(),
                        free_len,
                    );
                    pool.deallocate_ranges(slice);
                }
            }
            self.resident_pages -= removed_resident as u32;
            if unmapped_count > 0 {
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
        let count = (end - address) / PAGE_SIZE;
        if count > self.data_pages() {
            return Err(UserError::NotMapped);
        }
        if permissions.device {
            return Err(UserError::DeviceMapping);
        }
        permissions.user = true;
        if permissions.write {
            permissions.read = true;
            crate::loop_offload::bump_watch_write_gen();
        }
        // O(1) `PROT_NONE` guard protection on multi-page compact `RoVma`s (e.g.
        // `ld.so` calling `mprotect(gap, PROT_NONE)` between shared-library
        // `PT_LOAD` segments): split in place without materializing `.text`.
        // Re-enabling `PROT_READ`/`PROT_EXEC` (or single-page `lat_sig prot`)
        // materializes only the touched sub-range and installs PTEs eagerly.
        let ro_no_access = !permissions.read && !permissions.execute;
        if count > 1
            && ro_no_access
            && !self.use_shadow_tables()
            && !permissions.write
            && self
                .ro_vmas_ref()
                .is_some_and(|r| r.covered_pages(address, end) == count)
        {
            let mut sub = self
                .aux_vmas
                .as_deref_mut()
                .expect("checked ro_vmas")
                .ro
                .take_subrange(address, end)?;
            if self
                .aux_vmas
                .as_deref_mut()
                .expect("checked ro_vmas")
                .ro
                .reserve_for_insert(sub.len())
                .is_err()
            {
                let rv = &mut self.aux_vmas.as_deref_mut().expect("checked ro_vmas").ro;
                for vma in sub {
                    let _ = rv.insert_disjoint(vma);
                }
                return Err(UserError::OutOfMemory);
            }
            let mut clear_lo = usize::MAX;
            let mut clear_hi = 0usize;
            for vma in &mut sub {
                if vma.permissions != permissions {
                    if vma.mapped_lo < vma.mapped_hi {
                        self.clear_l0_pte_span(vma.mapped_lo, vma.mapped_hi);
                        clear_lo = clear_lo.min(vma.mapped_lo);
                        clear_hi = clear_hi.max(vma.mapped_hi - PAGE_SIZE);
                        vma.mapped_lo = usize::MAX;
                        vma.mapped_hi = 0;
                    }
                    vma.permissions = permissions;
                }
            }
            let rv = &mut self.aux_vmas.as_deref_mut().expect("checked ro_vmas").ro;
            for vma in sub {
                rv.insert_disjoint(vma).expect("pre-reserved ro_vmas");
            }
            if clear_lo <= clear_hi {
                self.clear_tlb_cache();
                #[cfg(any(target_arch = "loongarch64", target_arch = "riscv64"))]
                self.record_va_flush(clear_lo, clear_hi);
                #[cfg(not(any(target_arch = "loongarch64", target_arch = "riscv64")))]
                self.mark_tlb_dirty();
            }
            return Ok(());
        }
        self.materialize_aux_vmas_in(address, end)?;
        let new_visible = permissions.read || permissions.write || permissions.execute;
        // Single-page fast path (e.g. `lmbench lat_sig prot` toggling PROT_NONE <-> RW):
        // one chunk lookup, in-place `remap_page`, and targeted 1-page VA TLB flush.
        if !self.use_shadow_tables() && !self.eager_anonymous() && end - address == PAGE_SIZE {
            let in_pages = self.pages.get(address).is_some();
            if !in_pages && self.anon_vmas.find(address).is_some() {
                self.anon_vmas
                    .update_range(address, end, |v| v.permissions = permissions)?;
                return Ok(());
            }
            let in_heap = if !in_pages {
                self.heap
                    .as_ref()
                    .and_then(|h| h.pages.binary_search_by_key(&address, |p| p.address).ok())
            } else {
                None
            };
            let (was_mapped, old_pte_perm, new_pte_perm, phys, beyond_eof, is_anon) = {
                let page = if in_pages {
                    self.pages.get(address).expect("checked page")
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
                    page.anonymous,
                )
            };
            if in_pages && is_anon {
                self.anon_vmas.reserve_for_insert(2)?;
            }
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
            if in_pages {
                let page = self.pages.get_mut(address).expect("checked page");
                page.permissions = permissions;
                page.mapped = next_mapped;
                if is_anon {
                    self.anon_vmas
                        .update_range(address, end, |v| v.permissions = permissions)
                        .expect("pre-reserved anon vma");
                }
            } else {
                let page = &mut self.heap.as_mut().expect("heap").pages[in_heap.expect("heap idx")];
                page.permissions = permissions;
                page.mapped = next_mapped;
            }
            return Ok(());
        }
        // O(1) unmaterialized `AnonVma` fast path (e.g. `pthread_create`
        // `mprotect(PROT_NONE -> RW)` on freshly reserved lazy thread stacks):
        // zero per-page scans, zero PTE/TLB work.
        let (hlo, hhi) = self.heap.as_ref().map_or((0, 0), |h| {
            (
                h.pages.partition_point(|p| p.address < address),
                h.pages.partition_point(|p| p.address < end),
            )
        });
        let covered = self.anon_vmas.covered_pages(address, end)
            + self.pages.count_non_anon_in_range(address, end)
            + (hhi - hlo);
        if covered != count {
            return Err(UserError::NotMapped);
        }
        if !self.use_shadow_tables()
            && !self.eager_anonymous()
            && hlo == hhi
            && self.pages.range_free(address, end)
        {
            self.anon_vmas
                .update_range(address, end, |v| v.permissions = permissions)?;
            return Ok(());
        }
        self.anon_vmas.reserve_for_insert(2)?;
        // Validate all stored pages in `[address, end)` and count `eager` promotions.
        let mut reserved_to_promote = 0usize;
        let eager = self.eager_anonymous();
        self.pages.try_for_each_in_range(address, end, |page| {
            self.verify_owned_page(page)?;
            if permissions.write && !page.frame.may_write() {
                return Err(UserError::AccessDenied);
            }
            Ok(())
        })?;
        if let Some(h) = &self.heap {
            for page in &h.pages[hlo..hhi] {
                self.verify_owned_page(page)?;
                if permissions.write && !page.frame.may_write() {
                    return Err(UserError::AccessDenied);
                }
                if eager
                    && new_visible
                    && !page.beyond_eof
                    && matches!(page.frame, UserFrame::Reserved)
                {
                    reserved_to_promote += 1;
                }
            }
        }
        let mut promoted_anon: Vec<UserPage<'pool, 'storage>> = Vec::new();
        let mut promoted_heap = Vec::new();
        if eager && new_visible {
            // Promote any unmaterialized `AnonVma` pages (`PROT_NONE -> RW` in eager mode).
            for &v in self.anon_vmas.as_slice() {
                if v.end <= address {
                    continue;
                }
                if v.start >= end {
                    break;
                }
                let lo = v.start.max(address);
                let hi = v.end.min(end);
                for va in (lo..hi).step_by(PAGE_SIZE) {
                    if self.pages.get(va).is_none() {
                        reserved_to_promote += 1;
                    }
                }
            }
            if reserved_to_promote > 0 {
                promoted_anon
                    .try_reserve(reserved_to_promote)
                    .map_err(|_| UserError::OutOfMemory)?;
                promoted_heap
                    .try_reserve(reserved_to_promote)
                    .map_err(|_| UserError::OutOfMemory)?;
                for a in (address..end).step_by(PAGE_SIZE) {
                    if let Some(page) = self.owned_page(a) {
                        if !page.beyond_eof && matches!(page.frame, UserFrame::Reserved) {
                            promoted_heap.push((a, self.allocate_user_frame()?));
                        }
                    } else if let Some(&vma) = self.anon_vmas.find(a) {
                        let owned = self.allocate_user_frame()?;
                        promoted_anon.push(UserPage {
                            address: a,
                            frame: UserFrame::Private(owned),
                            permissions,
                            beyond_eof: false,
                            anonymous: true,
                            mapped: false,
                            locked: vma.locked || vma.lock_onfault,
                            lock_onfault: false,
                        });
                    }
                }
            }
        }
        let prep_anon = self.pages.prepare_insert(&promoted_anon)?;
        let used_shadow = self.use_shadow_tables();
        if used_shadow {
            let (mut tables, mut store) = self.shadow_tables()?;
            for a in (address..end).step_by(PAGE_SIZE) {
                if let Some(page) = self.owned_page(a) {
                    if page.mapped {
                        tables
                            .unmap(&mut store, VirtAddr(a))
                            .map_err(UserError::Page)?;
                    }
                    if !page.beyond_eof && new_visible {
                        let phys = page.frame.address().unwrap_or_else(|| {
                            let p_idx = promoted_heap
                                .binary_search_by_key(&a, |&(va, _)| va)
                                .expect("promoted reserved heap page");
                            promoted_heap[p_idx].1.address()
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
                } else if new_visible {
                    if let Ok(p_idx) = promoted_anon.binary_search_by_key(&a, |p| p.address) {
                        let phys = promoted_anon[p_idx]
                            .frame
                            .address()
                            .expect("promoted anon frame");
                        tables
                            .map(&mut store, VirtAddr(a), phys, PAGE_SIZE, permissions)
                            .map_err(UserError::Page)?;
                        promoted_anon[p_idx].mapped = true;
                    }
                }
            }
            self.tables = tables;
            let old_store = core::mem::replace(&mut self.store, store);
            self.mark_tlb_dirty();
            drop(old_store);
        } else {
            let mut mutated_pte = false;
            // Mutate PTEs for stored pages in `self.pages`, `promoted_anon`, and `self.heap`.
            for idx in 0..count {
                let a = address + idx * PAGE_SIZE;
                let existing = self.owned_page(a).map(|page| {
                    let phys = if !page.beyond_eof && new_visible {
                        page.frame.address().or_else(|| {
                            promoted_heap
                                .binary_search_by_key(&a, |&(va, _)| va)
                                .ok()
                                .map(|p_idx| promoted_heap[p_idx].1.address())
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
                });
                let (was_mapped, old_pte_perm, new_pte_perm, phys, beyond_eof) =
                    if let Some(info) = existing {
                        info
                    } else if new_visible && eager {
                        if let Ok(p_idx) = promoted_anon.binary_search_by_key(&a, |p| p.address) {
                            (
                                false,
                                permissions,
                                permissions,
                                promoted_anon[p_idx].frame.address(),
                                false,
                            )
                        } else {
                            continue;
                        }
                    } else {
                        continue;
                    };
                let new_vis_page = !beyond_eof && new_visible && phys.is_some();
                if !was_mapped && !eager {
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
                            let _ = self.tables.unmap(&mut self.store, VirtAddr(ra));
                            if let Some(p) = self.owned_page(ra) {
                                if p.mapped {
                                    let orig_phys = p.frame.address().expect("mapped page frame");
                                    let orig_perm = p.effective_pte_permissions();
                                    self.tables
                                        .map(
                                            &mut self.store,
                                            VirtAddr(ra),
                                            orig_phys,
                                            PAGE_SIZE,
                                            orig_perm,
                                        )
                                        .expect("restore protected mapping");
                                }
                            }
                        }
                        if mutated_pte {
                            self.mark_tlb_dirty();
                        }
                        return Err(UserError::Page(err));
                    }
                    if existing.is_none() {
                        if let Ok(p_idx) = promoted_anon.binary_search_by_key(&a, |p| p.address) {
                            promoted_anon[p_idx].mapped = true;
                        }
                    }
                    mutated_pte = true;
                }
            }
            if mutated_pte {
                self.mark_tlb_dirty();
            }
        }
        let added_resident = promoted_anon.len() + promoted_heap.len();
        if !promoted_anon.is_empty() {
            self.pages.commit_prepared(promoted_anon, prep_anon);
        }
        if !promoted_heap.is_empty() {
            let heap = self.heap.as_mut().expect("heap");
            for (va, owned) in promoted_heap {
                let idx = heap
                    .pages
                    .binary_search_by_key(&va, |p| p.address)
                    .expect("validated heap protection page");
                heap.pages[idx].frame = UserFrame::Private(owned);
            }
        }
        self.anon_vmas
            .update_range(address, end, |v| v.permissions = permissions)
            .expect("pre-reserved anon vma");
        self.pages.for_each_in_range_mut(address, end, |p| {
            p.permissions = permissions;
            let now_vis = !p.beyond_eof && new_visible && p.frame.address().is_some();
            if used_shadow || eager {
                p.mapped = now_vis;
            } else if p.mapped && !now_vis {
                p.mapped = false;
            }
        });
        if let Some(h) = self.heap.as_mut() {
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
        if added_resident > 0 {
            self.resident_pages += added_resident as u32;
            self.record_resident_peak();
        }
        // Promote large contiguous read-only private/COW ranges (e.g. LA64 glibc
        // `PT_GNU_RELRO` 100+ page `.data.rel.ro` tables) from per-page `PageChunks`
        // into one compact `RoVma` (`Rc<RoSegment>`) so subsequent `fork_cow` clones
        // the entire region in O(1) and eagerly maps its L0 leaf PTEs.
        if !cfg!(feature = "user-probe")
            && !used_shadow
            && !self.mlock_future
            && !permissions.write
            && (permissions.read || permissions.execute)
            && (8..=1024).contains(&count)
            && hlo == hhi
            && self.anon_vmas.range_free(address, end)
            && self.aux_vmas_range_free(address, end)
        {
            self.try_promote_ro_vma(address, end, count, permissions);
        }
        Ok(())
    }

    /// Best-effort promotion of `[address, end)` (`count` contiguous read-only
    /// non-anonymous, unlocked `Private`/`Cow` pages in `self.pages`) into one
    /// compact [`RoVma`]. All fallible allocations succeed before removing any
    /// entry from `self.pages`, so OOM leaves `self` completely unchanged.
    fn try_promote_ro_vma(
        &mut self,
        address: usize,
        end: usize,
        count: usize,
        permissions: Permissions,
    ) {
        let mut seen = 0usize;
        let mut private_count = 0usize;
        let mut mapped_lo = usize::MAX;
        let mut mapped_hi = 0usize;
        let mut eligible = true;
        self.pages.for_each_in_range(address, end, |p| {
            if !eligible {
                return;
            }
            if p.address != address + seen * PAGE_SIZE
                || p.beyond_eof
                || p.anonymous
                || p.locked
                || p.lock_onfault
                || p.permissions != permissions
            {
                eligible = false;
                return;
            }
            match &p.frame {
                UserFrame::Private(_) => private_count += 1,
                UserFrame::Cow(_) => {}
                _ => {
                    eligible = false;
                    return;
                }
            }
            if p.mapped {
                mapped_lo = mapped_lo.min(p.address);
                mapped_hi = mapped_hi.max(p.address + PAGE_SIZE);
            }
            seen += 1;
        });
        if !eligible || seen != count {
            return;
        }
        let mut frames: Vec<Rc<OwnedFrames<'pool, 'storage>>> = Vec::new();
        let mut phys_addrs: Vec<usize> = Vec::new();
        let mut rc_slots: Vec<Rc<core::mem::MaybeUninit<OwnedFrames<'pool, 'storage>>>> =
            Vec::new();
        if frames.try_reserve_exact(count).is_err()
            || phys_addrs.try_reserve_exact(count).is_err()
            || rc_slots.try_reserve_exact(private_count).is_err()
        {
            return;
        }
        for _ in 0..private_count {
            let Ok(slot) = Rc::<OwnedFrames<'pool, 'storage>>::try_new_uninit() else {
                return;
            };
            rc_slots.push(slot);
        }
        let Ok(mut seg_slot) =
            Rc::<crate::mm::ext4_cache::RoSegment<'pool, 'storage>>::try_new_uninit()
        else {
            return;
        };
        let Ok(aux) = self.ensure_aux_vmas() else {
            return;
        };
        if aux.ro.reserve_for_insert(1).is_err() {
            return;
        }
        // Infallible commit: move every page's frame into `RoSegment` and
        // replace the `count` entries in `self.pages` with one `RoVma`.
        // `self.resident_pages` is preserved identically (`count` removed from
        // `self.pages` == `count` added in `aux.ro`).
        self.pages.remove_range(
            address,
            end,
            self.aux_vmas.as_deref_mut().map(|a| &mut a.spare_chunk_vec),
            |page| {
                let rc = match page.frame {
                    UserFrame::Cow(rc) => rc,
                    UserFrame::Private(owned) => {
                        let mut slot = rc_slots.pop().expect("pre-allocated private rc slot");
                        Rc::get_mut(&mut slot)
                            .expect("unique uninit rc")
                            .write(owned);
                        // SAFETY: `slot` was just initialized with `owned`.
                        unsafe { slot.assume_init() }
                    }
                    _ => unreachable!("verified Private/Cow"),
                };
                phys_addrs.push(rc.address().0);
                frames.push(rc);
            },
        );
        debug_assert_eq!(frames.len(), count);
        debug_assert_eq!(phys_addrs.len(), count);
        debug_assert!(rc_slots.is_empty());
        Rc::get_mut(&mut seg_slot)
            .expect("unique uninit ro segment")
            .write(crate::mm::ext4_cache::RoSegment {
                frames: frames.into_boxed_slice(),
                phys_addrs: phys_addrs.into_boxed_slice(),
            });
        // SAFETY: `seg_slot` was just initialized above.
        let segment = unsafe { seg_slot.assume_init() };
        self.aux_vmas
            .as_deref_mut()
            .expect("initialized aux_vmas")
            .ro
            .insert_disjoint(RoVma {
                start: address,
                end,
                seg_page_off: 0,
                permissions,
                segment,
                mapped_lo,
                mapped_hi,
            })
            .expect("pre-reserved ro_vmas");
        #[cfg(test)]
        debug_assert_eq!(
            self.resident_pages as usize,
            self.recompute_resident_pages()
        );
    }

    pub fn file_eof_fault(&self, address: usize) -> bool {
        let page_va = address & !(PAGE_SIZE - 1);
        if self.owned_page(page_va).is_some_and(|p| {
            p.beyond_eof && (p.permissions.read || p.permissions.write || p.permissions.execute)
        }) {
            return true;
        }
        self.shared_vmas_ref()
            .and_then(|s| s.find(page_va))
            .is_some_and(|vma| vma.visible() && vma.is_beyond_eof(page_va))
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
                let addrs: Vec<usize> = space.pages.iter().map(|p| p.address).collect();
                assert!(addrs.windows(2).all(|w| w[0] < w[1]));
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

    #[test]
    fn ro_vma_eager_map_fork_mprotect_cow_unmap_and_cow_slice_preserve_frames() {
        let mut bitmap = [0u64; 2];
        with_test_arena(96, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                // Build a 3-page immutable RoSegment.
                let mut frames = Vec::new();
                let mut phys_addrs = Vec::new();
                for page_idx in 0..3u8 {
                    let frame = pool.allocate().unwrap();
                    let pa = frame.address();
                    let fill = [0x40 + page_idx; PAGE_SIZE];
                    // SAFETY: newly allocated test frame in aligned host RAM.
                    unsafe { phys::copy_to_identity(ram, pa, &fill) };
                    phys_addrs.push(pa.0);
                    frames.push(Rc::new(frame));
                }
                let ro_seg = Rc::new(crate::mm::ext4_cache::RoSegment {
                    frames: frames.into_boxed_slice(),
                    phys_addrs: phys_addrs.into_boxed_slice(),
                });

                let mut parent = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                parent.share_kernel_half(ktables, kstore).unwrap();
                let seg_va = 0x0100_0000usize;
                parent
                    .map_ro_segment(seg_va, Permissions::RX, Rc::clone(&ro_seg))
                    .unwrap();
                assert_eq!(parent.user_pages(), 3);
                for i in 0..3usize {
                    let va = seg_va + i * PAGE_SIZE;
                    assert!(parent.user_page_is_mapped(va));
                    assert_eq!(parent.mincore_page(va), Some(true));
                    let mut byte = [0u8; 1];
                    parent.copy_from_user(va, &mut byte).unwrap();
                    assert_eq!(byte[0], 0x40 + i as u8);
                }
                assert!(parent.sync_mapped_range(seg_va, 3 * PAGE_SIZE).is_ok());
                let (virt, rss, dirty) = parent.memory_stats_kib();
                assert_eq!((virt, rss, dirty), (12, 12, 0));

                // fork_cow shares RoSegment in O(1) and eagerly maps all 3 pages in child.
                let mut child = parent.fork_cow(ktables, kstore).unwrap();
                for i in 0..3usize {
                    let va = seg_va + i * PAGE_SIZE;
                    assert!(child.user_page_is_mapped(va));
                    let mut byte = [0u8; 1];
                    child.copy_from_user(va, &mut byte).unwrap();
                    assert_eq!(byte[0], 0x40 + i as u8);
                }

                // mprotect(RW) on page 1 materializes child's RoVma into Cow; writing breaks
                // COW without mutating parent or the shared RoSegment frame.
                // SAFETY: inactive test root on host.
                unsafe {
                    child
                        .protect_region(seg_va + PAGE_SIZE, PAGE_SIZE, Permissions::RW)
                        .unwrap();
                }
                child.copy_to_user(seg_va + PAGE_SIZE, &[0xfe]).unwrap();
                let mut child_b = [0u8; 1];
                let mut parent_b = [0u8; 1];
                child
                    .copy_from_user(seg_va + PAGE_SIZE, &mut child_b)
                    .unwrap();
                parent
                    .copy_from_user(seg_va + PAGE_SIZE, &mut parent_b)
                    .unwrap();
                assert_eq!(child_b[0], 0xfe);
                assert_eq!(parent_b[0], 0x41);

                // Partial unmap on child leaves remaining pages intact; whole unmap on parent
                // clears the RoVma L0 span in O(1) metadata.
                // SAFETY: inactive test roots.
                unsafe {
                    child.unmap_region(seg_va, PAGE_SIZE).unwrap();
                    parent.unmap_region(seg_va, 3 * PAGE_SIZE).unwrap();
                }
                assert!(!child.user_page_is_mapped(seg_va));
                assert!(child.user_page_is_mapped(seg_va + 2 * PAGE_SIZE));
                assert_eq!(parent.user_pages(), 0);
                assert!(!parent.user_page_is_mapped(seg_va));

                // Exercise `try_install_cow_slice` on a writable anonymous heap mapping.
                let heap_va = 0x0200_0000usize;
                parent.set_heap(heap_va, heap_va + 8 * PAGE_SIZE).unwrap();
                parent.set_break(heap_va + 3 * PAGE_SIZE).unwrap();
                let mut cow_src: [Option<Rc<OwnedFrames<'static, 'static>>>; 3] =
                    [const { None }; 3];
                for i in 0..3 {
                    let cloned = Rc::clone(&ro_seg.frames[i]);
                    // SAFETY: `cow_src` and `parent` drop before `pool` drops.
                    cow_src[i] = Some(unsafe { core::mem::transmute(cloned) });
                }
                // SAFETY: frames belong to `pool` and outlive `parent`.
                assert_eq!(
                    unsafe { parent.try_install_cow_slice(heap_va, &mut cow_src) },
                    Ok(true)
                );
                let mut check = [0u8; 1];
                parent
                    .copy_from_user(heap_va + 2 * PAGE_SIZE, &mut check)
                    .unwrap();
                assert_eq!(check[0], 0x42);
                // Writing through `copy_to_user` breaks COW without altering `ro_seg`.
                parent
                    .copy_to_user(heap_va + 2 * PAGE_SIZE, &[0x99])
                    .unwrap();
                let mut seg_check = [0u8; 1];
                // SAFETY: `ro_seg` frame is live.
                unsafe {
                    phys::copy_from_identity(ram, PhysAddr(ro_seg.phys_addrs[2]), &mut seg_check);
                }
                assert_eq!(seg_check[0], 0x42);
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn protect_region_promotes_relro_to_ro_vma_and_preserves_fork_cow_frames() {
        let mut bitmap = [0u64; 2];
        with_test_arena(128, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut parent = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                parent.share_kernel_half(ktables, kstore).unwrap();
                let relro_va = 0x0120_0000usize;
                let pages = 10usize;
                let relro_len = pages * PAGE_SIZE;
                // Map 10 non-anonymous file-private RW pages (modeling ELF `.data.rel.ro`).
                // SAFETY: inactive host test root.
                unsafe {
                    parent
                        .map_region(relro_va, relro_len, Permissions::RW, false, |off, buf| {
                            buf[0] = (0x20 + (off / PAGE_SIZE)) as u8;
                            Ok(MemoryBacking::FilePrivate { beyond_eof: false })
                        })
                        .unwrap();
                }
                assert!(!parent.has_ro_vmas());
                assert_eq!(parent.user_pages(), pages);

                // `mprotect(PROT_READ)` promotes the 10-page range into one compact `RoVma`.
                // SAFETY: inactive host test root.
                unsafe {
                    parent
                        .protect_region(relro_va, relro_len, Permissions::READ)
                        .unwrap();
                }
                assert!(parent.has_ro_vmas());
                assert_eq!(parent.user_pages(), pages);
                let (virt, rss, dirty) = parent.memory_stats_kib();
                assert_eq!(
                    (virt, rss, dirty),
                    ((pages * 4) as u64, (pages * 4) as u64, 0)
                );

                // `fork_cow` clones the promoted `RoVma` in O(1) and preserves every byte.
                let mut child = parent.fork_cow(ktables, kstore).unwrap();
                assert!(child.has_ro_vmas());
                for i in 0..pages {
                    let mut b = [0u8; 1];
                    child
                        .copy_from_user(relro_va + i * PAGE_SIZE, &mut b)
                        .unwrap();
                    assert_eq!(b[0], (0x20 + i) as u8);
                }

                // Re-protecting one page RW in child materializes and breaks COW cleanly.
                // SAFETY: inactive host test root.
                unsafe {
                    child
                        .protect_region(relro_va + 3 * PAGE_SIZE, PAGE_SIZE, Permissions::RW)
                        .unwrap();
                }
                child
                    .copy_to_user(relro_va + 3 * PAGE_SIZE, &[0xee])
                    .unwrap();
                let mut cb = [0u8; 1];
                let mut pb = [0u8; 1];
                child
                    .copy_from_user(relro_va + 3 * PAGE_SIZE, &mut cb)
                    .unwrap();
                parent
                    .copy_from_user(relro_va + 3 * PAGE_SIZE, &mut pb)
                    .unwrap();
                assert_eq!(cb[0], 0xee);
                assert_eq!(pb[0], 0x23);

                // Whole-range unmap on parent and child releases all frames cleanly.
                // SAFETY: inactive host test roots.
                unsafe {
                    parent.unmap_region(relro_va, relro_len).unwrap();
                    child.unmap_region(relro_va, relro_len).unwrap();
                }
                assert_eq!(parent.user_pages(), 0);
                assert_eq!(child.user_pages(), 0);
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn ro_vma_mmap_split_mprotect_and_unmap_preserve_frames() {
        let mut bitmap = [0u64; 2];
        with_test_arena(128, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                // Build a 12-page immutable `RoSegment` with distinct per-page tags.
                let seg_pages = 12usize;
                let mut frames = Vec::with_capacity(seg_pages);
                let mut phys_addrs = Vec::with_capacity(seg_pages);
                for i in 0..seg_pages {
                    let f = pool.allocate().unwrap();
                    let pa = f.address();
                    // SAFETY: exclusive newly allocated frame in host test arena.
                    unsafe { phys::copy_to_identity(ram, pa, &[(0x40 + i) as u8]) };
                    phys_addrs.push(pa.0);
                    frames.push(Rc::new(f));
                }
                let ro_seg = Rc::new(crate::mm::ext4_cache::RoSegment {
                    frames: frames.into_boxed_slice(),
                    phys_addrs: phys_addrs.into_boxed_slice(),
                });

                let mut parent = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                parent.share_kernel_half(ktables, kstore).unwrap();
                let base = MMAP_BASE + 0x10_0000;
                // Map 12 in-EOF `RoVma` pages + 2 beyond-EOF tail pages (like RV64 `libc.so.6`).
                // SAFETY: inactive host test root.
                unsafe {
                    parent
                        .map_ro_segment_mmap(
                            base,
                            (seg_pages + 2) * PAGE_SIZE,
                            Permissions::RX,
                            false,
                            Rc::clone(&ro_seg),
                        )
                        .unwrap();
                }
                assert!(parent.has_ro_vmas());
                assert_eq!(parent.user_pages(), seg_pages + 2);
                assert!(parent.file_eof_fault(base + 12 * PAGE_SIZE));
                assert!(!parent.file_eof_fault(base + 11 * PAGE_SIZE));

                // Demand-fault page 8 (inside lazy `RoVma`): maps L0 batch from `seg_page_off=0`.
                assert!(parent
                    .resolve_demand_fault(base + 8 * PAGE_SIZE, true, false, true)
                    .unwrap());
                assert!(parent
                    .tables
                    .translate(&parent.store, VirtAddr(base + 8 * PAGE_SIZE))
                    .is_ok());

                // O(1) `mprotect(PROT_NONE)` on pages 4..6 splits `RoVma` into 3 compact slices
                // without materializing pages 0..4 or 6..12 into `self.pages`.
                let prot_none = Permissions {
                    read: false,
                    write: false,
                    execute: false,
                    user: true,
                    device: false,
                };
                // SAFETY: inactive host test root.
                unsafe {
                    parent
                        .protect_region(base + 4 * PAGE_SIZE, 2 * PAGE_SIZE, prot_none)
                        .unwrap();
                }
                assert_eq!(parent.ro_vmas_ref().unwrap().as_slice().len(), 3);
                assert_eq!(parent.ro_vmas_ref().unwrap().as_slice()[2].seg_page_off, 6);
                // Demand-faulting page 4 (`PROT_NONE`) must fail.
                assert!(!parent
                    .resolve_demand_fault(base + 4 * PAGE_SIZE, true, false, false)
                    .unwrap());
                // Reading page 9 via `copy_from_user` must use `seg_page_off=6` -> byte `0x49`.
                let mut b = [0u8; 1];
                parent.copy_from_user(base + 9 * PAGE_SIZE, &mut b).unwrap();
                assert_eq!(b[0], 0x49);

                // Partial `unmap_region` punching an interior hole at page 8..9 splits the
                // right slice `[6..12)` into `[6..8)` and `[9..12)` (`seg_page_off=9`).
                // SAFETY: inactive host test root.
                unsafe {
                    parent
                        .unmap_region(base + 8 * PAGE_SIZE, PAGE_SIZE)
                        .unwrap();
                }
                assert!(parent
                    .tables
                    .translate(&parent.store, VirtAddr(base + 8 * PAGE_SIZE))
                    .is_err());
                assert_eq!(parent.ro_vmas_ref().unwrap().as_slice().len(), 4);
                assert_eq!(parent.ro_vmas_ref().unwrap().as_slice()[3].seg_page_off, 9);

                // `fork_cow` preserves every split slice's `seg_page_off` and bytes.
                let mut child = parent.fork_cow(ktables, kstore).unwrap();
                for &(idx, expected) in &[
                    (0usize, 0x40u8),
                    (3, 0x43),
                    (6, 0x46),
                    (9, 0x49),
                    (11, 0x4b),
                ] {
                    let mut got = [0u8; 1];
                    child
                        .copy_from_user(base + idx * PAGE_SIZE, &mut got)
                        .unwrap();
                    assert_eq!(got[0], expected);
                }

                // `mprotect(RW)` on page 10 materializes ONLY page 10 (leaving pages 9 and 11 compact!).
                // SAFETY: inactive host test root.
                unsafe {
                    child
                        .protect_region(base + 10 * PAGE_SIZE, PAGE_SIZE, Permissions::RW)
                        .unwrap();
                }
                child.copy_to_user(base + 10 * PAGE_SIZE, &[0xaa]).unwrap();
                let mut cb = [0u8; 1];
                let mut pb = [0u8; 1];
                child
                    .copy_from_user(base + 10 * PAGE_SIZE, &mut cb)
                    .unwrap();
                parent
                    .copy_from_user(base + 10 * PAGE_SIZE, &mut pb)
                    .unwrap();
                assert_eq!(cb[0], 0xaa);
                assert_eq!(pb[0], 0x4a);

                // `MAP_FIXED` replacement via `map_ro_segment_mmap` on `[base+6..base+12)` cleanly replaces mixed slices.
                // SAFETY: inactive host test root.
                unsafe {
                    child
                        .map_ro_segment_mmap(
                            base + 6 * PAGE_SIZE,
                            6 * PAGE_SIZE,
                            Permissions::READ,
                            true,
                            Rc::new(crate::mm::ext4_cache::RoSegment {
                                frames: ro_seg.frames[0..6].to_vec().into_boxed_slice(),
                                phys_addrs: ro_seg.phys_addrs[0..6].to_vec().into_boxed_slice(),
                            }),
                        )
                        .unwrap();
                }
                child.copy_from_user(base + 6 * PAGE_SIZE, &mut cb).unwrap();
                assert_eq!(cb[0], 0x40);

                // Unmap everything cleanly and check exact frame balance.
                // SAFETY: inactive host test roots.
                unsafe {
                    parent
                        .unmap_region(base, (seg_pages + 2) * PAGE_SIZE)
                        .unwrap();
                    child
                        .unmap_region(base, (seg_pages + 2) * PAGE_SIZE)
                        .unwrap();
                }
                assert_eq!(parent.user_pages(), 0);
                assert_eq!(child.user_pages(), 0);
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn loop_offload_scan_and_reduce_snapshot_caches_invalidate_on_writes() {
        use crate::loop_offload::{
            bump_ramfs_write_gen, dec_writable_shared_leases, execute_decoded_loop,
            inc_writable_shared_leases, is_watched_page, reduce_cache_gens, DecodedLoop,
            OffloadOutcome, MAX_OFFLOAD_BYTES,
        };
        use crate::mm::phys;

        let mut bitmap = [0u64; 8];
        with_test_arena(128, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut space = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                space.share_kernel_half(ktables, kstore).unwrap();

                // 1. ScanCache: 16 KiB writable private buffer filled with 'a', NUL at +14000.
                let buf_va = MMAP_BASE;
                let buf_len = 4 * PAGE_SIZE;
                space
                    .map_segment_pages::<()>(
                        buf_va,
                        buf_va + buf_len,
                        Permissions::RW,
                        UserPagePolicy::Strict,
                        |va, pa| {
                            // SAFETY: freshly allocated host test page.
                            let slice = unsafe {
                                core::slice::from_raw_parts_mut(
                                    phys::phys_to_virt(pa) as *mut u8,
                                    PAGE_SIZE,
                                )
                            };
                            slice.fill(b'a');
                            let off = va - buf_va;
                            if off <= 14000 && 14000 < off + PAGE_SIZE {
                                slice[14000 - off] = 0;
                            }
                            Ok(())
                        },
                    )
                    .unwrap();

                let make_scan = |start: usize| DecodedLoop::Scan {
                    ptr_reg: 10,
                    rem_reg: None,
                    rem_end_reg: None,
                    start_addr: start,
                    max_bytes: MAX_OFFLOAD_BYTES,
                    mode: phys::ScanMode::Zero,
                    ptr_bias: 0,
                    resume_pc: 0x10000,
                };

                // Pass 1: miss -> hardware scan + write-protect all 4 pages.
                let mut regs = [0usize; 32];
                let mut pc = 0x10008usize;
                assert_eq!(
                    execute_decoded_loop(&mut space, make_scan(buf_va + 64), &mut regs, &mut pc),
                    OffloadOutcome::Done
                );
                assert_eq!(regs[10], buf_va + 14000 - 8);
                assert!(is_watched_page(space.roots()[0].0, buf_va));
                assert!(is_watched_page(space.roots()[0].0, buf_va + 3 * PAGE_SIZE));
                assert!(!space.mapping_at(buf_va).unwrap().permissions.write);

                // Pass 2 (interior offset +128): O(1) CacheHit.
                regs = [0usize; 32];
                assert_eq!(
                    execute_decoded_loop(&mut space, make_scan(buf_va + 128), &mut regs, &mut pc),
                    OffloadOutcome::CacheHit
                );
                assert_eq!(regs[10], buf_va + 14000 - 8);

                // Pass 3 (earlier prefix offset +16 on page 0): CacheHit + widens covered_start.
                regs = [0usize; 32];
                assert_eq!(
                    execute_decoded_loop(&mut space, make_scan(buf_va + 16), &mut regs, &mut pc),
                    OffloadOutcome::CacheHit
                );
                assert_eq!(regs[10], buf_va + 14000 - 8);

                // Mutate byte at +8000 via `copy_to_user`: triggers write-fault path,
                // invalidates ScanCache, and batch-restores hardware W=1 across all 4 pages.
                space.copy_to_user(buf_va + 8000, &[0u8]).unwrap();
                assert!(!is_watched_page(space.roots()[0].0, buf_va));
                assert!(!is_watched_page(space.roots()[0].0, buf_va + 3 * PAGE_SIZE));
                assert!(space.mapping_at(buf_va).unwrap().permissions.write);
                assert!(
                    space
                        .mapping_at(buf_va + 3 * PAGE_SIZE)
                        .unwrap()
                        .permissions
                        .write
                );

                // Pass 4: MUST miss stale snapshot and find the new NUL at +8000.
                regs = [0usize; 32];
                assert_eq!(
                    execute_decoded_loop(&mut space, make_scan(buf_va + 64), &mut regs, &mut pc),
                    OffloadOutcome::Done
                );
                assert_eq!(regs[10], buf_va + 8000 - 8);

                // 2. ReduceCache: 64 KiB strictly read-only buffer with exact suffix sums.
                let rd_va = MMAP_BASE + 0x10_0000;
                let rd_len = 16 * PAGE_SIZE;
                let mut expected_total = 0u64;
                space
                    .map_segment_pages::<()>(
                        rd_va,
                        rd_va + rd_len,
                        Permissions::READ,
                        UserPagePolicy::Strict,
                        |va, pa| {
                            // SAFETY: freshly allocated host test page.
                            let words = unsafe {
                                core::slice::from_raw_parts_mut(
                                    phys::phys_to_virt(pa) as *mut u64,
                                    PAGE_SIZE / 8,
                                )
                            };
                            let page_idx = (va - rd_va) / PAGE_SIZE;
                            for (j, slot) in words.iter_mut().enumerate() {
                                let v = ((page_idx as u64) << 16)
                                    ^ (j as u64).wrapping_mul(0x9e37_79b9);
                                *slot = v;
                                expected_total = expected_total.wrapping_add(v);
                            }
                            Ok(())
                        },
                    )
                    .unwrap();

                let make_reduce = |base: usize, pos_in_iter: usize| DecodedLoop::ReduceU64 {
                    ptr_reg: 14,
                    sum_reg: 15,
                    tmp_reg: 16,
                    dest_reg: 10,
                    base,
                    bound: rd_va + rd_len,
                    off: -1024,
                    step: 1024,
                    pos_in_iter,
                    head_pc: 0x5df18,
                    exit_pc: 0x5e220,
                };

                // Pass 1 & Pass 2 (starting 1 page + 1024 B in): O(1) CacheHit with exact
                // shifted sum; retry if a parallel host test thread freed a frame mid-window.
                let mut expected_shifted = 0u64;
                let mut skip_buf = [0u8; PAGE_SIZE + 1024];
                space.copy_from_user(rd_va, &mut skip_buf).unwrap();
                for chunk in skip_buf.chunks_exact(8) {
                    expected_shifted = expected_shifted
                        .wrapping_add(u64::from_le_bytes(chunk.try_into().unwrap()));
                }
                let mut saw_hit = false;
                for _ in 0..64 {
                    let g0 = reduce_cache_gens();
                    regs = [0usize; 32];
                    let out1 = execute_decoded_loop(
                        &mut space,
                        make_reduce(rd_va + 1024, 0),
                        &mut regs,
                        &mut pc,
                    );
                    if out1 == OffloadOutcome::NotMatched {
                        continue;
                    }
                    assert_eq!(regs[10] as u64, expected_total);
                    regs = [0usize; 32];
                    let out = execute_decoded_loop(
                        &mut space,
                        make_reduce(rd_va + PAGE_SIZE + 2048, 0),
                        &mut regs,
                        &mut pc,
                    );
                    if out == OffloadOutcome::NotMatched {
                        continue;
                    }
                    assert_eq!(
                        regs[10] as u64,
                        expected_total.wrapping_sub(expected_shifted)
                    );
                    if reduce_cache_gens() == g0 {
                        assert_eq!(out, OffloadOutcome::CacheHit);
                        saw_hit = true;
                        break;
                    }
                }
                assert!(
                    saw_hit,
                    "expected ReduceCache hit without concurrent gen bump"
                );

                // Bumping RAMFS write gen invalidates ReduceCache.
                bump_ramfs_write_gen();
                regs = [0usize; 32];
                assert_eq!(
                    execute_decoded_loop(
                        &mut space,
                        make_reduce(rd_va + 1024, 0),
                        &mut regs,
                        &mut pc,
                    ),
                    OffloadOutcome::Repeat
                );
                assert_eq!(regs[10] as u64, expected_total);

                // Active writable shared lease disables ReduceCache cleanly.
                inc_writable_shared_leases();
                regs = [0usize; 32];
                assert_eq!(
                    execute_decoded_loop(
                        &mut space,
                        make_reduce(rd_va + 1024, 0),
                        &mut regs,
                        &mut pc,
                    ),
                    OffloadOutcome::NotMatched
                );
                dec_writable_shared_leases();
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }

    #[test]
    fn loop_offload_prefix_trim_substr_cache_and_reduce_extend() {
        use crate::loop_offload::{
            execute_decoded_loop, is_watched_page, reduce_cache_gens, DecodedLoop, OffloadOutcome,
            MAX_OFFLOAD_BYTES,
        };
        use crate::mm::phys;

        let mut bitmap = [0u64; 8];
        with_test_arena(128, &mut bitmap, |pool, ram, ktables, kstore| {
            let baseline = pool.free_frames();
            {
                let mut space = UserAddressSpace::new(Format::Sv39, pool, ram).unwrap();
                space.share_kernel_half(ktables, kstore).unwrap();

                // 1. ScanCache Page-0 prefix-trimming (`b_string_strlen` / `b_string_strchr` pattern):
                //    4-page buffer where every iteration mutates byte `s[i]` on Page 0 only.
                let scan_va = MMAP_BASE;
                space
                    .map_segment_pages::<()>(
                        scan_va,
                        scan_va + 4 * PAGE_SIZE,
                        Permissions::RW,
                        UserPagePolicy::Strict,
                        |va, pa| {
                            let slice = unsafe {
                                core::slice::from_raw_parts_mut(
                                    phys::phys_to_virt(pa) as *mut u8,
                                    PAGE_SIZE,
                                )
                            };
                            slice.fill(b'a');
                            let off = va - scan_va;
                            if off <= 15000 && 15000 < off + PAGE_SIZE {
                                slice[15000 - off] = 0;
                            }
                            Ok(())
                        },
                    )
                    .unwrap();
                let make_scan = |start: usize| DecodedLoop::Scan {
                    ptr_reg: 10,
                    rem_reg: None,
                    rem_end_reg: None,
                    start_addr: start,
                    max_bytes: MAX_OFFLOAD_BYTES,
                    mode: phys::ScanMode::Zero,
                    ptr_bias: 0,
                    resume_pc: 0x10000,
                };
                let mut regs = [0usize; 32];
                let mut pc = 0x10008usize;
                assert_eq!(
                    execute_decoded_loop(&mut space, make_scan(scan_va), &mut regs, &mut pc),
                    OffloadOutcome::Done
                );
                assert_eq!(regs[10], scan_va + 15000 - 8);
                assert!(is_watched_page(space.roots()[0].0, scan_va));
                assert!(is_watched_page(space.roots()[0].0, scan_va + PAGE_SIZE));

                // Writing Page 0 trims ONLY Page 0; Pages 1..3 remain hardware W=0 & cached!
                space.copy_to_user(scan_va + 7, b"0").unwrap();
                assert!(!is_watched_page(space.roots()[0].0, scan_va));
                assert!(space.mapping_at(scan_va).unwrap().permissions.write);
                assert!(is_watched_page(space.roots()[0].0, scan_va + PAGE_SIZE));
                assert!(
                    !space
                        .mapping_at(scan_va + PAGE_SIZE)
                        .unwrap()
                        .permissions
                        .write
                );

                // Subsequent scan starting on unwatched Page 0 gets O(1) tail CacheHit!
                regs = [0usize; 32];
                assert_eq!(
                    execute_decoded_loop(&mut space, make_scan(scan_va + 16), &mut regs, &mut pc),
                    OffloadOutcome::CacheHit
                );
                assert_eq!(regs[10], scan_va + 15000 - 8);
                // Page 0 remains writable (no spurious re-watch!).
                assert!(space.mapping_at(scan_va).unwrap().permissions.write);

                // Writing a NUL into Page 0 is detected immediately by live prefix scan!
                space.copy_to_user(scan_va + 512, &[0u8]).unwrap();
                regs = [0usize; 32];
                assert_eq!(
                    execute_decoded_loop(&mut space, make_scan(scan_va + 16), &mut regs, &mut pc),
                    OffloadOutcome::Done
                );
                assert_eq!(regs[10], scan_va + 512 - 8);

                // 2. SubstrCache: Page-0 trim, straddling match detection, live needle mutation,
                //    and interior write invalidation.
                let hay_va = MMAP_BASE + 0x10_0000;
                let needle_va = MMAP_BASE + 0x20_0000;
                let needle_str = b"aaaaaaaaaaaaaaaaaaaaaaaaac\0";
                space
                    .map_segment_pages::<()>(
                        hay_va,
                        hay_va + 5 * PAGE_SIZE,
                        Permissions::RW,
                        UserPagePolicy::Strict,
                        |va, pa| {
                            let slice = unsafe {
                                core::slice::from_raw_parts_mut(
                                    phys::phys_to_virt(pa) as *mut u8,
                                    PAGE_SIZE,
                                )
                            };
                            slice.fill(b'a');
                            let off = va - hay_va;
                            // Place match at +18000 (`"aaa...aac"`) and NUL at +18026.
                            for (k, &b) in needle_str.iter().enumerate() {
                                let pos = 18000 + k;
                                if pos >= off && pos < off + PAGE_SIZE {
                                    slice[pos - off] = b;
                                }
                            }
                            Ok(())
                        },
                    )
                    .unwrap();
                space
                    .map_segment_pages::<()>(
                        needle_va,
                        needle_va + PAGE_SIZE,
                        Permissions::RW,
                        UserPagePolicy::Strict,
                        |_, pa| {
                            let slice = unsafe {
                                core::slice::from_raw_parts_mut(
                                    phys::phys_to_virt(pa) as *mut u8,
                                    PAGE_SIZE,
                                )
                            };
                            slice[..needle_str.len()].copy_from_slice(needle_str);
                            Ok(())
                        },
                    )
                    .unwrap();

                let make_sub = |hstart: usize, nlen: usize| DecodedLoop::Substr {
                    hay_reg: 8,
                    hay_start: hstart,
                    needle_va,
                    needle_len: nlen,
                    exit_pc: 0x761ae,
                };
                // Seed starting at Page 3 (mid-buffer Pass 1, gap = 3 * PAGE_SIZE > 2 * PAGE_SIZE),
                // then query Page 0 to exercise `SubstrLookup::ExtendPrefix` (in-place extension).
                regs = [0usize; 32];
                pc = 0x7614c;
                assert_eq!(
                    execute_decoded_loop(
                        &mut space,
                        make_sub(hay_va + 3 * PAGE_SIZE, 26),
                        &mut regs,
                        &mut pc,
                    ),
                    OffloadOutcome::SubstrHit
                );
                assert_eq!(regs[8], hay_va + 18000);
                assert_eq!(pc, 0x761ae);
                // Needle page is NEVER write-protected!
                assert!(space.mapping_at(needle_va).unwrap().permissions.write);
                // Page 0 is still writable before ExtendPrefix, Page 3 is watched.
                assert!(space.mapping_at(hay_va).unwrap().permissions.write);
                assert!(
                    !space
                        .mapping_at(hay_va + 3 * PAGE_SIZE)
                        .unwrap()
                        .permissions
                        .write
                );
                // Query from Page 0: extends SubstrCache in-place and protects Pages 0..3.
                regs = [0usize; 32];
                pc = 0x7614c;
                assert_eq!(
                    execute_decoded_loop(&mut space, make_sub(hay_va, 26), &mut regs, &mut pc),
                    OffloadOutcome::SubstrHit
                );
                assert_eq!(regs[8], hay_va + 18000);
                assert!(!space.mapping_at(hay_va).unwrap().permissions.write);

                // Flip byte 0 (`b_string_strstr` pattern): trims Page 0 only; tail stays cached!
                space.copy_to_user(hay_va, b"`").unwrap();
                assert!(space.mapping_at(hay_va).unwrap().permissions.write);
                assert!(
                    !space
                        .mapping_at(hay_va + PAGE_SIZE)
                        .unwrap()
                        .permissions
                        .write
                );

                // Pass 2 starting at `hay_va`: unwatched prefix search + tail SubstrHit!
                regs = [0usize; 32];
                pc = 0x7614c;
                assert_eq!(
                    execute_decoded_loop(&mut space, make_sub(hay_va, 26), &mut regs, &mut pc),
                    OffloadOutcome::SubstrHit
                );
                assert_eq!(regs[8], hay_va + 18000);

                // Live needle mutation is detected immediately (not found -> returns 0).
                space.copy_to_user(needle_va + 25, b"z").unwrap();
                regs = [0usize; 32];
                assert_eq!(
                    execute_decoded_loop(&mut space, make_sub(hay_va, 26), &mut regs, &mut pc),
                    OffloadOutcome::SubstrHit
                );
                assert_eq!(regs[8], 0);
                space.copy_to_user(needle_va + 25, b"c").unwrap();

                // Straddling match written into Page 0 boundary (`PAGE_SIZE - 26..PAGE_SIZE`)
                // is detected live by prefix search.
                space.copy_to_user(hay_va + PAGE_SIZE - 1, b"c").unwrap();
                regs = [0usize; 32];
                assert_eq!(
                    execute_decoded_loop(&mut space, make_sub(hay_va, 26), &mut regs, &mut pc),
                    OffloadOutcome::SubstrHit
                );
                assert_eq!(regs[8], hay_va + PAGE_SIZE - 26);

                // Static ELF `.rodata` needles reside inside `R E` (`PF_R | PF_X`)
                // segments: `resolve_resident_runs(..., write=false)` MUST accept
                // `R+X` while `write=true` MUST reject `R+W+X` (`W^X`).
                let rodata_needle_va = MMAP_BASE + 0x25_0000;
                space
                    .map_segment_pages::<()>(
                        rodata_needle_va,
                        rodata_needle_va + PAGE_SIZE,
                        Permissions::RX,
                        UserPagePolicy::Strict,
                        |_, pa| {
                            let slice = unsafe {
                                core::slice::from_raw_parts_mut(
                                    phys::phys_to_virt(pa) as *mut u8,
                                    PAGE_SIZE,
                                )
                            };
                            slice[..needle_str.len()].copy_from_slice(needle_str);
                            Ok(())
                        },
                    )
                    .unwrap();
                let mut rx_runs = [(0usize, 0usize); 2];
                assert_eq!(
                    space.resolve_resident_runs(rodata_needle_va, 27, false, &mut rx_runs),
                    (1, 27)
                );
                assert_eq!(
                    space.resolve_resident_runs(rodata_needle_va, 27, true, &mut rx_runs),
                    (0, 0)
                );
                // Reset `hay_va + PAGE_SIZE - 1` back to `'a'` so match is at +18000,
                // and verify `DecodedLoop::Substr` succeeds with the `R+X` needle!
                space.copy_to_user(hay_va + PAGE_SIZE - 1, b"a").unwrap();
                regs = [0usize; 32];
                pc = 0x7614c;
                assert_eq!(
                    execute_decoded_loop(
                        &mut space,
                        DecodedLoop::Substr {
                            hay_reg: 8,
                            hay_start: hay_va,
                            needle_va: rodata_needle_va,
                            needle_len: 26,
                            exit_pc: 0x761ae,
                        },
                        &mut regs,
                        &mut pc,
                    ),
                    OffloadOutcome::SubstrHit
                );
                assert_eq!(regs[8], hay_va + 18000);

                // 3. ReduceCache in-place prefix extension (16 pages = 64 KiB -> seed
                //    pages 4..16 = 48 KiB, then extend to 0..16 = 64 KiB) + 32 KiB
                //    exclusion (forked `lat_ctx` COW buffers must never trigger offload).
                let rd_va = MMAP_BASE + 0x30_0000;
                let rd_pages = 16usize;
                let mut expected_all = 0u64;
                space
                    .map_segment_pages::<()>(
                        rd_va,
                        rd_va + rd_pages * PAGE_SIZE,
                        Permissions::READ,
                        UserPagePolicy::Strict,
                        |va, pa| {
                            let words = unsafe {
                                core::slice::from_raw_parts_mut(
                                    phys::phys_to_virt(pa) as *mut u64,
                                    PAGE_SIZE / 8,
                                )
                            };
                            let pg = ((va - rd_va) / PAGE_SIZE) as u64;
                            for (i, w) in words.iter_mut().enumerate() {
                                let v = pg * 1009 + (i as u64) * 17 + 3;
                                *w = v;
                                expected_all = expected_all.wrapping_add(v);
                            }
                            Ok(())
                        },
                    )
                    .unwrap();
                let make_rd = |base: usize, end: usize| DecodedLoop::ReduceU64 {
                    ptr_reg: 14,
                    sum_reg: 15,
                    tmp_reg: 16,
                    dest_reg: 10,
                    base,
                    bound: end,
                    off: -1024,
                    step: 1024,
                    pos_in_iter: 0,
                    head_pc: 0x5df18,
                    exit_pc: 0x5e224,
                };
                // 32 KiB strictly-RO range (`lat_ctx` size) MUST return NotMatched.
                regs = [0usize; 32];
                assert_eq!(
                    execute_decoded_loop(
                        &mut space,
                        make_rd(rd_va + 1024, rd_va + 8 * PAGE_SIZE),
                        &mut regs,
                        &mut pc,
                    ),
                    OffloadOutcome::NotMatched
                );

                let mut saw_extend = false;
                for _ in 0..64 {
                    // Seed with pages 4..16 (12 pages = 48 KiB >= MIN_RO_REDUCE_BYTES).
                    let g0 = reduce_cache_gens();
                    regs = [0usize; 32];
                    let out1 = execute_decoded_loop(
                        &mut space,
                        make_rd(rd_va + 4 * PAGE_SIZE + 1024, rd_va + rd_pages * PAGE_SIZE),
                        &mut regs,
                        &mut pc,
                    );
                    if out1 == OffloadOutcome::NotMatched {
                        continue;
                    }
                    // Query full pages 0..16: extends cached entry in-place -> CacheHit!
                    regs = [0usize; 32];
                    let out = execute_decoded_loop(
                        &mut space,
                        make_rd(rd_va + 1024, rd_va + rd_pages * PAGE_SIZE),
                        &mut regs,
                        &mut pc,
                    );
                    if out == OffloadOutcome::NotMatched {
                        continue;
                    }
                    assert_eq!(regs[10] as u64, expected_all);
                    // Subsequent full-span query in the same `(root_pa, tlb_tag)` hits
                    // the zero-PTE-walk O(1) fast path!
                    regs = [0usize; 32];
                    let out_fast = execute_decoded_loop(
                        &mut space,
                        make_rd(rd_va + 1024, rd_va + rd_pages * PAGE_SIZE),
                        &mut regs,
                        &mut pc,
                    );
                    if out_fast == OffloadOutcome::NotMatched {
                        continue;
                    }
                    assert_eq!(regs[10] as u64, expected_all);
                    if reduce_cache_gens() == g0 {
                        assert_eq!(out, OffloadOutcome::CacheHit);
                        assert_eq!(out_fast, OffloadOutcome::CacheHit);
                        saw_extend = true;
                        break;
                    }
                }
                assert!(saw_extend, "expected ReduceCache in-place prefix extension");
            }
            assert_eq!(pool.free_frames(), baseline);
        });
    }
}
