//! File requests run on the kernel root, outside trap/user-space borrows.
//!
//! The bootstrap lends a filesystem for the whole family. There is no global
//! mutable volume. Each process owns its cwd and descriptor table; shared open
//! descriptions own offsets. The current backend is read-only ext4: mutation
//! requests fail explicitly, pending a general writable VFS layer.

use alloc::vec::Vec;
use gensokyo::fd;
use gensokyo::fs::ext4_file::{Node, ReadOnlyVolume};
use gensokyo::fs::ext4_ro::DirEntry;
use gensokyo::fs::ext4_ro::{BlockRead, FsError};
use gensokyo::fs::metadata::{self, Metadata};
use gensokyo::mm::user::UserAddressSpace;

pub trait FileSystem {
    fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError>;
    fn read_at(&mut self, node: &Node, offset: u64, out: &mut [u8]) -> Result<usize, FsError>;
    fn metadata(&mut self, node: &Node) -> Result<(u64, Metadata), FsError>;
    fn read_dir(&mut self, node: &Node, path: &[u8]) -> Result<Vec<DirEntry>, FsError>;
}

impl<D: BlockRead> FileSystem for ReadOnlyVolume<D> {
    fn metadata(&mut self, node: &Node) -> Result<(u64, Metadata), FsError> {
        let device = metadata::anonymous_device(self.identity() as u64).ok_or(FsError::Overflow)?;
        self.metadata(node).map(|metadata| (device, metadata))
    }
    fn read_dir(&mut self, node: &Node, _path: &[u8]) -> Result<Vec<DirEntry>, FsError> {
        self.read_dir(node)
    }
    fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError> {
        self.lookup(path)
    }
    fn read_at(&mut self, node: &Node, offset: u64, out: &mut [u8]) -> Result<usize, FsError> {
        self.read_at(node, offset, out)
    }
}

impl<D: BlockRead> FileSystem for gensokyo::fs::namespace::ReadOnlyNamespace<'_, '_, D> {
    fn lookup(&mut self, path: &[u8]) -> Result<Node, FsError> {
        self.lookup(path)
    }
    fn read_at(&mut self, node: &Node, offset: u64, out: &mut [u8]) -> Result<usize, FsError> {
        self.read_at(node, offset, out)
    }
    fn metadata(&mut self, node: &Node) -> Result<(u64, Metadata), FsError> {
        self.metadata(node)
    }
    fn read_dir(&mut self, node: &Node, path: &[u8]) -> Result<Vec<DirEntry>, FsError> {
        self.read_dir(node, path)
    }
}

pub enum Target {
    Input,
    Output,
    Disk { node: Node, path: Vec<u8> },
}

pub struct Files<'a> {
    table: fd::Table<'a, Target>,
    cwd: Vec<u8>,
}

fn copy_bytes(bytes: &[u8]) -> Result<Vec<u8>, i64> {
    let mut out = Vec::new();
    out.try_reserve_exact(bytes.len()).map_err(|_| -12)?;
    out.extend_from_slice(bytes);
    Ok(out)
}

fn fd_error(error: fd::Error) -> i64 {
    match error {
        fd::Error::BadFd => -9,
        fd::Error::TableFull => -24,
        fd::Error::OpenFilesFull => -23,
        fd::Error::NoMemory | fd::Error::RefOverflow => -12,
    }
}

fn fs_error(error: FsError) -> i64 {
    match error {
        FsError::NotFound => -2,
        FsError::NotDirectory => -20,
        FsError::IsDirectory => -21,
        FsError::NoMemory | FsError::Exhausted => -12,
        FsError::InvalidPath(_) | FsError::TooLarge | FsError::RequestTooLarge => -36,
        FsError::Unsupported(_) | FsError::UnsupportedFeature(_) => -95,
        FsError::Overflow => -75,
        _ => -5,
    }
}

impl<'a> Files<'a> {
    /// Memory requests arrive only after the family restored kernel roots,
    /// invalidated old user translations and ended active-space borrows.
    pub fn memory(
        &mut self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::MemoryRequest,
    ) -> i64 {
        self.memory_inner(fs, space, request).unwrap_or_else(|e| e)
    }

