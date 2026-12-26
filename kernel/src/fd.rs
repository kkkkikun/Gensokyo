//! Bounded descriptor tables and shared open descriptions, with RAII release.
//!
//! One non-Send pool lives outside the process family. Handles borrow it, so
//! neither the pool nor a description can disappear while a descriptor owns
//! it. Dup/fork share offsets/status; descriptor flags remain per descriptor.
//! RefCell borrows must finish before entering U or invoking another handle
//! operation. This is single-hart/non-preemptible S-mode state, not an SMP lock.

use alloc::vec::Vec;
use core::cell::{Cell, RefCell, RefMut};
use core::marker::PhantomData;

pub const MAX_FDS: usize = 256;
pub const MAX_OPEN_FILES: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    BadFd,
    InvalidMinimum,
    TableFull,
    OpenFilesFull,
    NoMemory,
    RefOverflow,
}

pub struct Description<T> {
    pub object: T,
    pub offset: u64,
    pub status_flags: u32,
    references: usize,
}

pub struct OpenFiles<T> {
    slots: RefCell<Vec<Option<Description<T>>>>,
    live: Cell<usize>,
    free_hint: Cell<usize>,
    _hart: PhantomData<*mut ()>,
}

impl<T> OpenFiles<T> {
    pub fn new() -> Result<Self, Error> {
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(MAX_OPEN_FILES)
            .map_err(|_| Error::NoMemory)?;
        slots.resize_with(MAX_OPEN_FILES, || None);
        Ok(Self {
            slots: RefCell::new(slots),
            live: Cell::new(0),
            free_hint: Cell::new(0),
            _hart: PhantomData,
        })
    }

    fn open(&self, object: T, status_flags: u32) -> Result<Handle<'_, T>, Error> {
        if self.live.get() >= MAX_OPEN_FILES {
            return Err(Error::OpenFilesFull);
        }
        let mut slots = self.slots.borrow_mut();
        let hint = self.free_hint.get().min(MAX_OPEN_FILES);
        let index = slots[hint..]
            .iter()
            .position(Option::is_none)
            .map(|off| hint + off)
            .or_else(|| slots[..hint].iter().position(Option::is_none))
            .ok_or(Error::OpenFilesFull)?;
        slots[index] = Some(Description {
            object,
            offset: 0,
            status_flags,
            references: 1,
        });
        self.live.set(self.live.get() + 1);
        self.free_hint.set(index + 1);
        Ok(Handle { pool: self, index })
    }

    #[inline(never)]
    fn find_free_slot_cold(slots: &[Option<Description<T>>], hint: usize) -> Option<usize> {
        let clamped = hint.min(MAX_OPEN_FILES);
        slots[clamped..]
            .iter()
            .position(Option::is_none)
            .map(|off| clamped + off)
            .or_else(|| slots[..clamped].iter().position(Option::is_none))
    }

    /// Sole-hart SIE=0 fast open bypassing `RefCell` borrow guards, checking
    /// `free_hint` first (100% hit on open/close bursts) and returning both the
    /// owning handle and a direct pointer to the newly installed `Description<T>`.
    ///
    /// # Safety
    /// Caller must run on the sole hart with interrupts disabled and hold no
    /// active `RefCell` borrow on `self.slots`.
    #[inline(always)]
    unsafe fn open_raw(
        &self,
        object: T,
        status_flags: u32,
    ) -> Result<(Handle<'_, T>, *mut Description<T>), Error> {
        let live = self.live.get();
        if live >= MAX_OPEN_FILES {
            return Err(Error::OpenFilesFull);
        }
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `self.slots`.
        let slots = unsafe { &mut *self.slots.as_ptr() };
        let hint = self.free_hint.get();
        let index = if hint < MAX_OPEN_FILES && unsafe { slots.get_unchecked(hint).is_none() } {
            hint
        } else {
            Self::find_free_slot_cold(slots, hint).ok_or(Error::OpenFilesFull)?
        };
        // SAFETY: `slots[index]` was verified `None` above, so `ptr::write`
        // installs `Some(Description)` without running any old-value drop glue.
        let slot = unsafe { slots.get_unchecked_mut(index) };
        unsafe {
            core::ptr::write(
                slot,
                Some(Description {
                    object,
                    offset: 0,
                    status_flags,
                    references: 1,
                }),
            );
        }
        let desc_ptr = unsafe { slot.as_mut().unwrap_unchecked() as *mut Description<T> };
        self.live.set(live + 1);
        self.free_hint.set(index + 1);
        Ok((Handle { pool: self, index }, desc_ptr))
    }

    pub fn live_descriptions(&self) -> usize {
        self.live.get()
    }
}

struct Handle<'a, T> {
    pool: &'a OpenFiles<T>,
    index: usize,
}

