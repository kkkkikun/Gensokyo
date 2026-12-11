//! Linux LP64 pollfd and fd_set codecs. The bounded snapshots own input
//! values during a wait, even if a child shares the underlying user page.

use alloc::{boxed::Box, vec::Vec};
use gensokyo::mm::user::{validate_user_range, UserAddressSpace};

use crate::file::Files;

// Linux v6.12 include/uapi/asm-generic/poll.h.
pub const IN: u16 = 0x0001;
const PRI: u16 = 0x0002;
pub const OUT: u16 = 0x0004;
pub const ERR: u16 = 0x0008;
pub const HUP: u16 = 0x0010;
pub const NVAL: u16 = 0x0020;
pub const RDNORM: u16 = 0x0040;
pub const WRNORM: u16 = 0x0100;
const ALWAYS: u16 = ERR | HUP | NVAL;
const ENTRY_SIZE: usize = 8;
const RESULT_OFFSET: usize = 6;

/// Readiness syscalls (`ppoll`, `pselect6`, `epoll_pwait`, `epoll_pwait2`)
/// share the same endpoint scan and scheduler.
pub enum ReadyFds {
    Poll(PollFds),
    Select(Box<SelectFds>),
    Epoll(EpollWait),
}

impl ReadyFds {
    pub fn scan(&mut self, files: &Files<'_>) -> Result<usize, i64> {
        match self {
            Self::Poll(poll) => poll.scan(files),
            Self::Select(select) => select.scan(files),
            Self::Epoll(epoll) => epoll.scan(files),
        }
    }

    pub fn write_result(&self, space: &mut UserAddressSpace<'_, '_>) -> Result<(), i64> {
        match self {
            Self::Poll(poll) => poll.write_revents(space),
            Self::Select(select) => select.write_sets(space),
            Self::Epoll(epoll) => epoll.write_events(space),
        }
    }

    pub fn write_interrupted(&self, space: &mut UserAddressSpace<'_, '_>) -> Result<(), i64> {
        match self {
            Self::Poll(poll) => poll.write_revents(space),
            Self::Select(_) | Self::Epoll(_) => Ok(()),
        }
    }

    /// Register `thread_idx` as a pipe/socket wakeup hint on every descriptor
    /// waited on by this readiness set so peer I/O completions can trigger O(1)
    /// direct handoffs instead of falling back to full scheduler scans.
    pub fn register_waiters(&self, files: &Files<'_>, thread_idx: u16) {
        match self {
            Self::Select(select) => select.register_waiters(files, thread_idx),
            Self::Poll(poll) => poll.register_waiters(files, thread_idx),
            Self::Epoll(_) => {}
        }
    }
}

/// The descriptor table spans a fixed multiple of 64-bit ABI words. Linux
/// clamps nfds to its table size, ignores bits at or above nfds and copies
/// whole ABI words.
const FD_SET_WORDS: usize = gensokyo::fd::MAX_FDS / 64;
const _: () = assert!(gensokyo::fd::MAX_FDS % 64 == 0);
pub struct SelectFds {
    addresses: [usize; 3],
    width: usize,
    requested: [[u64; FD_SET_WORDS]; 3],
    ready: [[u64; FD_SET_WORDS]; 3],
}

impl SelectFds {
    pub fn capture(
        space: &UserAddressSpace<'_, '_>,
        count: i32,
        addresses: [usize; 3],
    ) -> Result<Box<Self>, i64> {
        let usable = usize::try_from(count)
            .map_err(|_| -22i64)?
            .min(gensokyo::fd::MAX_FDS);
        let words = usable.div_ceil(64);
        let width = words * 8;
        let mut requested = [[0u64; FD_SET_WORDS]; 3];
        if usable != 0 {
            let tail_bits = usable % 64;
            let tail_mask = if tail_bits == 0 {
                u64::MAX
            } else {
                (1u64 << tail_bits) - 1
            };
            for (address, set) in addresses.into_iter().zip(&mut requested) {
                if address != 0 {
                    let mut bytes = [0u8; FD_SET_WORDS * 8];
                    space
                        .copy_from_user(address, &mut bytes[..width])
                        .map_err(|_| -14i64)?;
                    for (word_index, slot) in set.iter_mut().take(words).enumerate() {
                        let start = word_index * 8;
                        let mut value =
                            u64::from_le_bytes(bytes[start..start + 8].try_into().unwrap());
                        if word_index + 1 == words {
                            value &= tail_mask;
                        }
                        *slot = value;
                    }
                }
            }
        }
        Box::try_new(Self {
            addresses,
            width,
            requested,
            ready: [[0u64; FD_SET_WORDS]; 3],
        })
        .map_err(|_| -12i64)
    }