    fn memory_inner(
        &mut self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::MemoryRequest,
    ) -> Result<i64, i64> {
        use gensokyo::mm::paging::Permissions;
        use gensokyo::mm::user::{MemoryBacking, UserError, MAX_MAP_BYTES};
        fn error(e: UserError) -> i64 {
            match e {
                UserError::NoFrames
                | UserError::OutOfMemory
                | UserError::Page(gensokyo::mm::paging::PageError::NoFrames) => -12,
                UserError::AlreadyMapped => -17,
                UserError::NotUser | UserError::DeviceMapping => -1,
                UserError::NotMapped => -12,
                UserError::BackingIo => -5,
                UserError::Overflow => -22,
                UserError::OutOfRange => -22,
                other => panic!("VM ownership/page-table invariant failed: {:?}", other),
            }
        }
        let a = request.args;
        if request.number == 215 {
            // SAFETY: family invokes this service only at an inactive-root
            // boundary, with SIE=0 and all prior user TLB entries invalidated.
            unsafe { space.unmap_region(a[0], a[1]) }.map_err(error)?;
            return Ok(0);
        }
        if a[2] & !7 != 0 {
            return Err(-22);
        }
        let permissions = Permissions {
            read: a[2] & 1 != 0 || a[2] & 2 != 0,
            write: a[2] & 2 != 0,
            execute: a[2] & 4 != 0,
            user: true,
            device: false,
        };
        if request.number == 226 {
            // SAFETY: same inactive-root/exclusive-space contract as above.
            unsafe { space.protect_region(a[0], a[1], permissions) }.map_err(error)?;
            crate::arch::paging::flush_instructions();
            return Ok(0);
        }
        if request.number != 222 {
            return Err(-38);
        }
        let flags = a[3];
        match flags & 3 {
            2 => {}
            0 => return Err(-22),
            _ => return Err(-95),
        } // no fake MAP_SHARED private copy.
        let allowed =
            2 | 0x10 | 0x20 | 0x800 | 0x1000 | 0x2000 | 0x4000 | 0x8000 | 0x20000 | 0x100000;
        if flags & !allowed != 0 || a[1] == 0 {
            return Err(-22);
        }
        if a[1] > MAX_MAP_BYTES {
            return Err(-12);
        }
        if a[5] & 4095 != 0 {
            return Err(-22);
        }
        let rounded = a[1].checked_add(4095).ok_or(-12)? & !4095;
        a[5].checked_add(rounded).ok_or(-75)?;
        let fixed = flags & (0x10 | 0x100000) != 0;
        let address = if fixed {
            a[0]
        } else {
            space.find_mapping(a[0], a[1]).map_err(error)?
        };
        let replace = flags & 0x10 != 0 && flags & 0x100000 == 0;
        if flags & 0x20 != 0 {
            // SAFETY: inactive-root boundary; zeroed anonymous data has no
            // backing or external references. The VM owns every new frame.
            unsafe {
                space.map_region(address, a[1], permissions, replace, |_, _| {
                    Ok(MemoryBacking::Anonymous)
                })
            }
            .map_err(error)?;
        } else {
            let fd = a[4] as u32 as i32 as usize;
            let description = self.table.description(fd).map_err(fd_error)?;
            let Target::Disk { node, .. } = &description.object else {
                return Err(-9);
            };
            if !node.is_regular() {
                return Err(-19);
            }
            let node = *node;
            let filesystem = fs.as_deref_mut().ok_or(-19)?;
            // Read at explicit file positions: mmap never changes the shared
            // open-description offset. A closed fd cannot invalidate the
            // eager private copy; wholly beyond-EOF pages remain faulting.
            // SAFETY: inactive root; callback touches only kernel buffers and
            // the immutable backing volume, never the borrowed address space.
            unsafe {
                space.map_region(address, a[1], permissions, replace, |offset, buffer| {
                    let position = (a[5] as u64)
                        .checked_add(offset as u64)
                        .ok_or(UserError::Overflow)?;
                    if position >= node.size() {
                        return Ok(MemoryBacking::FilePrivate { beyond_eof: true });
                    }
                    let count = (node.size() - position).min(buffer.len() as u64) as usize;
                    let got = filesystem
                        .read_at(&node, position, &mut buffer[..count])
                        .map_err(|_| UserError::BackingIo)?;
                    if got != count {
                        return Err(UserError::BackingIo);
                    }
                    Ok(MemoryBacking::FilePrivate { beyond_eof: false })
                })
            }
            .map_err(error)?;
        }
        crate::arch::paging::flush_instructions();
        Ok(address as i64)
    }
    pub fn initial(pool: &'a fd::OpenFiles<Target>, cwd: &[u8]) -> Result<Self, i64> {
        let mut table = fd::Table::new();
        table
            .open(pool, Target::Input, 0, false)
            .map_err(fd_error)?;
        table
            .open(pool, Target::Output, 1, false)
            .map_err(fd_error)?;
        table
            .open(pool, Target::Output, 1, false)
            .map_err(fd_error)?;
        Ok(Self {
            table,
            cwd: copy_bytes(cwd)?,
        })
    }