impl<T> Handle<'_, T> {
    fn duplicate(&self) -> Result<Self, Error> {
        let mut slots = self.pool.slots.borrow_mut();
        let description = slots[self.index].as_mut().expect("owned open description");
        description.references = description
            .references
            .checked_add(1)
            .ok_or(Error::RefOverflow)?;
        Ok(Self {
            pool: self.pool,
            index: self.index,
        })
    }

    fn description(&self) -> RefMut<'_, Description<T>> {
        RefMut::map(self.pool.slots.borrow_mut(), |slots| {
            slots[self.index].as_mut().expect("owned description")
        })
    }
}

impl<T> Drop for Handle<'_, T> {
    fn drop(&mut self) {
        let mut slots = self.pool.slots.borrow_mut();
        let description = slots[self.index]
            .as_mut()
            .expect("owned description on close");
        assert!(description.references != 0);
        description.references -= 1;
        if description.references == 0 {
            slots[self.index] = None;
            self.pool.live.set(self.pool.live.get() - 1);
            if self.index < self.pool.free_hint.get() {
                self.pool.free_hint.set(self.index);
            }
        }
    }
}

struct Descriptor<'a, T> {
    handle: Handle<'a, T>,
    close_on_exec: bool,
}

/// Statically dispatched sole-hart in-place teardown hook for
/// [`Table::close_cached_hit_with`] (guarantees `#[inline(always)]` without an
/// uninlined closure call or callee-saved register spills).
pub trait FastDropInPlace<T> {
    /// Release all owned fields inside `obj` in place and return `true`, or
    /// return `false` without mutating `obj`.
    ///
    /// # Safety
    /// Sole hart with SIE=0; when returning `true`, caller must overwrite the
    /// slot via `ptr::write(_, None)` without invoking `Drop` on `obj`.
    unsafe fn try_drop_in_place(obj: &mut T) -> bool;
}

/// A process-owned table. Dropping it closes all descriptors without allocating.
/// Slots live on the heap so empty process slots and kernel stacks stay small.
pub struct Table<'a, T> {
    slots: Vec<Option<Descriptor<'a, T>>>,
    /// Lower bound on the lowest unused descriptor index: invariant
    /// `∀ i < free_hint: self.slots[i].is_some()`.
    free_hint: usize,
    /// Monotonic counter bumped whenever any existing descriptor slot is closed
    /// or replaced, invalidating cached raw descriptor pointers in O(1).
    mutation_gen: u64,
}

impl<'a, T> Table<'a, T> {
    /// Preflight a side-effecting open on the sole hart. Between this check
    /// and open the caller must not schedule, re-enter FD operations or lend
    /// the pool to a callback that changes it. Open itself never allocates.
    pub fn check_open_capacity(&self, pool: &OpenFiles<T>) -> Result<(), Error> {
        self.check_open_capacity_n(pool, 1)
    }

    /// Same non-reentrant sole-hart preflight contract, for atomic fd pairs.
    pub fn check_open_capacity_n(&self, pool: &OpenFiles<T>, count: usize) -> Result<(), Error> {
        self.check_open_capacity_n_limited(pool, count, MAX_FDS)
    }
    /// User allocations pass the task's current, validated NOFILE soft bound.
    /// Existing descriptors above it remain accessible. Clamp defensively to
    /// physical storage; never interpret the limit as an open-descriptor count.
    pub fn check_open_capacity_limited(
        &self,
        pool: &OpenFiles<T>,
        limit: usize,
    ) -> Result<(), Error> {
        self.check_open_capacity_n_limited(pool, 1, limit)
    }
    pub fn check_open_capacity_n_limited(
        &self,
        pool: &OpenFiles<T>,
        count: usize,
        limit: usize,
    ) -> Result<(), Error> {
        let limit = limit.min(MAX_FDS);
        let initialized = limit.min(self.slots.len());
        let needed = count.saturating_sub(limit - initialized);
        if self.slots[..initialized]
            .iter()
            .filter(|s| s.is_none())
            .take(needed)
            .count()
            < needed
        {
            return Err(Error::TableFull);
        }
        if MAX_OPEN_FILES - pool.live.get() < count {
            return Err(Error::OpenFilesFull);
        }
        Ok(())
    }

    pub fn try_new() -> Result<Self, Error> {
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(MAX_FDS)
            .map_err(|_| Error::NoMemory)?;
        // Reserve up front so publishing an fd never allocates. The tail past
        // len is implicitly free and costs nothing at fork, exec or drop.
        Ok(Self {
            slots,
            free_hint: 0,
            mutation_gen: 1,
        })
    }

    /// Current descriptor-table mutation generation (`>= 1`).
    #[inline(always)]
    pub fn mutation_gen(&self) -> u64 {
        self.mutation_gen
    }

    #[cfg(test)]
    pub fn new() -> Self {
        Self::try_new().expect("test fd table")
    }