    /// LP64 pselect6 passes a pointer to (sigset pointer, size_t), or NULL.
    pub fn mask_argument(
        space: &UserAddressSpace<'_, '_>,
        address: usize,
    ) -> Result<(usize, usize), i64> {
        if address == 0 {
            return Ok((0, 0));
        }
        let mut bytes = [0; 16];
        space
            .copy_from_user(address, &mut bytes)
            .map_err(|_| -14i64)?;
        Ok((
            u64::from_le_bytes(bytes[..8].try_into().unwrap()) as usize,
            u64::from_le_bytes(bytes[8..].try_into().unwrap()) as usize,
        ))
    }

    fn scan(&mut self, files: &Files<'_>) -> Result<usize, i64> {
        // Linux v6.12 fs/select.c: HUP and ERR wake a read selection, ERR
        // wakes a write selection, while exceptional readiness needs PRI.
        const EVENTS: [u16; 3] = [IN | RDNORM | HUP | ERR, OUT | WRNORM | ERR, PRI];
        let mut pending_error = None;
        self.ready = [[0u64; FD_SET_WORDS]; 3];
        for word in 0..FD_SET_WORDS {
            let mut wanted =
                self.requested[0][word] | self.requested[1][word] | self.requested[2][word];
            while wanted != 0 {
                let bit_index = wanted.trailing_zeros();
                let bit = 1u64 << bit_index;
                wanted &= !bit;
                let fd = word * 64 + bit_index as usize;
                let events = match files.poll_events(fd as i32) {
                    Ok(events) if events & NVAL != 0 => return Err(-9),
                    Ok(events) => events,
                    // Still inspect later indices for EBADF, as Linux validates
                    // the complete requested fd set before testing readiness.
                    Err(error) => {
                        pending_error = Some(error);
                        continue;
                    }
                };
                for ((source, output), interest) in
                    self.requested.iter().zip(&mut self.ready).zip(EVENTS)
                {
                    if source[word] & bit != 0 && events & interest != 0 {
                        output[word] |= bit;
                    }
                }
            }
        }
        match pending_error {
            Some(error) => Err(error),
            None => Ok(self
                .ready
                .iter()
                .flatten()
                .map(|word| word.count_ones() as usize)
                .sum()),
        }
    }

    fn register_waiters(&self, files: &Files<'_>, thread_idx: u16) {
        for word in 0..FD_SET_WORDS {
            let r = self.requested[0][word];
            let w = self.requested[1][word];
            let mut both = r | w;
            while both != 0 {
                let bit_index = both.trailing_zeros();
                let bit = 1u64 << bit_index;
                both &= !bit;
                let fd = word * 64 + bit_index as usize;
                files.register_fd_waiter(fd, r & bit != 0, w & bit != 0, thread_idx);
            }
        }
    }

    fn write_sets(&self, space: &mut UserAddressSpace<'_, '_>) -> Result<(), i64> {
        if self.width == 0 {
            return Ok(());
        }
        for address in self.addresses.into_iter().filter(|a| *a != 0) {
            space
                .check_writable(address, self.width)
                .map_err(|_| -14i64)?;
        }
        for (address, set) in self.addresses.into_iter().zip(&self.ready) {
            if address != 0 {
                let mut bytes = [0u8; FD_SET_WORDS * 8];
                for (word_index, word) in set.iter().enumerate() {
                    let start = word_index * 8;
                    bytes[start..start + 8].copy_from_slice(&word.to_le_bytes());
                }
                space
                    .copy_to_user(address, &bytes[..self.width])
                    .map_err(|_| -14i64)?;
            }
        }
        Ok(())
    }
}

struct Entry {
    fd: i32,
    events: u16,
    revents: u16,
}

pub struct PollFds {
    address: usize,
    entries: Entries,
}

enum Entries {
    Inline(Option<Entry>),
    Heap(Vec<Entry>),
}

impl PollFds {
    fn capture_entry(space: &UserAddressSpace<'_, '_>, slot: usize) -> Result<Entry, i64> {
        let mut bytes = [0; ENTRY_SIZE];
        space.copy_from_user(slot, &mut bytes).map_err(|_| -14i64)?;
        // Only revents is written. This preflight avoids partial output.
        space
            .check_writable(slot + RESULT_OFFSET, 2)
            .map_err(|_| -14i64)?;
        Ok(Entry {
            fd: i32::from_le_bytes(bytes[..4].try_into().unwrap()),
            events: u16::from_le_bytes(bytes[4..6].try_into().unwrap()),
            revents: 0,
        })
    }

