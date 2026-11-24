//! Run a user program that comes from a disk.
//!
//! The entry finds the block device of the platform, opens the volume of the
//! file system that the device holds, reads the bytes of the program through
//! the generic reader of the format and hands them to the loader of the
//! kernel. The loader is the same one that the initrd uses: this module only
//! brings the bytes, it does not map a page, build an argument vector or run
//! a program by itself.
//!
//! The path of the program is a property of the boot, not of the image: the
//! kernel does not know the name of any program of the test suite, and it
//! does not know what the program is going to print.
//!
//! The device is taken over by this entry, so that a kernel that reads a
//! program from a disk does not contain a probe that takes the device over.

use alloc::string::String;
use alloc::vec::Vec;

use gensokyo::boot::BootInfo;
use gensokyo::fs::ext4_file::{ReadOnlyVolume, MAX_READ};
use gensokyo::mm::owned::FramePool;
use gensokyo::mm::phys::IdentityRam;
use gensokyo::task::TaskTable;

use crate::arch::block::BlockDevice;
use crate::block_device::{find_device, DeviceFailure, SectorDevice};
use crate::paging::KernelPaging;
use crate::user_elf::{self, LoadOutcome, RunOptions};

/// The path of the program on the disk.
///
/// The path is a property of the boot. It names no program of the test suite
/// and it holds no content of one.
#[cfg(not(feature = "disk-suite"))]
pub const PROGRAM_PATH: &[u8] = b"/init";

/// The name of the program in the argument vector.
///
/// The name is the name that the loader of the initrd uses, so that both
/// sources of a program build the same argument vector.
#[cfg(not(feature = "disk-suite"))]
const PROGRAM_NAME: &[u8] = user_elf::DEFAULT_PROGRAM_NAME;

/// The largest program that this entry reads from the disk.
///
/// The bound is the bound of the loader, so that the bytes of a program on a
/// disk and the bytes of a program in the initrd are bounded the same way.
pub const MAX_PROGRAM_BYTES: u64 = user_elf::MAX_PROGRAM_BYTES as u64;

pub struct FilePolicy<'a> {
    pub options: RunOptions<'a>,
    pub additions: Option<&'a mut gensokyo::fs::overlay::RootState>,
}

/// Read the program from the disk and run it.
///
/// The bytes of the program are read completely before the program starts.
/// A file that is missing, a file that is not a regular file, a file without
/// bytes, a file that is too large and a file that cannot be read are all
/// refused before the user mode is entered, and the bytes that were read
/// before a failure are dropped.
#[cfg(not(feature = "disk-suite"))]
pub fn run(
    pool: &FramePool<'_>,
    ram: &IdentityRam,
    kernel: &mut KernelPaging<'_, '_>,
    boot: &BootInfo,
    tasks: &mut TaskTable,
) -> LoadOutcome {
    let mut volume = match open_volume(kernel, boot) {
        Ok(volume) => volume,
        Err(reason) => return LoadOutcome::Rejected(reason),
    };
    run_path(
        pool,
        ram,
        kernel,
        &mut volume,
        PROGRAM_PATH,
        FilePolicy {
            options: RunOptions::named(PROGRAM_NAME),
            additions: None,
        },
        tasks,
    )
}

/// Claim the device once and keep its validated volume alive across program
/// runs. Completed requests and the driver's retained queue keep their
/// existing ownership contracts; this does not reset or reopen the device.
pub fn open_volume(
    kernel: &mut KernelPaging<'_, '_>,
    boot: &BootInfo,
) -> Result<ReadOnlyVolume<SectorDevice>, &'static str> {
    let address = match find_device(kernel, boot) {
        Ok(address) => address,
        Err(failure) => {
            crate::println!(
                "Gensokyo: disk elf: the block device of the platform was not found: {}",
                failure
            );
            return Err("no block device");
        }
    };
    crate::println!("Gensokyo: disk elf: the block device is at {address:#x}");
    // SAFETY: the slot is mapped as a device window of the kernel half, and
    // the device behind it answered with the identity of a block device of
    // the legacy transport.
    let device = match unsafe { BlockDevice::open(address) } {
        Ok(device) => device,
        Err(error) => {
            let failure = DeviceFailure::OpenFailed { error };
            crate::println!(
                "Gensokyo: disk elf: the device could not be taken over: {}",
                failure
            );
            return Err("no block device");
        }
    };
    crate::println!(
        "Gensokyo: disk elf: the capacity is {} sector(s), the device is {}",
        device.capacity(),
        if device.readonly() {
            "read only"
        } else {
            "writable"
        }
    );

    // The volume owns the device and the superblock that it checked, so that
    // every byte of the program comes from the file system of this device.
    match ReadOnlyVolume::open(SectorDevice { device }) {
        Ok(volume) => Ok(volume),
        Err(error) => {
            let failure = DeviceFailure::Format(error);
            crate::println!(
                "Gensokyo: disk elf: the file system was refused: {}",
                failure
            );
            Err("the file system was refused")
        }
    }
}