    fn vacant(&self, minimum: usize, limit: usize) -> Result<usize, Error> {
        let end = limit.min(MAX_FDS).min(self.slots.len());
        let start = if minimum == 0 {
            self.free_hint
        } else {
            minimum
        };
        if start < end {
            if let Some(i) = self.slots[start..end].iter().position(Option::is_none) {
                return Ok(start + i);
            }
        }
        let next = start.max(self.slots.len());
        (next < limit.min(MAX_FDS))
            .then_some(next)
            .ok_or(Error::TableFull)
    }

    #[inline(never)]
    fn grow_slots_cold(&mut self, fd: usize) {
        self.slots.resize_with(fd + 1, || None);
    }

    fn install(&mut self, fd: usize, handle: Handle<'a, T>, close_on_exec: bool) {
        debug_assert!(fd < MAX_FDS && self.slots.capacity() >= MAX_FDS);
        if fd >= self.slots.len() {
            self.grow_slots_cold(fd);
        }
        if self.slots[fd].is_some() {
            self.mutation_gen = self.mutation_gen.wrapping_add(1);
        }
        self.slots[fd] = Some(Descriptor {
            handle,
            close_on_exec,
        });
        if fd == self.free_hint {
            self.free_hint = fd + 1;
        }
    }

    /// Trusted bootstrap convenience; user operations use open_limited.
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    pub fn open(
        &mut self,
        pool: &'a OpenFiles<T>,
        object: T,
        flags: u32,
        cloexec: bool,
    ) -> Result<usize, Error> {
        self.open_limited(pool, object, flags, cloexec, MAX_FDS)
    }
    /// Return the lowest vacant descriptor index `< limit` when both the
    /// process descriptor table and the shared open-file pool have capacity for
    /// at least one new open description. Lets side-effecting `openat` preflight
    /// and publish in a single slot scan.
    #[inline]
    pub fn peek_vacant_limited(&self, pool: &OpenFiles<T>, limit: usize) -> Result<usize, Error> {
        if pool.live.get() >= MAX_OPEN_FILES {
            return Err(Error::OpenFilesFull);
        }
        self.vacant(0, limit)
    }

    /// Install a new open description at an already-verified vacant descriptor
    /// slot `fd` returned by [`Self::peek_vacant_limited`] on the sole hart
    /// with no intervening table/pool mutation.
    #[inline]
    pub fn open_at_vacant(
        &mut self,
        pool: &'a OpenFiles<T>,
        fd: usize,
        object: T,
        flags: u32,
        cloexec: bool,
    ) -> Result<usize, Error> {
        debug_assert!(fd < MAX_FDS && (fd >= self.slots.len() || self.slots[fd].is_none()));
        let handle = pool.open(object, flags)?;
        self.install(fd, handle, cloexec);
        Ok(fd)
    }

    /// Zero-call O(1) preflight check returning `(fd, pool_idx)` when both the
    /// process descriptor table's `free_hint` (already within `slots.len()`)
    /// and the shared `OpenFiles` `free_hint` point directly to vacant slots.
    ///
    /// # Safety
    /// Sole hart with SIE=0 and no active `RefCell` borrow on `pool.slots`.
    #[inline(always)]
    pub unsafe fn peek_vacant_hit(
        &self,
        pool: &OpenFiles<T>,
        limit: usize,
    ) -> Option<(usize, usize)> {
        if pool.live.get() >= MAX_OPEN_FILES {
            return None;
        }
        let fd = self.free_hint;
        let end = limit.min(MAX_FDS).min(self.slots.len());
        if fd >= end || unsafe { self.slots.get_unchecked(fd).is_some() } {
            return None;
        }
        let pool_idx = pool.free_hint.get();
        if pool_idx >= MAX_OPEN_FILES {
            return None;
        }
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `pool.slots`.
        let pslots = unsafe { &*pool.slots.as_ptr() };
        if unsafe { pslots.get_unchecked(pool_idx).is_some() } {
            return None;
        }
        Some((fd, pool_idx))
    }