    pub fn capture(
        space: &UserAddressSpace<'_, '_>,
        address: usize,
        count: usize,
        nofile: usize,
    ) -> Result<Self, i64> {
        if count > nofile {
            return Err(-22);
        }
        if count != 0 {
            validate_user_range(address, count * ENTRY_SIZE).map_err(|_| -14i64)?;
        }
        // pause and the common single-fd wait do not touch the allocator.
        let entries = match count {
            0 => Entries::Inline(None),
            1 => Entries::Inline(Some(Self::capture_entry(space, address)?)),
            _ => {
                let mut entries = Vec::new();
                entries.try_reserve_exact(count).map_err(|_| -12i64)?;
                for index in 0..count {
                    entries.push(Self::capture_entry(space, address + index * ENTRY_SIZE)?);
                }
                Entries::Heap(entries)
            }
        };
        Ok(Self { address, entries })
    }

    fn register_waiters(&self, files: &Files<'_>, thread_idx: u16) {
        let entries = match &self.entries {
            Entries::Inline(entry) => entry.as_slice(),
            Entries::Heap(entries) => entries.as_slice(),
        };
        for entry in entries {
            if entry.fd >= 0 {
                let want_r = entry.events & (IN | RDNORM) != 0;
                let want_w = entry.events & (OUT | WRNORM) != 0;
                if want_r || want_w {
                    files.register_fd_waiter(entry.fd as usize, want_r, want_w, thread_idx);
                }
            }
        }
    }

    /// No file reference or waiter survives a scan. Count entries, including
    /// duplicate fds, rather than counting signaled event bits.
    pub fn scan(&mut self, files: &Files<'_>) -> Result<usize, i64> {
        let mut ready = 0;
        let entries = match &mut self.entries {
            Entries::Inline(entry) => entry.as_mut_slice(),
            Entries::Heap(entries) => entries.as_mut_slice(),
        };
        for entry in entries {
            entry.revents = files.poll_events(entry.fd)? & (entry.events | ALWAYS);
            ready += usize::from(entry.revents != 0);
        }
        Ok(ready)
    }

    pub fn write_revents(&self, space: &mut UserAddressSpace<'_, '_>) -> Result<(), i64> {
        let entries = match &self.entries {
            Entries::Inline(entry) => entry.as_slice(),
            Entries::Heap(entries) => entries.as_slice(),
        };
        for (index, entry) in entries.iter().enumerate() {
            let address = self.address + index * ENTRY_SIZE + RESULT_OFFSET;
            space
                .copy_to_user(address, &entry.revents.to_le_bytes())
                .map_err(|_| -14i64)?;
        }
        Ok(())
    }
}

/// LP64 generic Linux `struct epoll_event`: `{ u32 events; u32 _pad; u64 data; }` (16 bytes).
const EPOLL_EVENT_SIZE: usize = 16;

pub struct EpollWait {
    epfd: usize,
    address: usize,
    maxevents: usize,
    ready: Vec<(u32, u64)>,
}

impl EpollWait {
    pub fn capture(
        files: &Files<'_>,
        space: &UserAddressSpace<'_, '_>,
        epfd: i32,
        address: usize,
        maxevents: i32,
    ) -> Result<Self, i64> {
        if maxevents <= 0 {
            return Err(-22);
        }
        if epfd < 0 {
            return Err(-9);
        }
        files.check_epoll(epfd as usize)?;
        let maxevents = (maxevents as usize).min(256);
        let bytes = maxevents.checked_mul(EPOLL_EVENT_SIZE).ok_or(-22i64)?;
        validate_user_range(address, bytes).map_err(|_| -14i64)?;
        if space.check_writable(address, bytes).is_err() {
            return Err(-14);
        }
        Ok(Self {
            epfd: epfd as usize,
            address,
            maxevents,
            ready: Vec::new(),
        })
    }

    pub fn scan(&mut self, files: &Files<'_>) -> Result<usize, i64> {
        self.ready.clear();
        files.scan_epoll(self.epfd, self.maxevents, &mut self.ready)?;
        Ok(self.ready.len())
    }

    pub fn write_events(&self, space: &mut UserAddressSpace<'_, '_>) -> Result<(), i64> {
        for (i, &(events, data)) in self.ready.iter().enumerate() {
            let mut raw = [0u8; EPOLL_EVENT_SIZE];
            raw[0..4].copy_from_slice(&events.to_le_bytes());
            raw[8..16].copy_from_slice(&data.to_le_bytes());
            space
                .copy_to_user(self.address + i * EPOLL_EVENT_SIZE, &raw)
                .map_err(|_| -14i64)?;
        }
        Ok(())
    }
}