    pub fn fork_copy(&self) -> Result<Self, i64> {
        let cwd = copy_bytes(&self.cwd)?;
        let table = self.table.fork_copy().map_err(fd_error)?;
        Ok(Self { table, cwd })
    }

    fn path(
        &self,
        space: &UserAddressSpace<'_, '_>,
        address: usize,
        dirfd: i32,
    ) -> Result<Vec<u8>, i64> {
        let mut raw = Vec::new();
        raw.try_reserve_exact(4096).map_err(|_| -12)?;
        for offset in 0..4096 {
            let mut byte = [0];
            space
                .copy_from_user(address.checked_add(offset).ok_or(-14)?, &mut byte)
                .map_err(|_| -14)?;
            if byte[0] == 0 {
                if raw.is_empty() {
                    return Err(-2);
                }
                if raw[0] == b'/' {
                    return Ok(raw);
                }
                let description;
                let base = if dirfd == -100 {
                    &self.cwd[..]
                } else {
                    description = self.table.description(dirfd as usize).map_err(fd_error)?;
                    match &description.object {
                        Target::Disk { node, path } if node.is_directory() => &path[..],
                        _ => return Err(-20),
                    }
                };
                let joined_length = base.len() + usize::from(!base.ends_with(b"/")) + raw.len();
                if joined_length >= 4096 {
                    return Err(-36);
                }
                let mut joined = Vec::new();
                joined.try_reserve_exact(joined_length).map_err(|_| -12)?;
                joined.extend_from_slice(base);
                if !joined.ends_with(b"/") {
                    joined.push(b'/');
                }
                joined.extend_from_slice(&raw);
                return Ok(joined);
            }
            raw.push(byte[0]);
        }
        Err(-36)
    }

    /// Normalize only AFTER filesystem lookup validated each component's
    /// directory type. Otherwise /regular/.. would incorrectly become root.
    fn canonical(path: &[u8]) -> Result<Vec<u8>, i64> {
        let mut out = Vec::new();
        out.try_reserve_exact(path.len().max(1)).map_err(|_| -12)?;
        out.push(b'/');
        for component in path.split(|&byte| byte == b'/') {
            match component {
                b"" | b"." => {}
                b".." => {
                    if out.len() > 1 {
                        let slash = out
                            .iter()
                            .rposition(|&byte| byte == b'/')
                            .expect("absolute path");
                        out.truncate(slash.max(1));
                    }
                }
                name => {
                    if out.len() != 1 {
                        out.push(b'/');
                    }
                    out.extend_from_slice(name);
                }
            }
        }
        Ok(out)
    }

    pub fn dispatch(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
    ) -> i64 {
        self.dispatch_inner(pool, fs, space, request)
            .unwrap_or_else(|error| error)
    }