/// Read one absolute path and run it in a new address space. The caller owns
/// the volume and task table for the full call; no file/user-buffer borrow
/// escapes. A refusal drops partial bytes before another program is tried.
pub fn run_path(
    pool: &FramePool<'_>,
    ram: &IdentityRam,
    kernel: &KernelPaging<'_, '_>,
    volume: &mut ReadOnlyVolume<SectorDevice>,
    path: &[u8],
    policy: FilePolicy<'_>,
    tasks: &mut TaskTable,
) -> LoadOutcome {
    let options = policy.options;
    let node = match volume.lookup(path) {
        Ok(node) => node,
        Err(error) => {
            crate::println!(
                "Gensokyo: disk elf: the path {} was refused: {}",
                String::from_utf8_lossy(path),
                error
            );
            return LoadOutcome::Rejected("the program is not on the disk");
        }
    };
    if !node.is_regular() {
        crate::println!(
            "Gensokyo: disk elf: the path {} is not a regular file",
            String::from_utf8_lossy(path)
        );
        return LoadOutcome::Rejected("the program is not a regular file");
    }
    let size = node.size();
    if size == 0 {
        crate::println!("Gensokyo: disk elf: the program is empty");
        return LoadOutcome::Rejected("the program is empty");
    }
    if size > MAX_PROGRAM_BYTES {
        crate::println!(
            "Gensokyo: disk elf: the program is too large: {} bytes, the limit is {}",
            size,
            MAX_PROGRAM_BYTES
        );
        return LoadOutcome::Rejected("the program is too large");
    }
    crate::println!(
        "Gensokyo: disk elf: the program {} was found: inode={} size={} bytes",
        String::from_utf8_lossy(path),
        node.number(),
        size
    );

    let mut bytes: Vec<u8> = Vec::new();
    if bytes.try_reserve(size as usize).is_err() {
        crate::println!("Gensokyo: disk elf: no memory for the program");
        return LoadOutcome::Rejected("no memory for the program");
    }
    bytes.resize(size as usize, 0);
    let mut offset = 0u64;
    while offset < size {
        let want = core::cmp::min(MAX_READ as u64, size - offset) as usize;
        let start = offset as usize;
        let read = match volume.read_at(&node, offset, &mut bytes[start..start + want]) {
            Ok(read) => read,
            Err(error) => {
                crate::println!(
                    "Gensokyo: disk elf: the program could not be read at {}: {}",
                    offset,
                    error
                );
                return LoadOutcome::Rejected("the program could not be read");
            }
        };
        if read != want {
            crate::println!(
                "Gensokyo: disk elf: the program was read short: {} byte(s) instead of {}",
                read,
                want
            );
            return LoadOutcome::Rejected("the program was read short");
        }
        offset += read as u64;
    }
    crate::println!(
        "Gensokyo: disk elf: the program was read: {} byte(s), the device received {} request(s)",
        bytes.len(),
        volume.device().submitted()
    );

    // The same loader that the initrd uses.
    let mut namespace =
        match gensokyo::fs::namespace::ReadOnlyNamespace::new(volume, options.bindings) {
            Ok(namespace) => namespace,
            Err(error) => {
                crate::println!("Gensokyo: disk elf: namespace refused: {}", error);
                return LoadOutcome::Rejected("invalid file namespace");
            }
        };
    #[cfg(feature = "writable-tmp")]
    let mut mounted = match gensokyo::fs::vfs::RamMount::new(
        &mut namespace,
        b"/tmp",
        gensokyo::fs::ramfs::Limits::default(),
        gensokyo::fs::metadata::Timestamp::default(),
    ) {
        Ok(mounted) => mounted,
        Err(_) => return LoadOutcome::Rejected("temporary RAM mount failed"),
    };
    #[cfg(not(feature = "writable-tmp"))]
    {
        if let Some(state) = policy.additions {
            let mut overlay = gensokyo::fs::overlay::RootOverlay::new(&mut namespace, state);
            return user_elf::run_bytes(
                pool,
                ram,
                kernel,
                &bytes,
                options,
                tasks,
                Some(&mut overlay),
            );
        }
        user_elf::run_bytes(
            pool,
            ram,
            kernel,
            &bytes,
            options,
            tasks,
            Some(&mut namespace),
        )
    }
    #[cfg(feature = "writable-tmp")]
    {
        let _ = policy.additions;
        // The development mount is scoped to the family, unlike root state.
        user_elf::run_bytes(
            pool,
            ram,
            kernel,
            &bytes,
            options,
            tasks,
            Some(&mut mounted),
        )
    }
}