    /// Zero-call O(1) install into verified vacant `(fd, pool_idx)` returned by
    /// [`Self::peek_vacant_hit`] with no intervening table/pool mutation.
    ///
    /// # Safety
    /// Sole hart with SIE=0, no active `RefCell` borrow on `pool.slots`, and
    /// `(fd, pool_idx)` just validated vacant by `peek_vacant_hit`.
    #[inline(always)]
    pub unsafe fn install_vacant_hit(
        &mut self,
        pool: &'a OpenFiles<T>,
        fd: usize,
        pool_idx: usize,
        object: T,
        flags: u32,
        cloexec: bool,
    ) -> *mut Description<T> {
        // SAFETY: `pool_idx < MAX_OPEN_FILES` and verified `None`.
        let pslots = unsafe { &mut *pool.slots.as_ptr() };
        let pslot = unsafe { pslots.get_unchecked_mut(pool_idx) };
        unsafe {
            core::ptr::write(
                pslot,
                Some(Description {
                    object,
                    offset: 0,
                    status_flags: flags,
                    references: 1,
                }),
            );
        }
        let desc_ptr = unsafe { pslot.as_mut().unwrap_unchecked() as *mut Description<T> };
        pool.live.set(pool.live.get() + 1);
        pool.free_hint.set(pool_idx + 1);
        // SAFETY: `fd < self.slots.len()` and verified `None`.
        unsafe {
            core::ptr::write(
                self.slots.get_unchecked_mut(fd),
                Some(Descriptor {
                    handle: Handle {
                        pool,
                        index: pool_idx,
                    },
                    close_on_exec: cloexec,
                }),
            );
        }
        if fd == self.free_hint {
            self.free_hint = fd + 1;
        }
        desc_ptr
    }

    /// Install a new open description at an already-verified vacant descriptor
    /// slot `fd` returned by [`Self::peek_vacant_limited`] on the sole hart
    /// with no intervening table/pool mutation, returning `(fd, desc_ptr)` so
    /// express `openat` can pre-arm `EXPRESS_ASM_CTX` with zero follow-up lookup.
    ///
    /// # Safety
    /// Caller must run on the sole hart with SIE=0 and hold no active `RefCell`
    /// borrow on `pool.slots`.
    #[inline(always)]
    pub unsafe fn open_at_vacant_raw(
        &mut self,
        pool: &'a OpenFiles<T>,
        fd: usize,
        object: T,
        flags: u32,
        cloexec: bool,
    ) -> Result<(usize, *mut Description<T>), Error> {
        debug_assert!(fd < MAX_FDS && (fd >= self.slots.len() || self.slots[fd].is_none()));
        // SAFETY: forwarded from caller.
        let (handle, desc_ptr) = unsafe { pool.open_raw(object, flags)? };
        if fd >= self.slots.len() {
            self.grow_slots_cold(fd);
        }
        // SAFETY: `fd < self.slots.len()` and caller verified `self.slots[fd]` is `None`.
        unsafe {
            core::ptr::write(
                self.slots.get_unchecked_mut(fd),
                Some(Descriptor {
                    handle,
                    close_on_exec: cloexec,
                }),
            );
        }
        if fd == self.free_hint {
            self.free_hint = fd + 1;
        }
        Ok((fd, desc_ptr))
    }

    pub fn open_limited(
        &mut self,
        pool: &'a OpenFiles<T>,
        object: T,
        flags: u32,
        cloexec: bool,
        limit: usize,
    ) -> Result<usize, Error> {
        let fd = self.vacant(0, limit)?;
        let handle = pool.open(object, flags)?;
        self.install(fd, handle, cloexec);
        Ok(fd)
    }

    /// Publish both lowest free descriptors or neither. All storage was
    /// preallocated; no callback, scheduling or user access occurs here.
    pub fn open_pair(
        &mut self,
        pool: &'a OpenFiles<T>,
        objects: [T; 2],
        flags: [u32; 2],
        cloexec: bool,
    ) -> Result<[usize; 2], Error> {
        self.open_pair_limited(pool, objects, flags, cloexec, MAX_FDS)
    }
    pub fn open_pair_limited(
        &mut self,
        pool: &'a OpenFiles<T>,
        objects: [T; 2],
        flags: [u32; 2],
        cloexec: bool,
        limit: usize,
    ) -> Result<[usize; 2], Error> {
        self.check_open_capacity_n_limited(pool, 2, limit)?;
        let [first, second] = objects;
        let a = self.open_limited(pool, first, flags[0], cloexec, limit)?;
        match self.open_limited(pool, second, flags[1], cloexec, limit) {
            Ok(b) => Ok([a, b]),
            Err(error) => {
                self.close(a).expect("pair rollback owns fd");
                Err(error)
            }
        }
    }

