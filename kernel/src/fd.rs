//! Bounded descriptor tables and shared open descriptions, with RAII release.
//!
//! One non-Send pool lives outside the process family. Handles borrow it, so
//! neither the pool nor a description can disappear while a descriptor owns
//! it. Dup/fork share offsets/status; descriptor flags remain per descriptor.
//! RefCell borrows must finish before entering U or invoking another handle
//! operation. This is single-hart/non-preemptible S-mode state, not an SMP lock.

use alloc::vec::Vec;
use core::cell::{RefCell, RefMut};
use core::marker::PhantomData;

pub const MAX_FDS: usize = 128;
pub const MAX_OPEN_FILES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    BadFd,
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
            _hart: PhantomData,
        })
    }

    fn open(&self, object: T, status_flags: u32) -> Result<Handle<'_, T>, Error> {
        let mut slots = self.slots.borrow_mut();
        let index = slots
            .iter()
            .position(Option::is_none)
            .ok_or(Error::OpenFilesFull)?;
        slots[index] = Some(Description {
            object,
            offset: 0,
            status_flags,
            references: 1,
        });
        Ok(Handle { pool: self, index })
    }

    pub fn live_descriptions(&self) -> usize {
        self.slots.borrow().iter().flatten().count()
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
        }
    }
}

struct Descriptor<'a, T> {
    handle: Handle<'a, T>,
    close_on_exec: bool,
}

/// A process-owned table. Dropping it closes all descriptors without allocating.
pub struct Table<'a, T> {
    slots: [Option<Descriptor<'a, T>>; MAX_FDS],
}

impl<'a, T> Default for Table<'a, T> {
    fn default() -> Self {
        Self::new()
    }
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
        if self.slots.iter().filter(|s| s.is_none()).count() < count {
            return Err(Error::TableFull);
        }
        if pool.slots.borrow().iter().filter(|s| s.is_none()).count() < count {
            return Err(Error::OpenFilesFull);
        }
        Ok(())
    }

    pub fn new() -> Self {
        Self {
            slots: core::array::from_fn(|_| None),
        }
    }

    pub fn open(
        &mut self,
        pool: &'a OpenFiles<T>,
        object: T,
        flags: u32,
        cloexec: bool,
    ) -> Result<usize, Error> {
        let fd = self
            .slots
            .iter()
            .position(Option::is_none)
            .ok_or(Error::TableFull)?;
        let handle = pool.open(object, flags)?;
        self.slots[fd] = Some(Descriptor {
            handle,
            close_on_exec: cloexec,
        });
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
        self.check_open_capacity_n(pool, 2)?;
        let [first, second] = objects;
        let a = self.open(pool, first, flags[0], cloexec)?;
        match self.open(pool, second, flags[1], cloexec) {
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

    pub fn close(&mut self, fd: usize) -> Result<(), Error> {
        let slot = self.slots.get_mut(fd).ok_or(Error::BadFd)?;
        drop(slot.take().ok_or(Error::BadFd)?);
        Ok(())
    }

    pub fn duplicate(&mut self, old: usize) -> Result<usize, Error> {
        self.duplicate_from(old, 0, false)
    }

    /// Share the same open description at the lowest unused fd >= minimum;
    /// descriptor flags are independent even when offset/status are shared.
    pub fn duplicate_from(
        &mut self,
        old: usize,
        minimum: usize,
        cloexec: bool,
    ) -> Result<usize, Error> {
        let original = self
            .slots
            .get(old)
            .and_then(Option::as_ref)
            .ok_or(Error::BadFd)?;
        let fd = self
            .slots
            .iter()
            .enumerate()
            .skip(minimum)
            .find(|(_, slot)| slot.is_none())
            .map(|(fd, _)| fd)
            .ok_or(Error::TableFull)?;
        let handle = original.handle.duplicate()?;
        self.slots[fd] = Some(Descriptor {
            handle,
            close_on_exec: cloexec,
        });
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
        if old == new {
            return Err(Error::BadFd);
        }
        let original = self
            .slots
            .get(old)
            .and_then(Option::as_ref)
            .ok_or(Error::BadFd)?;
        if new >= MAX_FDS {
            return Err(Error::BadFd);
        }
        let handle = original.handle.duplicate()?;
        self.slots[new] = Some(Descriptor {
            handle,
            close_on_exec: cloexec,
        });
        Ok(new)
    }

    pub fn fork_copy(&self) -> Result<Self, Error> {
        let mut child = Self::new();
        for (source, target) in self.slots.iter().zip(child.slots.iter_mut()) {
            if let Some(source) = source {
                *target = Some(Descriptor {
                    handle: source.handle.duplicate()?,
                    close_on_exec: source.close_on_exec,
                });
            }
        }
        Ok(child)
    }

    pub fn close_exec(&mut self) {
        for slot in &mut self.slots {
            if slot.as_ref().is_some_and(|fd| fd.close_on_exec) {
                *slot = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(table.close(128), Err(Error::BadFd));
        drop(table);
        assert_eq!(pool.live_descriptions(), 0);
    }

    #[test]
    fn open_description_limit_is_distinct_from_per_process_limit() {
        let pool = OpenFiles::new().unwrap();
        let mut a = Table::new();
        let mut b = Table::new();
        let mut c = Table::new();
        for i in 0..MAX_FDS {
            a.open(&pool, i, 0, false).unwrap();
            b.open(&pool, i, 0, false).unwrap();
        }
        assert_eq!(c.open(&pool, 5, 0, false), Err(Error::OpenFilesFull));
        a.close(0).unwrap();
        assert_eq!(c.open(&pool, 5, 0, false), Ok(0));
        drop(a);
        drop(b);
        drop(c);
        assert_eq!(pool.live_descriptions(), 0);
    }
}