    fn dispatch_inner(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
    ) -> Result<i64, i64> {
        let a = request.args;
        let descriptor = a[0] as u32 as i32 as usize;
        match request.number {
            48 => {
                let mode = a[2] as u32;
                if mode & !7 != 0 {
                    return Err(-22);
                }
                let path = self.path(space, a[1], a[0] as u32 as i32)?;
                let node = fs
                    .as_deref_mut()
                    .ok_or(-19)?
                    .lookup(&path)
                    .map_err(fs_error)?;
                // All current bootstrap tasks have real/effective UID0.
                // Root can read/search, but the backing mount is readonly;
                // executing a regular file still requires an execute bit.
                if mode & 2 != 0 {
                    return Err(-30);
                }
                if mode & 1 != 0 && node.is_regular() && node.mode() & 0o111 == 0 {
                    return Err(-13);
                }
                Ok(0)
            }
            80 => {
                let description = self.table.description(descriptor).map_err(fd_error)?;
                let (device, data) = match &description.object {
                    Target::Disk { node, .. } => fs
                        .as_deref_mut()
                        .ok_or(-19)?
                        .metadata(node)
                        .map_err(fs_error)?,
                    // This kernel's console is an anonymous character object,
                    // not a claim to be Linux ttyS0 or a disk inode. Its state
                    // begins at the software boot epoch and owns no data blocks.
                    Target::Input | Target::Output => (
                        0,
                        Metadata {
                            inode: 1,
                            mode: 0o020666,
                            links: 1,
                            block_size: 4096,
                            ..Metadata::default()
                        },
                    ),
                };
                let out = metadata::stat_bytes(&data, device, 0).ok_or(-75)?;
                space.check_writable(a[1], out.len()).map_err(|_| -14)?;
                space.copy_to_user(a[1], &out).map_err(|_| -14)?;
                Ok(0)
            }
            79 => {
                if a[3] as u32 & !(0x100 | 0x800) != 0 {
                    return Err(-22);
                }
                let path = self.path(space, a[1], a[0] as u32 as i32)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = filesystem.lookup(&path).map_err(fs_error)?;
                let (device, data) = filesystem.metadata(&node).map_err(fs_error)?;
                let out = metadata::stat_bytes(&data, device, 0).ok_or(-75)?;
                space.check_writable(a[2], out.len()).map_err(|_| -14)?;
                space.copy_to_user(a[2], &out).map_err(|_| -14)?;
                Ok(0)
            }
            61 => {
                let mut description = self.table.description(descriptor).map_err(fd_error)?;
                let Target::Disk { node, path } = &description.object else {
                    return Err(-20);
                };
                if !node.is_directory() {
                    return Err(-20);
                }
                let entries = fs
                    .as_deref_mut()
                    .ok_or(-19)?
                    .read_dir(node, path)
                    .map_err(fs_error)?;
                let index = usize::try_from(description.offset).map_err(|_| -22)?;
                if index >= entries.len() {
                    return Ok(0);
                }
                let capacity = (a[2] as u32 as usize).min(4096);
                let mut buffer = [0u8; 4096];
                let mut used = 0;
                let mut next = index;
                for entry in &entries[index..] {
                    let kind = metadata::dirent_type(entry.file_type()).ok_or(-5)?;
                    let Some(size) = metadata::dirent_bytes(
                        &mut buffer[used..capacity],
                        u64::from(entry.inode()),
                        (next + 1) as i64,
                        kind,
                        entry.name(),
                    ) else {
                        break;
                    };
                    let copied = a[1].checked_add(used).is_some_and(|address| {
                        space.check_writable(address, size).is_ok()
                            && space
                                .copy_to_user(address, &buffer[used..used + size])
                                .is_ok()
                    });
                    if !copied {
                        return if used == 0 { Err(-14) } else { Ok(used as i64) };
                    }
                    used += size;
                    next += 1;
                    // d_off denotes the next validated entry. A later user
                    // fault returns the successful prefix, preserving its
                    // shared cursor rather than replaying copied records.
                    description.offset = next as u64;
                }
                if used == 0 {
                    return Err(-22);
                }
                Ok(used as i64)
            }
            17 => {
                let count = self.cwd.len() + 1;
                if a[1] < count {
                    return Err(-34);
                }
                space.check_writable(a[0], count).map_err(|_| -14)?;
                space.copy_to_user(a[0], &self.cwd).map_err(|_| -14)?;
                space
                    .copy_to_user(a[0] + self.cwd.len(), &[0])
                    .map_err(|_| -14)?;
                Ok(count as i64)
            }
            23 => self
                .table
                .duplicate(descriptor)
                .map(|fd| fd as i64)
                .map_err(fd_error),
            24 => {
                let new = a[1] as u32 as i32 as usize;
                if descriptor == new || a[2] as u32 & !0x80000 != 0 {
                    return Err(-22);
                }
                self.table
                    .duplicate_to(descriptor, new, a[2] as u32 != 0)
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            49 => {
                let path = self.path(space, a[0], -100)?;
                let node = fs
                    .as_deref_mut()
                    .ok_or(-19)?
                    .lookup(&path)
                    .map_err(fs_error)?;
                if !node.is_directory() {
                    return Err(-20);
                }
                self.cwd = Self::canonical(&path)?;
                Ok(0)
            }
            56 => {
                let flags = a[2] as u32;
                if flags & 3 == 3 {
                    return Err(-22);
                }
                // Supported readonly regular/directory opens. Mutation is not
                // silently accepted even if the disk transport is writable.
                if flags & (3 | 0x40 | 0x80 | 0x200 | 0x400) != 0 {
                    return Err(-30);
                }
                if flags & !(0x80000 | 0x10000 | 0x20000 | 0x8000 | 0x800) != 0 {
                    return Err(-22);
                }
                let path = self.path(space, a[1], a[0] as u32 as i32)?;
                let node = fs
                    .as_deref_mut()
                    .ok_or(-19)?
                    .lookup(&path)
                    .map_err(fs_error)?;
                if flags & 0x10000 != 0 && !node.is_directory() {
                    return Err(-20);
                }
                let path = Self::canonical(&path)?;
                self.table
                    .open(
                        pool,
                        Target::Disk { node, path },
                        flags & !0x80000,
                        flags & 0x80000 != 0,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            57 => {
                self.table.close(descriptor).map_err(fd_error)?;
                Ok(0)
            }
            62 => {
                let mut description = self.table.description(descriptor).map_err(fd_error)?;
                let Target::Disk { node, .. } = &description.object else {
                    return Err(-29);
                };
                let directory = node.is_directory();
                let base = match a[2] as u32 {
                    0 => 0,
                    1 => description.offset as i128,
                    2 if !directory => node.size() as i128,
                    _ => return Err(-22),
                };
                let new = base + (a[1] as i64 as i128);
                if new < 0 {
                    return Err(-22);
                }
                if new > i64::MAX as i128 {
                    return Err(-75);
                }
                description.offset = new as u64;
                Ok(new as i64)
            }
            63 => {
                let mut description = self.table.description(descriptor).map_err(fd_error)?;
                let Target::Disk { node, .. } = &description.object else {
                    return Err(if matches!(&description.object, Target::Input) {
                        -95
                    } else {
                        -9
                    });
                };
                let node = *node;
                if node.is_directory() {
                    return Err(-21);
                }
                // Bound the single syscall, not the file. A legal short read
                // limits kernel latency/memory and leaves the shared offset.
                let want = a[2]
                    .min(4096)
                    .min(node.size().saturating_sub(description.offset) as usize);
                if want == 0 {
                    return Ok(0);
                }
                space.check_writable(a[1], want).map_err(|_| -14)?;
                let mut buffer = [0; 4096];
                let read = fs
                    .as_deref_mut()
                    .ok_or(-19)?
                    .read_at(&node, description.offset, &mut buffer[..want])
                    .map_err(fs_error)?;
                space.copy_to_user(a[1], &buffer[..read]).map_err(|_| -14)?;
                description.offset += read as u64;
                Ok(read as i64)
            }
            64 | 66 => {
                let description = self.table.description(descriptor).map_err(fd_error)?;
                match &description.object {
                    Target::Input => Err(-9),
                    Target::Disk { .. } => Err(-9),
                    Target::Output => {
                        drop(description);
                        Ok(crate::syscall::standalone_file(
                            crate::syscall::FileRequest {
                                number: request.number,
                                args: [1, a[1], a[2], 0],
                            },
                            space,
                        ))
                    }
                }
            }
            _ => {
                crate::syscall::record_unsupported(request.number);
                Err(-38)
            }
        }
    }
}