    /// Exclusive description borrow. Caller must release it before close,
    /// dup, fork, another description borrow, or U entry; no borrowed value
    /// can survive process table mutation. It never refers to user memory.
    pub fn description(&self, fd: usize) -> Result<RefMut<'_, Description<T>>, Error> {
        Ok(self
            .slots
            .get(fd)
            .and_then(Option::as_ref)
            .ok_or(Error::BadFd)?
            .handle
            .description())
    }

    /// Return a direct pointer to the open `Description<T>` slot for `fd`
    /// without constructing a `RefMut` guard (used by the sole-hart SIE=0
    /// express I/O cache).
    ///
    /// # Safety
    /// Caller must run on the sole hart with SIE=0, hold no active `RefCell`
    /// borrow on `OpenFiles`, and discard/invalidate the returned pointer before
    /// any `close`/`open`/`dup` or any `RefCell` borrow on `OpenFiles`.
    /// `OpenFiles::slots` has fixed capacity `MAX_OPEN_FILES` and never reallocates.
    #[inline]
    pub unsafe fn raw_description_ptr(&self, fd: usize) -> Option<*mut Description<T>> {
        let handle = &self.slots.get(fd)?.as_ref()?.handle;
        // SAFETY: sole hart, SIE=0, no active RefCell borrow on `pool.slots`,
        // and `handle.index` is a valid live slot in the fixed-capacity Vec.
        let slots = unsafe { &mut *handle.pool.slots.as_ptr() };
        slots[handle.index].as_mut().map(|d| d as *mut _)
    }

    pub fn close(&mut self, fd: usize) -> Result<(), Error> {
        let slot = self.slots.get_mut(fd).ok_or(Error::BadFd)?;
        drop(slot.take().ok_or(Error::BadFd)?);
        self.mutation_gen = self.mutation_gen.wrapping_add(1);
        if fd < self.free_hint {
            self.free_hint = fd;
        }
        Ok(())
    }

    /// Sole-hart SIE=0 in-place cached-fd close: runs `D::try_drop_in_place`
    /// in place when `references == 1` (statically dispatched with guaranteed
    /// inlining and no stack copy of `T`), then clears both descriptor and pool
    /// slots via `ptr::write(None)` so `drop_in_place::<Option<Description<T>>>`
    /// is completely bypassed.
    ///
    /// Returns `true` if closed, or `false` without mutating state when `fd` is
    /// invalid or `D::try_drop_in_place` declined (`false`).
    ///
    /// # Safety
    /// Sole hart with SIE=0 and no active `RefCell` borrow on `OpenFiles::slots`.
    /// When `D::try_drop_in_place` returns `true`, it must have released every
    /// owned field inside `obj` because `*entry = None` is written via `ptr::write`
    /// without invoking `Drop` on `obj`.
    #[inline(always)]
    pub unsafe fn close_cached_hit_with<D: FastDropInPlace<T>>(&mut self, fd: usize) -> bool {
        if fd >= self.slots.len() {
            return false;
        }
        // SAFETY: `fd < self.slots.len()`. Reading `pool` and `index` through
        // `as_ref()` avoids `Option::take()`'s unaligned struct-copy codegen.
        let slot = unsafe { self.slots.get_unchecked_mut(fd) };
        let Some(desc_ref) = slot.as_ref() else {
            return false;
        };
        let pool = desc_ref.handle.pool;
        let index = desc_ref.handle.index;
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `pool.slots`.
        let pslots = unsafe { &mut *pool.slots.as_ptr() };
        let entry = unsafe { pslots.get_unchecked_mut(index) };
        let Some(description) = entry.as_mut() else {
            return false;
        };
        if description.references == 1 {
            if !unsafe { D::try_drop_in_place(&mut description.object) } {
                return false;
            }
            // SAFETY: `desc_ref.handle` ownership is released directly below;
            // `Option<Descriptor>` carries no other drop glue.
            unsafe { core::ptr::write(slot, None) };
            self.mutation_gen = self.mutation_gen.wrapping_add(1);
            if fd < self.free_hint {
                self.free_hint = fd;
            }
            // SAFETY: `D::try_drop_in_place` just released every owned field of
            // `object`; `ptr::write(entry, None)` skips `drop_in_place`.
            unsafe { core::ptr::write(entry, None) };
            pool.live.set(pool.live.get() - 1);
            if index < pool.free_hint.get() {
                pool.free_hint.set(index);
            }
            true
        } else {
            unsafe { core::ptr::write(slot, None) };
            self.mutation_gen = self.mutation_gen.wrapping_add(1);
            if fd < self.free_hint {
                self.free_hint = fd;
            }
            description.references -= 1;
            true
        }
    }

    /// Sole-hart SIE=0 fast descriptor close bypassing `RefCell::borrow_mut` on
    /// `OpenFiles::slots` (`close(57)` express hot path).
    ///
    /// # Safety
    /// Caller must run on the sole hart with SIE=0 and hold no active `RefCell`
    /// borrow on `OpenFiles::slots`.
    #[inline(always)]
    pub unsafe fn close_raw(&mut self, fd: usize) -> Result<(), Error> {
        let slot = self.slots.get_mut(fd).ok_or(Error::BadFd)?;
        let desc_ref = slot.as_ref().ok_or(Error::BadFd)?;
        let pool = desc_ref.handle.pool;
        let index = desc_ref.handle.index;
        // SAFETY: `desc_ref.handle` ownership is released directly below.
        unsafe { core::ptr::write(slot, None) };
        self.mutation_gen = self.mutation_gen.wrapping_add(1);
        if fd < self.free_hint {
            self.free_hint = fd;
        }
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `pool.slots`;
        // `index` was a live owned description in the fixed-capacity `Vec`.
        let slots = unsafe { &mut *pool.slots.as_ptr() };
        let entry = unsafe { slots.get_unchecked_mut(index) };
        let description = entry.as_mut().expect("owned description on close");
        debug_assert!(description.references != 0);
        description.references -= 1;
        if description.references == 0 {
            *entry = None;
            pool.live.set(pool.live.get() - 1);
            if index < pool.free_hint.get() {
                pool.free_hint.set(index);
            }
        }
        Ok(())
    }

    pub fn duplicate(&mut self, old: usize) -> Result<usize, Error> {
        self.duplicate_limited(old, MAX_FDS)
    }

    pub fn duplicate_limited(&mut self, old: usize, limit: usize) -> Result<usize, Error> {
        self.duplicate_from_limited(old, 0, false, limit)
            .map_err(|e| {
                if e == Error::InvalidMinimum {
                    Error::TableFull
                } else {
                    e
                }
            })
    }
    /// Share the same open description at the lowest unused fd >= minimum;
    /// descriptor flags are independent even when offset/status are shared.
    pub fn duplicate_from(
        &mut self,
        old: usize,
        minimum: usize,
        cloexec: bool,
    ) -> Result<usize, Error> {
        self.duplicate_from_limited(old, minimum, cloexec, MAX_FDS)
    }
    pub fn duplicate_from_limited(
        &mut self,
        old: usize,
        minimum: usize,
        cloexec: bool,
        limit: usize,
    ) -> Result<usize, Error> {
        let original = self
            .slots
            .get(old)
            .and_then(Option::as_ref)
            .ok_or(Error::BadFd)?;
        let limit = limit.min(MAX_FDS);
        if minimum >= limit {
            return Err(Error::InvalidMinimum);
        }
        let fd = self.vacant(minimum, limit)?;
        let handle = original.handle.duplicate()?;
        self.install(fd, handle, cloexec);
        Ok(fd)
    }
    /// Duplicate descriptor `old` from another process's table (`pidfd_getfd`).
    pub fn duplicate_from_other_limited(
        &mut self,
        other: &Self,
        old: usize,
        cloexec: bool,
        limit: usize,
    ) -> Result<usize, Error> {
        let original = other
            .slots
            .get(old)
            .and_then(Option::as_ref)
            .ok_or(Error::BadFd)?;
        let limit = limit.min(MAX_FDS);
        let fd = self.vacant(0, limit)?;
        let handle = original.handle.duplicate()?;
        self.install(fd, handle, cloexec);
        Ok(fd)
    }

    pub fn close_on_exec(&self, fd: usize) -> Result<bool, Error> {
        self.slots
            .get(fd)
            .and_then(Option::as_ref)
            .map(|s| s.close_on_exec)
            .ok_or(Error::BadFd)
    }
    pub fn set_close_on_exec(&mut self, fd: usize, value: bool) -> Result<(), Error> {
        self.slots
            .get_mut(fd)
            .and_then(Option::as_mut)
            .ok_or(Error::BadFd)?
            .close_on_exec = value;
        Ok(())
    }

    /// raw dup3: identical descriptors are EINVAL at the syscall boundary.
    /// Duplicate before replacing the target, so failure leaves it unchanged.
    pub fn duplicate_to(&mut self, old: usize, new: usize, cloexec: bool) -> Result<usize, Error> {
        self.duplicate_to_limited(old, new, cloexec, MAX_FDS)
    }
    pub fn duplicate_to_limited(
        &mut self,
        old: usize,
        new: usize,
        cloexec: bool,
        limit: usize,
    ) -> Result<usize, Error> {
        if old == new {
            return Err(Error::BadFd);
        }
        let original = self
            .slots
            .get(old)
            .and_then(Option::as_ref)
            .ok_or(Error::BadFd)?;
        if new >= limit.min(MAX_FDS) {
            return Err(Error::BadFd);
        }
        let handle = original.handle.duplicate()?;
        self.install(new, handle, cloexec);
        Ok(new)
    }

    pub fn fork_copy(&self) -> Result<Self, Error> {
        let mut child = Self::try_new()?;
        child.slots.resize_with(self.slots.len(), || None);
        for (source, target) in self.slots.iter().zip(child.slots.iter_mut()) {
            if let Some(source) = source {
                *target = Some(Descriptor {
                    handle: source.handle.duplicate()?,
                    close_on_exec: source.close_on_exec,
                });
            }
        }
        child.free_hint = self.free_hint;
        Ok(child)
    }

    pub fn close_exec(&mut self) {
        for (idx, slot) in self.slots.iter_mut().enumerate() {
            if slot.as_ref().is_some_and(|fd| fd.close_on_exec) {
                *slot = None;
                self.mutation_gen = self.mutation_gen.wrapping_add(1);
                if idx < self.free_hint {
                    self.free_hint = idx;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_tail_survives_dup_fork_and_exec() {
        let pool = OpenFiles::new().unwrap();
        let mut table = Table::new();
        assert!(table.slots.is_empty());
        table.open(&pool, 42, 0, false).unwrap();
        let last = MAX_FDS - 1;
        assert_eq!(table.duplicate_from(0, last, true), Ok(last));
        assert_eq!(
            table.check_open_capacity_n_limited(&pool, 2, 2),
            Err(Error::TableFull)
        );
        let mut child = table.fork_copy().unwrap();
        child.close_exec();
        assert_eq!(child.close(last), Err(Error::BadFd));
        assert_eq!(table.close_on_exec(last), Ok(true));
        assert_eq!(
            child.duplicate_from_other_limited(&table, last, false, 2),
            Ok(1)
        );
        assert_eq!(child.duplicate_limited(0, 2), Err(Error::TableFull));
        assert_eq!(pool.live_descriptions(), 1);
    }

    #[test]
    fn lowered_bound_is_a_number_boundary_not_a_count_and_preserves_high_fds() {
        let pool = OpenFiles::new().unwrap();
        let mut t = Table::new();
        for i in 0..3 {
            assert_eq!(t.open(&pool, i, 0, false), Ok(i));
        }
        t.duplicate_to(0, 100, true).unwrap();
        assert_eq!(t.open_limited(&pool, 9, 0, false, 3), Err(Error::TableFull));
        assert_eq!(t.duplicate_limited(100, 3), Err(Error::TableFull));
        assert_eq!(t.description(100).unwrap().object, 0);
        t.close(0).unwrap();
        assert_eq!(t.open_limited(&pool, 7, 0, false, 3), Ok(0));
        assert_eq!(t.description(100).unwrap().object, 0);
        assert_eq!(t.description(0).unwrap().object, 7);
        let child = t.fork_copy().unwrap();
        assert_eq!(child.description(100).unwrap().object, 0);
        drop(child);
        drop(t);
        assert_eq!(pool.live_descriptions(), 0);
    }
    #[test]
    fn soft_bound_pair_preflight_and_target_replacement_fail_without_mutation() {
        let pool = OpenFiles::new().unwrap();
        let mut t = Table::new();
        for i in 0..3 {
            t.open(&pool, i, 0, false).unwrap();
        }
        assert_eq!(
            t.open_pair_limited(&pool, [8, 9], [0, 1], false, 4),
            Err(Error::TableFull)
        );
        assert_eq!(pool.live_descriptions(), 3);
        assert!(t.description(3).is_err());
        assert_eq!(t.duplicate_to_limited(0, 2, false, 2), Err(Error::BadFd));
        assert_eq!(t.description(2).unwrap().object, 2);
        t.close(2).unwrap();
        assert_eq!(
            t.open_pair_limited(&pool, [8, 9], [0, 1], false, 4),
            Ok([2, 3])
        );
    }
    #[test]
    fn fcntl_minimum_and_zero_bound_have_distinct_errno_from_plain_dup() {
        let pool = OpenFiles::new().unwrap();
        let mut t = Table::new();
        t.open(&pool, 1, 0, false).unwrap();
        assert_eq!(
            t.duplicate_from_limited(0, 3, true, 3),
            Err(Error::InvalidMinimum)
        );
        assert_eq!(t.duplicate_from_limited(99, 3, true, 3), Err(Error::BadFd));
        assert_eq!(
            t.duplicate_from_limited(0, 0, false, 0),
            Err(Error::InvalidMinimum)
        );
        assert_eq!(t.duplicate_limited(0, 0), Err(Error::TableFull));
        assert_eq!(t.close_on_exec(0), Ok(false));
        assert_eq!(t.duplicate_from_limited(0, 2, true, 3), Ok(2));
    }

    #[test]
    fn pipe_peer_liveness_tracks_last_shared_description_not_each_fd() {
        let pool = OpenFiles::new().unwrap();
        let mut parent = Table::new();
        let (read, write) = crate::pipe::pair().unwrap();
        assert_eq!(
            parent.open_pair(&pool, [read, write], [0, 1], false),
            Ok([0, 1])
        );
        let extra = parent.duplicate(1).unwrap();
        let mut child = parent.fork_copy().unwrap();
        parent.close(1).unwrap();
        parent.close(extra).unwrap();
        assert_eq!(
            parent.description(0).unwrap().object.peek(&mut [0]),
            Err(crate::pipe::Error::WouldBlock)
        );
        child.close(1).unwrap();
        child.close(extra).unwrap();
        assert_eq!(parent.description(0).unwrap().object.peek(&mut [0]), Ok(0));
        drop(parent);
        drop(child);
        assert_eq!(pool.live_descriptions(), 0);
    }

    #[test]
    fn fd_pair_cannot_publish_only_one_fd_when_table_has_one_slot() {
        let pool = OpenFiles::new().unwrap();
        let mut table = Table::new();
        table.open(&pool, 0, 0, false).unwrap();
        for _ in 1..MAX_FDS - 1 {
            table.duplicate(0).unwrap();
        }
        assert_eq!(
            table.open_pair(&pool, [1, 2], [0, 1], false),
            Err(Error::TableFull)
        );
        assert_eq!(pool.live_descriptions(), 1);
        assert_eq!(table.open(&pool, 3, 0, false), Ok(MAX_FDS - 1));
    }

    #[test]
    fn dup_and_fork_share_offset_but_close_and_exec_are_local() {
        let pool = OpenFiles::new().unwrap();
        let mut parent = Table::new();
        assert_eq!(parent.open(&pool, 42, 7, true), Ok(0));
        assert_eq!(parent.duplicate(0), Ok(1));
        assert_eq!(parent.duplicate_to(0, 100, false), Ok(100));
        let mut child = parent.fork_copy().unwrap();
        child.description(100).unwrap().offset = 17;
        assert_eq!(parent.description(0).unwrap().offset, 17);
        assert_eq!(parent.description(1).unwrap().status_flags, 7);
        child.close_exec();
        assert!(matches!(child.description(0), Err(Error::BadFd)));
        assert_eq!(child.description(1).unwrap().offset, 17);
        child.close(100).unwrap();
        assert_eq!(parent.description(100).unwrap().object, 42);
        assert_eq!(pool.live_descriptions(), 1);
        drop(child);
        drop(parent);
        assert_eq!(pool.live_descriptions(), 0);
    }

    #[test]
    fn target_replacement_bad_fd_and_capacity_do_not_leak() {
        let pool = OpenFiles::new().unwrap();
        let mut table = Table::new();
        table.open(&pool, 1, 0, false).unwrap();
        table.open(&pool, 2, 0, false).unwrap();
        assert_eq!(table.duplicate_to(999, 1, false), Err(Error::BadFd));
        assert_eq!(table.description(1).unwrap().object, 2);
        table.duplicate_to(0, 1, false).unwrap();
        assert_eq!(pool.live_descriptions(), 1);
        while table.duplicate(0).is_ok() {}
        assert_eq!(table.duplicate(0), Err(Error::TableFull));
        table.close(17).unwrap();
        assert_eq!(table.duplicate(0), Ok(17));
        assert_eq!(table.close(MAX_FDS), Err(Error::BadFd));
        drop(table);
        assert_eq!(pool.live_descriptions(), 0);
    }

    #[test]
    fn open_description_limit_is_distinct_from_per_process_limit() {
        let pool = OpenFiles::new().unwrap();
        let mut tables: Vec<_> = (0..MAX_OPEN_FILES / MAX_FDS)
            .map(|_| Table::new())
            .collect();
        let mut overflow = Table::new();
        for table in &mut tables {
            for i in 0..MAX_FDS {
                table.open(&pool, i, 0, false).unwrap();
            }
        }
        assert_eq!(overflow.open(&pool, 5, 0, false), Err(Error::OpenFilesFull));
        tables[0].close(0).unwrap();
        assert_eq!(overflow.open(&pool, 5, 0, false), Ok(0));
        drop(tables);
        drop(overflow);
        assert_eq!(pool.live_descriptions(), 0);
    }

    #[test]
    fn open_files_free_hint_tracks_reuse_and_wraparound() {
        let pool = OpenFiles::new().unwrap();
        let mut table = Table::new();
        for i in 0..64 {
            assert_eq!(table.open(&pool, i, 0, false), Ok(i));
        }
        assert_eq!(pool.live_descriptions(), 64);
        assert_eq!(pool.free_hint.get(), 64);
        // Closing a lower slot pulls free_hint back and reuses it on the next open.
        table.close(10).unwrap();
        assert_eq!(pool.live_descriptions(), 63);
        assert_eq!(pool.free_hint.get(), 10);
        assert_eq!(table.open(&pool, 999, 0, false), Ok(10));
        assert_eq!(pool.live_descriptions(), 64);
        // Closing multiple scattered slots and reopening never leaks or miscounts.
        for fd in [0, 7, 31, 63] {
            table.close(fd).unwrap();
        }
        assert_eq!(pool.live_descriptions(), 60);
        for v in 100..104 {
            table.open(&pool, v, 0, false).unwrap();
        }
        assert_eq!(pool.live_descriptions(), 64);
        drop(table);
        assert_eq!(pool.live_descriptions(), 0);
        assert_eq!(pool.free_hint.get(), 0);
    }
}
