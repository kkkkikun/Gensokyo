//! Load a user program and run it.
//!
//! This is the one loader of the kernel. It validates the main image and
//! any interpreter, maps their segments into a fresh user
//! address space and enters the program with the startup block that the
//! upstream static CRT expects.
//!
//! Two adapters bring the bytes to it. The adapter of the initrd reads the
//! region that the firmware reserved and copies it out of the identity
//! mapping; it exists only in the build that reads a program from the initrd.
//! The adapter of the disk reads the bytes of a file through the reader of
//! the format of the file system; it exists only in the build that reads a
//! program from a disk. Both of them hand the bytes to the same loader, so
//! there is one implementation of the validation, of the address space, of
//! the arguments, of the process identity and of the release of the frames.
//!
//! Nothing about the program is assumed: the entry point, the segments and
//! the permissions all come from the validated image. The name of the
//! program is a boot parameter of the loader, not a property of the image.

use alloc::{rc::Rc, vec::Vec};

// The adapter of the initrd exists only in the build that reads a program
// from the initrd. The loader itself is shared by every source of a program.
#[cfg(feature = "user-elf")]
use gensokyo::boot::{BootInfo, Region};
use gensokyo::elf::{ImageRole, Limits, Program, USER_STACK_BYTES};
use gensokyo::mm::ext4_cache::Ext4PageCache;
use gensokyo::mm::owned::{FramePool, OwnedFrames};
use gensokyo::mm::paging::Permissions;
use gensokyo::mm::phys::{self, IdentityRam};
use gensokyo::mm::user::{
    SegmentPageSource, UserAddressSpace, UserPagePolicy, USER_VA_END, USER_VA_START,
};
use gensokyo::mm::PhysAddr;
use gensokyo::user_image::{segment_page_range, startup_layout_aux_data, StartupLayout};

use crate::user::UserEnd;

/// The page size of the user mapping.
const PAGE_SIZE: u64 = 4096;
/// Largest initrd program the legacy single-buffer adapter reads, in bytes.
#[cfg(feature = "user-elf")]
pub const MAX_PROGRAM_BYTES: usize = 1024 * 1024;
/// Largest program streamed directly from a filesystem node into user frames.
pub const MAX_STREAMED_PROGRAM_BYTES: u64 = 16 * 1024 * 1024;
/// Initial private pages for the main image, interpreter and stack. Runtime
/// VM has its own limits. Static contest binaries (e.g. LA64 glibc busybox at
/// 814 loadable pages) plus dynamic interpreters and 16 stack pages fit inside
/// 2048 pages (8 MiB) while still bounding malformed images before mapping.
const MAX_STARTUP_PAGES: usize = 2048;
// Deterministic placement inside the restricted user window, not ASLR.
const MAIN_PIE_BIAS: u64 = 0x0100_0000;
const INTERPRETER_BIAS: u64 = 0x2000_0000;
/// The default name of the loaded program in the argument vector.
///
/// The name is a property of the boot, not of the image, so it stays generic.
#[cfg(any(feature = "user-elf", not(feature = "disk-suite")))]
pub const DEFAULT_PROGRAM_NAME: &[u8] = b"init";

/// Caller-owned boot policy, separate from ELF validation and timer hardware.
/// The name is copied to the user stack. A budget, if supplied by the suite,
/// uses the platform clock; legacy single-program adapters remain unlimited.
pub struct RunOptions<'a> {
    pub program_name: &'a [u8],
    pub directory: &'a [u8],
    pub command: Option<gensokyo::boot_plan::Command<'a>>,
    pub library_env: Option<&'a [u8]>,
    #[cfg(feature = "disk-suite")]
    pub ltp_root: Option<&'a [u8]>,
    #[cfg(feature = "disk-elf")]
    pub bindings: &'a [gensokyo::fs::namespace::Binding<'a>],
    #[cfg(feature = "disk-suite")]
    pub budget: Option<gensokyo::time::Timespec>,
}

impl<'a> RunOptions<'a> {
    pub fn named(program_name: &'a [u8]) -> Self {
        Self {
            program_name,
            directory: b"/",
            command: None,
            library_env: None,
            #[cfg(feature = "disk-suite")]
            ltp_root: None,
            #[cfg(feature = "disk-elf")]
            bindings: &[],
            #[cfg(feature = "disk-suite")]
            budget: None,
        }
    }
}

/// The outcome of the loading attempt.
pub enum LoadOutcome {
    /// No initrd was handed to the kernel.
    ///
    /// The variant exists only in the build that reads a program from the
    /// initrd: the entry that reads a program from a disk never looks for an
    /// initrd at all.
    #[cfg(feature = "user-elf")]
    NoInitrd,
    /// The image was rejected before or during the loading.
    Rejected(&'static str),
    /// The image was loaded and the program ran.
    Ran(UserEnd),
}

fn open_interpreter(
    filesystem: &mut dyn crate::file::FileSystem,
    path: &[u8],
) -> Result<(crate::file::Node, u64), &'static str> {
    let node = filesystem
        .lookup(path)
        .map_err(|error| match crate::file::fs_error(error) {
            -2 => "interpreter path lookup failed",
            -12 => "no interpreter memory",
            -20 => "interpreter path not directory",
            -36 => "interpreter path too long",
            -95 => "unsupported interpreter filesystem",
            _ => "interpreter lookup I/O failed",
        })?;
    if !node.is_regular() {
        return Err("interpreter is not a regular file");
    }
    let metadata = filesystem
        .metadata(&node)
        .map_err(|error| {
            if crate::file::fs_error(error) == -12 {
                "no interpreter memory"
            } else {
                "interpreter metadata failed"
            }
        })?
        .1;
    if metadata.mode & 0o111 == 0 {
        return Err("interpreter permission denied");
    }
    if metadata.mode & 0o6000 != 0 {
        return Err("unsupported interpreter credentials");
    }
    Ok((node, metadata.size))
}

/// Read one validated range from the same owned node. The loader runs on
/// the kernel root without another user task running or mutating the file.
fn read_file_at(
    filesystem: &mut dyn crate::file::FileSystem,
    node: &crate::file::Node,
    offset: u64,
    out: &mut [u8],
    nomem_error: &'static str,
    read_error: &'static str,
    short_error: &'static str,
) -> Result<(), &'static str> {
    let got = filesystem.read_at(node, offset, out).map_err(|error| {
        if crate::file::fs_error(error) == -12 {
            nomem_error
        } else {
            read_error
        }
    })?;
    if got != out.len() {
        return Err(short_error);
    }
    Ok(())
}

/// Load the initrd image and run it.
///
/// The initrd region is reserved during boot, so its content is stable for
/// the whole run and it is not handed to the frame allocator. The loader
/// checks that the region really lies inside the reserved RAM of the boot
/// information before it reads a single byte, and it reads the bytes through
/// the identity mapping of physical RAM.
#[cfg(feature = "user-elf")]
pub fn run(
    pool: &FramePool<'_>,
    ram: &IdentityRam,
    kernel: &crate::paging::KernelPaging<'_, '_>,
    boot: &BootInfo,
    program_name: &[u8],
    tasks: &mut gensokyo::task::TaskTable,
) -> LoadOutcome {
    let Some(region) = boot.initrd else {
        crate::println!("Gensokyo: user elf: no initrd was handed to the kernel");
        return LoadOutcome::NoInitrd;
    };
    if region.end <= region.start {
        crate::println!("Gensokyo: user elf: the initrd region is empty");
        return LoadOutcome::Rejected("empty initrd");
    }
    if !is_reserved_ram(boot, region) {
        crate::println!(
            "Gensokyo: user elf: the initrd {:#x}..{:#x} is not reserved RAM of this boot",
            region.start,
            region.end
        );
        return LoadOutcome::Rejected("the initrd is not reserved RAM");
    }
    let length = region.end - region.start;
    if length > MAX_PROGRAM_BYTES {
        crate::println!(
            "Gensokyo: user elf: the initrd is too large: {} bytes",
            length
        );
        return LoadOutcome::Rejected("initrd too large");
    }
    crate::heap::reset_peak();
    let mut bytes = alloc::vec![0u8; length];
    // SAFETY: the region was just checked to be reserved RAM of this boot, so
    // it is mapped, it is not handed to the frame allocator and the firmware
    // does not change it after boot. The copy reads exactly the reserved range.
    unsafe { phys::copy_from_identity(ram, PhysAddr(region.start), &mut bytes) };
    crate::println!(
        "Gensokyo: user elf: initrd at {:#x}..{:#x} ({} bytes)",
        region.start,
        region.end,
        length
    );

    run_bytes(
        pool,
        ram,
        kernel,
        bytes,
        RunOptions::named(program_name),
        tasks,
        None,
    )
}

/// Source of a main ELF image loaded by [`prepare_image`].
pub(crate) enum ImageSource {
    #[cfg(feature = "user-elf")]
    Memory(Vec<u8>),
    File {
        node: crate::file::Node,
        file_len: u64,
    },
}

/// Load a user program from owned bytes and run it (initrd adapter).
#[cfg(feature = "user-elf")]
pub fn run_bytes(
    pool: &FramePool<'_>,
    ram: &IdentityRam,
    kernel: &crate::paging::KernelPaging<'_, '_>,
    bytes: Vec<u8>,
    options: RunOptions<'_>,
    tasks: &mut gensokyo::task::TaskTable,
    filesystem: Option<&mut dyn crate::file::FileSystem>,
) -> LoadOutcome {
    run_image(
        pool,
        ram,
        kernel,
        ImageSource::Memory(bytes),
        options,
        tasks,
        filesystem,
    )
}

/// Stream a validated regular ELF file from a filesystem node directly into
/// user frames without staging the entire file on the kernel heap.
#[cfg(feature = "disk-elf")]
#[allow(clippy::too_many_arguments)]
pub fn run_file(
    pool: &FramePool<'_>,
    ram: &IdentityRam,
    kernel: &crate::paging::KernelPaging<'_, '_>,
    node: crate::file::Node,
    file_len: u64,
    options: RunOptions<'_>,
    tasks: &mut gensokyo::task::TaskTable,
    filesystem: &mut dyn crate::file::FileSystem,
) -> LoadOutcome {
    run_image(
        pool,
        ram,
        kernel,
        ImageSource::File { node, file_len },
        options,
        tasks,
        Some(filesystem),
    )
}

pub(crate) struct PreparedImage<'pool, 'storage> {
    pub(crate) space: UserAddressSpace<'pool, 'storage>,
    pub(crate) entry: usize,
    pub(crate) stack: usize,
    free_before: usize,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_image<'pool, 'storage>(
    pool: &'pool FramePool<'storage>,
    ram: &'pool IdentityRam,
    kernel: &crate::paging::KernelPaging<'_, '_>,
    source: ImageSource,
    options: &RunOptions<'_>,
    filesystem: &mut Option<&mut dyn crate::file::FileSystem>,
    mut ext4_cache: Option<&mut Ext4PageCache<'pool, 'storage>>,
    exec: Option<&gensokyo::exec::Input>,
) -> Result<PreparedImage<'pool, 'storage>, &'static str> {
    // exec runs between user output markers. Bootstrap diagnostics must never
    // become user payload (or alter an upstream checker's input).
    macro_rules! image_log {
        ($($arg:tt)*) => { if exec.is_none() { crate::println!($($arg)*); } };
    }
    let limits = Limits::kernel_user_elf();
    let program = match &source {
        #[cfg(feature = "user-elf")]
        ImageSource::Memory(bytes) => {
            if bytes.len() > MAX_PROGRAM_BYTES {
                image_log!(
                    "Gensokyo: user elf: the image is too large: {} bytes",
                    bytes.len()
                );
                return Err("image too large");
            }
            gensokyo::elf::parse_image(
                bytes,
                &limits,
                ImageRole::Main {
                    pie_bias: MAIN_PIE_BIAS,
                },
            )
            .map_err(|error| {
                image_log!("Gensokyo: user elf: the image was rejected: {:?}", error);
                if error == gensokyo::elf::ElfError::NoMemory {
                    "no ELF metadata memory"
                } else {
                    "validator rejected the image"
                }
            })?
        }
        ImageSource::File { node, file_len } => {
            if *file_len == 0 || *file_len > MAX_STREAMED_PROGRAM_BYTES {
                image_log!(
                    "Gensokyo: user elf: the image is too large: {} bytes",
                    file_len
                );
                return Err("image too large");
            }
            let fs = filesystem
                .as_deref_mut()
                .ok_or("image needs a filesystem")?;
            let mut read_failure = None;
            gensokyo::elf::parse_image_from(
                *file_len,
                &limits,
                ImageRole::Main {
                    pie_bias: MAIN_PIE_BIAS,
                },
                |offset, out| {
                    read_file_cached_or_at(
                        fs,
                        ext4_cache.as_deref_mut(),
                        pool,
                        ram,
                        node,
                        offset,
                        out,
                        "no image memory",
                        "image read failed",
                        "short image read",
                    )
                    .inspect_err(|&reason| read_failure = Some(reason))
                    .map_err(|_| gensokyo::elf::ElfError::ReadFailed)
                },
            )
            .map_err(|error| {
                image_log!("Gensokyo: user elf: the image was rejected: {:?}", error);
                if let Some(reason) = read_failure {
                    reason
                } else if error == gensokyo::elf::ElfError::NoMemory {
                    "no ELF metadata memory"
                } else {
                    "validator rejected the image"
                }
            })?
        }
    };
    if let Err(reason) = reject_shared_pages(&program) {
        image_log!("Gensokyo: user elf: the image is not supported: {}", reason);
        return Err("unsupported segment layout");
    }
    let main_pages = count_pages(&program).map_err(|reason| {
        image_log!("Gensokyo: user elf: the image is too large: {}", reason);
        "image too large"
    })?;
    let stack_pages = (USER_STACK_BYTES / PAGE_SIZE) as usize;
    let admit = |interpreter_pages| {
        let total = main_pages
            .checked_add(interpreter_pages)
            .and_then(|images| images.checked_add(stack_pages))
            .ok_or("page count overflow")?;
        if total > MAX_STARTUP_PAGES {
            image_log!(
                "Gensokyo: user elf: startup budget refused: main={main_pages} interpreter={interpreter_pages} stack={stack_pages} total={total} limit={MAX_STARTUP_PAGES}"
            );
            return Err("too many pages");
        }
        Ok(total)
    };
    let main_and_stack = admit(0)?;
    let heap_start = heap_start(&program).ok_or_else(|| {
        image_log!("Gensokyo: user elf: the image has no room for a heap");
        "no room for a heap"
    })?;
    let mut heap_limit = gensokyo::mm::user::heap_limit(heap_start).ok_or_else(|| {
        image_log!("Gensokyo: user elf: the heap has no room");
        "no room for a heap"
    })?;
    // The initial stack stays in the low window even for a high-address ELF.
    if heap_start < USER_VA_END {
        heap_limit = heap_limit.min(USER_VA_END - USER_STACK_BYTES as usize);
    }

    let free_before = pool.free_frames();
    let mut space = if let Some(plan) = kernel.share_plan() {
        UserAddressSpace::new_sharing_kernel(&plan, pool, ram).map_err(|error| {
            image_log!("Gensokyo: user elf: no user address space: {:?}", error);
            "no user address space"
        })?
    } else {
        let (tables, store) = kernel.kernel_half();
        let mut s =
            UserAddressSpace::new(crate::arch::paging::FORMAT, pool, ram).map_err(|error| {
                image_log!("Gensokyo: user elf: no user address space: {:?}", error);
                "no user address space"
            })?;
        s.share_kernel_half(tables, store).map_err(|error| {
            image_log!("Gensokyo: user elf: no kernel half: {:?}", error);
            "no kernel half"
        })?;
        s
    };
    let mut scratch: Option<Vec<u8>> = match source {
        #[cfg(feature = "user-elf")]
        ImageSource::Memory(bytes) => {
            for segment in program.loads() {
                if let Err(error) =
                    map_segment(&mut space, ram, &mut SegmentSource::Memory(&bytes), segment)
                {
                    image_log!(
                        "Gensokyo: user elf: the segment at {:#x} was not mapped: {}",
                        segment.vaddr,
                        error
                    );
                    return Err("segment not mapped");
                }
            }
            // Owned main ELF bytes are fully copied into physical frames above; drop
            // them before reading any dynamic interpreter to keep the heap available
            // for its metadata, scratch page and the eventual process family.
            drop(bytes);
            None
        }
        ImageSource::File { node, file_len } => {
            let fs = filesystem
                .as_deref_mut()
                .ok_or("image needs a filesystem")?;
            let use_disk_cache = matches!(node, crate::file::Node::Disk(_)) && ext4_cache.is_some();
            if use_disk_cache {
                let crate::file::Node::Disk(disk_node) = node else {
                    unreachable!("checked Disk node");
                };
                let cache = ext4_cache.as_deref_mut().expect("checked ext4 cache");
                for segment in program.loads() {
                    if let Err(error) = map_segment_disk_cached(
                        &mut space,
                        pool,
                        ram,
                        fs,
                        cache,
                        disk_node,
                        file_len,
                        segment,
                        "no image memory",
                        "image read failed",
                        "short image read",
                    ) {
                        image_log!(
                            "Gensokyo: user elf: the segment at {:#x} was not mapped: {}",
                            segment.vaddr,
                            error
                        );
                        return Err("segment not mapped");
                    }
                }
                None
            } else {
                const ELF_CHUNK_BYTES: usize = 16 * PAGE_SIZE as usize;
                let want_cap = (file_len as usize)
                    .next_multiple_of(PAGE_SIZE as usize)
                    .clamp(PAGE_SIZE as usize, ELF_CHUNK_BYTES);
                let mut page_scratch = Vec::new();
                let cap = if page_scratch.try_reserve_exact(want_cap).is_ok() {
                    want_cap
                } else {
                    page_scratch
                        .try_reserve_exact(PAGE_SIZE as usize)
                        .map_err(|_| "no image memory")?;
                    PAGE_SIZE as usize
                };
                page_scratch.resize(cap, 0);
                let mut seg_source = SegmentSource::File {
                    filesystem: fs,
                    node: &node,
                    file_len,
                    scratch: &mut page_scratch,
                    buf_offset: 0,
                    buf_len: 0,
                    nomem_error: "no image memory",
                    read_error: "image read failed",
                    short_error: "short image read",
                };
                for segment in program.loads() {
                    if let Err(error) = map_segment(&mut space, ram, &mut seg_source, segment) {
                        image_log!(
                            "Gensokyo: user elf: the segment at {:#x} was not mapped: {}",
                            segment.vaddr,
                            error
                        );
                        return Err("segment not mapped");
                    }
                }
                drop(node);
                Some(page_scratch)
            }
        }
    };

    let (base, entry, interpreter_pages, total_pages) = if let Some(path) =
        program.interpreter.as_deref()
    {
        let fs = filesystem
            .as_deref_mut()
            .ok_or("interpreter needs a filesystem")?;
        let (node, file_len) = open_interpreter(fs, path).inspect_err(|&reason| {
            image_log!("Gensokyo: user elf: interpreter refused: {}", reason);
        })?;
        let mut read_failure = None;
        let parsed = gensokyo::elf::parse_image_from(
            file_len,
            &limits,
            ImageRole::Interpreter {
                pie_bias: INTERPRETER_BIAS,
            },
            |offset, out| {
                read_file_cached_or_at(
                    fs,
                    ext4_cache.as_deref_mut(),
                    pool,
                    ram,
                    &node,
                    offset,
                    out,
                    "no interpreter memory",
                    "interpreter read failed",
                    "short interpreter read",
                )
                .inspect_err(|&reason| read_failure = Some(reason))
                .map_err(|_| gensokyo::elf::ElfError::ReadFailed)
            },
        )
        .map_err(|error| {
            image_log!("Gensokyo: user elf: interpreter ELF refused: {:?}", error);
            if let Some(reason) = read_failure {
                reason
            } else if error == gensokyo::elf::ElfError::NoMemory {
                "no ELF metadata memory"
            } else {
                "invalid interpreter ELF"
            }
        })?;
        if reject_shared_pages(&parsed).is_err() {
            return Err("interpreter shares segment pages");
        }
        let interpreter_pages = count_pages(&parsed)?;
        let total_pages = admit(interpreter_pages)?;
        for a in program.loads() {
            for b in parsed.loads() {
                let (al, ah) = segment_page_range(a).expect("validated image range");
                let (bl, bh) = segment_page_range(b).expect("validated interpreter range");
                if al < bh && bl < ah {
                    return Err("image and interpreter overlap");
                }
            }
        }
        let use_interp_cache = matches!(node, crate::file::Node::Disk(_)) && ext4_cache.is_some();
        if use_interp_cache {
            let crate::file::Node::Disk(disk_node) = node else {
                unreachable!("checked Disk node");
            };
            let cache = ext4_cache.as_deref_mut().expect("checked ext4 cache");
            for segment in parsed.loads() {
                map_segment_disk_cached(
                    &mut space,
                    pool,
                    ram,
                    fs,
                    cache,
                    disk_node,
                    file_len,
                    segment,
                    "no interpreter memory",
                    "interpreter read failed",
                    "short interpreter read",
                )
                .inspect_err(|&reason| {
                    image_log!(
                        "Gensokyo: user elf: interpreter segment refused: {}",
                        reason
                    );
                })?;
            }
        } else {
            let interp_scratch = match scratch.as_mut() {
                Some(buf) => buf,
                None => {
                    const ELF_CHUNK_BYTES: usize = 16 * PAGE_SIZE as usize;
                    let mut page_scratch = Vec::new();
                    let cap = if page_scratch.try_reserve_exact(ELF_CHUNK_BYTES).is_ok() {
                        ELF_CHUNK_BYTES
                    } else {
                        page_scratch
                            .try_reserve_exact(PAGE_SIZE as usize)
                            .map_err(|_| "no interpreter memory")?;
                        PAGE_SIZE as usize
                    };
                    page_scratch.resize(cap, 0);
                    scratch.insert(page_scratch)
                }
            };
            let mut source = SegmentSource::File {
                filesystem: fs,
                node: &node,
                file_len,
                scratch: interp_scratch,
                buf_offset: 0,
                buf_len: 0,
                nomem_error: "no interpreter memory",
                read_error: "interpreter read failed",
                short_error: "short interpreter read",
            };
            for segment in parsed.loads() {
                map_segment(&mut space, ram, &mut source, segment).inspect_err(|&reason| {
                    image_log!(
                        "Gensokyo: user elf: interpreter segment refused: {}",
                        reason
                    );
                })?;
            }
        }
        if let Some(low) = parsed
            .loads()
            .filter_map(|s| segment_page_range(s).map(|r| r.0 as usize))
            .filter(|&low| low >= heap_start)
            .min()
        {
            heap_limit = heap_limit.min(low);
        }
        (
            parsed.load_bias,
            parsed.entry,
            interpreter_pages,
            total_pages,
        )
    } else {
        (0, program.entry, 0, main_and_stack)
    };
    drop(scratch);
    let need_icache_flush = ext4_cache.is_none_or(|c| c.take_populated_any());
    if need_icache_flush {
        crate::arch::paging::flush_instructions();
    }
    image_log!(
        "Gensokyo: user elf: the image is valid, entry={:#x}, {} loadable segments",
        program.entry,
        program.loads().count()
    );
    if heap_limit <= heap_start {
        return Err("no disjoint heap range");
    }
    space.set_heap(heap_start, heap_limit).map_err(|error| {
        image_log!("Gensokyo: user elf: no user heap: {:?}", error);
        "no user heap"
    })?;
    image_log!(
        "Gensokyo: user elf: the heap starts at {:#x} and ends before {:#x}",
        heap_start,
        heap_limit
    );
    image_log!(
        "Gensokyo: user elf: main-entry={:#x} main-bias={:#x} interpreter-base={:#x} initial-entry={:#x}",
        program.entry,
        program.load_bias,
        base,
        entry
    );
    let stack = build_stack(&mut space, options, &program, base, exec).inspect_err(|&reason| {
        image_log!("Gensokyo: user elf: no user stack: {}", reason);
    })?;
    // Pre-map the entry window (and AT_PHDR when present) so lazy-PTE segments
    // start executing with minimal initial demand faults.
    space.premap_lazy_window(entry as usize, 4, 28);
    if let Some(phdr) = program.phdr {
        space.premap_lazy_window(phdr as usize, 0, 2);
    }
    image_log!(
        "Gensokyo: user elf: startup pages main={main_pages} interpreter={interpreter_pages} stack={stack_pages} total={total_pages} limit={MAX_STARTUP_PAGES}"
    );
    drop(program);
    Ok(PreparedImage {
        space,
        entry: entry as usize,
        stack,
        free_before,
    })
}

fn run_image(
    pool: &FramePool<'_>,
    ram: &IdentityRam,
    kernel: &crate::paging::KernelPaging<'_, '_>,
    source: ImageSource,
    options: RunOptions<'_>,
    tasks: &mut gensokyo::task::TaskTable,
    mut filesystem: Option<&mut dyn crate::file::FileSystem>,
) -> LoadOutcome {
    let PreparedImage {
        space,
        entry,
        stack,
        free_before,
    } = match prepare_image(
        pool,
        ram,
        kernel,
        source,
        &options,
        &mut filesystem,
        None,
        None,
    ) {
        Ok(prepared) => prepared,
        Err(reason) => return LoadOutcome::Rejected(reason),
    };

    // The program gets a real process identity before it starts, so the system
    // calls it makes answer with the identity of this run. The identity is
    // created as a child of the real kernel supervisor that runs/reaps it;
    // no additional user-mode init program is assumed.
    // The guard is armed only after all fallible image/stack setup. It stays
    // alive until run_user restores the kernel root, and also cancels on an
    // identity-allocation refusal. No user-space borrow is held by the guard.
    #[cfg(feature = "disk-suite")]
    let budget = match options.budget.as_ref() {
        Some(duration) => match crate::arch::watchdog::arm(duration) {
            Ok(budget) => Some(budget),
            Err(reason) => return LoadOutcome::Rejected(reason),
        },
        None => None,
    };
    let identity = match tasks.spawn_supervised() {
        Ok(identity) => identity,
        Err(error) => {
            crate::println!("Gensokyo: user elf: no process identity: {}", error);
            return LoadOutcome::Rejected("no process identity");
        }
    };
    crate::println!(
        "Gensokyo: user elf: the program runs as pid={} parent={}",
        identity.pid().get(),
        identity.parent().map_or(0, gensokyo::task::ProcessId::get)
    );
    crate::syscall::reset_audit();
    let meminfo = gensokyo::fs::procfs::MemInfo::from_pool(pool);
    let cpuinfo = gensokyo::fs::procfs::CpuInfo {
        architecture: crate::arch::NAME,
        timebase_hz: crate::arch::time::CLOCK
            .timebase()
            .ok()
            .map(|clock| clock.frequency()),
    };
    let mut proc_fs = match filesystem {
        Some(lower) => match gensokyo::fs::procfs::ReadOnlyProc::new(lower, meminfo, cpuinfo) {
            Ok(proc_fs) => Some(proc_fs.with_rtc(crate::rtc::available())),
            Err(_) => {
                tasks
                    .exit(identity.pid())
                    .expect("rollback proc namespace failure");
                return LoadOutcome::Rejected("proc namespace allocation failed");
            }
        },
        None => None,
    };
    let heap_before_family = crate::heap::stats();
    let family = match crate::process::run(
        space,
        identity.pid(),
        tasks,
        kernel,
        (pool, ram),
        crate::process::Entry {
            pc: entry,
            stack,
            cwd: options.directory,
            name: options.program_name,
        },
        proc_fs.as_mut(),
    ) {
        Ok(family) => family,
        Err(reason) => return LoadOutcome::Rejected(reason),
    };
    let heap_after_family = crate::heap::stats();
    let heap_peak_used = crate::heap::peak_used();
    let outcome = family.end;
    #[cfg(feature = "disk-suite")]
    drop(budget);
    crate::println!(
        "Gensokyo: user elf: context resumptions: {}",
        family.resumptions
    );
    crate::println!(
        "Gensokyo: user elf: process family children={} reaped={}",
        family.children,
        family.reaped
    );
    crate::println!(
        "Gensokyo: user elf: blocked pipe calls: {}",
        family.file_blocks
    );
    crate::println!(
        "Gensokyo: user elf: live processes after the run: {}",
        tasks.live_count()
    );
    crate::syscall::report_audit();
    // The refusals of the heap are reported here, after the program stopped.
    // A message during the run would stand inside the output of the program,
    // and that output is what the upstream checker judges.
    crate::println!(
        "Gensokyo: user elf: refused heap requests: {}",
        family.refused_breaks
    );
    crate::println!(
        "Gensokyo: user elf: heap peak-used={} before-family-free={} before-family-largest={} after-family-free={}",
        heap_peak_used,
        heap_before_family.free,
        heap_before_family.largest_free,
        heap_after_family.free
    );
    if let Some(free) = family.fork_frames.min_free_after_publication {
        crate::println!(
            "Gensokyo: user elf: fork frames max-child-charge={} min-free-after-publication={}",
            family.fork_frames.max_child_charge,
            free
        );
    }
    let ff = family.fork_failures;
    if ff.signal
        + ff.files
        + ff.data_frames
        + ff.table_frames
        + ff.vm_metadata
        + ff.table_metadata
        + ff.capacity
        + ff.tid_fault
        > 0
    {
        crate::println!(
            "Gensokyo: user elf: fork failures signal={} files={} data-frames={} table-frames={} vm-metadata={} table-metadata={} capacity={} tid-fault={} fail-free={} fail-largest={} fail-frames={}",
            ff.signal,
            ff.files,
            ff.data_frames,
            ff.table_frames,
            ff.vm_metadata,
            ff.table_metadata,
            ff.capacity,
            ff.tid_fault,
            ff.last_fail_free,
            ff.last_fail_largest,
            ff.last_fail_frames,
        );
    }
    // The family runner already dropped every owned space on the kernel root,
    // including live descendants aborted by the absolute execution budget.
    let free_after = pool.free_frames();
    crate::println!(
        "Gensokyo: user elf: the program ended with {:?}, free frames before={} after={}",
        outcome,
        free_before,
        free_after
    );
    LoadOutcome::Ran(outcome)
}

/// Whether the region lies inside the RAM of this boot and is reserved.
///
/// The reservation is what keeps the content stable: the frame allocator
/// never hands these frames to anybody else.
#[cfg(feature = "user-elf")]
fn is_reserved_ram(boot: &BootInfo, region: Region) -> bool {
    let in_ram = boot
        .ram
        .as_slice()
        .iter()
        .any(|entry| region.start >= entry.start && region.end <= entry.end);
    let reserved = boot
        .reserved
        .as_slice()
        .iter()
        .any(|entry| region.start >= entry.start && region.end <= entry.end);
    in_ram && reserved
}

/// Reject images whose loadable segments share a page.
///
/// The validator allows a shared page when the permissions agree and at most
/// one segment brings file content into it. This loader maps every page
/// exactly once, so it does not implement that rule and refuses such an
/// image instead of mapping it partially.
fn reject_shared_pages(program: &Program) -> Result<(), &'static str> {
    // Header count is bounded by the validator. A quadratic scan avoids a
    // fallible allocation solely for overlap checks during exec preparation.
    for (index, segment) in program.loads().enumerate() {
        let (first, last) = segment_page_range(segment).ok_or("the segment range overflowed")?;
        for other in program.loads().take(index) {
            let (other_first, other_last) =
                segment_page_range(other).ok_or("the segment range overflowed")?;
            if first < other_last && other_first < last {
                return Err("two loadable segments share a page");
            }
        }
    }
    Ok(())
}

/// Count the user pages the loadable segments need.
fn count_pages(program: &Program) -> Result<usize, &'static str> {
    let mut total = 0usize;
    for segment in program.loads() {
        let (first, last) = segment_page_range(segment).ok_or("the segment range overflowed")?;
        let count = ((last - first) / PAGE_SIZE) as usize;
        total = total.checked_add(count).ok_or("page count overflowed")?;
    }
    Ok(total)
}

/// The first address behind the image, on a page boundary.
///
/// The heap of the program starts here, so the heap never overlaps the image.
fn heap_start(program: &Program) -> Option<usize> {
    let mut end = 0usize;
    for segment in program.loads() {
        let (_, last) = segment_page_range(segment)?;
        end = end.max(last as usize);
    }
    if end == 0 {
        return None;
    }
    Some(end)
}

enum SegmentSource<'a> {
    #[cfg(feature = "user-elf")]
    Memory(&'a [u8]),
    File {
        filesystem: &'a mut dyn crate::file::FileSystem,
        node: &'a crate::file::Node,
        file_len: u64,
        scratch: &'a mut [u8],
        buf_offset: u64,
        buf_len: usize,
        nomem_error: &'static str,
        read_error: &'static str,
        short_error: &'static str,
    },
}

impl SegmentSource<'_> {
    /// At most one page after validating the complete segment and file range.
    fn bytes(&mut self, offset: u64, count: usize) -> Result<&[u8], &'static str> {
        match self {
            #[cfg(feature = "user-elf")]
            Self::Memory(image) => {
                let start = usize::try_from(offset).map_err(|_| "segment offset overflow")?;
                let end = start.checked_add(count).ok_or("segment offset overflow")?;
                image
                    .get(start..end)
                    .ok_or("the segment reaches outside the image")
            }
            Self::File {
                filesystem,
                node,
                file_len,
                scratch,
                buf_offset,
                buf_len,
                nomem_error,
                read_error,
                short_error,
            } => {
                if count > scratch.len() {
                    return Err(short_error);
                }
                let hit = offset
                    .checked_sub(*buf_offset)
                    .and_then(|rel| usize::try_from(rel).ok())
                    .filter(|&rel| rel.checked_add(count).is_some_and(|end| end <= *buf_len));
                if let Some(rel) = hit {
                    return Ok(&scratch[rel..rel + count]);
                }
                let avail = file_len.saturating_sub(offset);
                let fill = scratch.len().min(avail.min(usize::MAX as u64) as usize);
                if fill < count {
                    return Err(short_error);
                }
                read_file_at(
                    *filesystem,
                    node,
                    offset,
                    &mut scratch[..fill],
                    nomem_error,
                    read_error,
                    short_error,
                )?;
                *buf_offset = offset;
                *buf_len = fill;
                Ok(&scratch[..count])
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn read_file_cached_or_at<'pool, 'storage>(
    filesystem: &mut dyn crate::file::FileSystem,
    ext4_cache: Option<&mut Ext4PageCache<'pool, 'storage>>,
    pool: &'pool FramePool<'storage>,
    ram: &IdentityRam,
    node: &crate::file::Node,
    offset: u64,
    out: &mut [u8],
    nomem_error: &'static str,
    read_error: &'static str,
    short_error: &'static str,
) -> Result<(), &'static str> {
    if let (crate::file::Node::Disk(disk_node), Some(cache)) = (node, ext4_cache) {
        let got = cache
            .read_bytes(filesystem, pool, ram, *disk_node, offset, out)
            .map_err(|error| match error {
                gensokyo::fs::ext4_ro::FsError::NoMemory => nomem_error,
                _ => read_error,
            })?;
        if got != out.len() {
            return Err(short_error);
        }
        return Ok(());
    }
    read_file_at(
        filesystem,
        node,
        offset,
        out,
        nomem_error,
        read_error,
        short_error,
    )
}

struct DiskCachedSegmentSource<'a, 'pool, 'storage> {
    filesystem: &'a mut dyn crate::file::FileSystem,
    cache: &'a mut Ext4PageCache<'pool, 'storage>,
    pool: &'pool FramePool<'storage>,
    ram: &'pool IdentityRam,
    disk_node: gensokyo::fs::ext4_file::Node,
    file_len: u64,
    seg_vaddr: u64,
    seg_offset: u64,
    file_low: u64,
    file_high: u64,
    batch_end_page: u32,
    nomem_error: &'static str,
    read_error: &'static str,
    short_error: &'static str,
}

impl<'pool, 'storage> SegmentPageSource<'pool, 'storage, &'static str>
    for DiskCachedSegmentSource<'_, 'pool, 'storage>
{
    fn try_cached(
        &mut self,
        va: usize,
    ) -> Result<Option<Rc<OwnedFrames<'pool, 'storage>>>, &'static str> {
        let address = va as u64;
        if address < self.file_low || address >= self.file_high {
            return Ok(None);
        }
        let high = core::cmp::min(address + PAGE_SIZE, self.file_high);
        let count = (high - address) as usize;
        let offset = self.seg_offset + (address - self.seg_vaddr);
        if offset & (PAGE_SIZE - 1) != 0 {
            return Ok(None);
        }
        // Only share a cached ext4 page directly when its trailing zero bytes
        // match the ELF segment's `[count..PAGE_SIZE]` exactly (never exposing
        // subsequent file bytes past `p_filesz` into `.bss`).
        if count != PAGE_SIZE as usize && offset + count as u64 != self.file_len {
            return Ok(None);
        }
        let Ok(page_idx) = u32::try_from(offset >> 12) else {
            return Ok(None);
        };
        self.cache
            .get_or_load_page(
                self.filesystem,
                self.pool,
                self.ram,
                self.disk_node,
                page_idx,
                self.batch_end_page,
            )
            .map_err(|error| match error {
                gensokyo::fs::ext4_ro::FsError::NoMemory => self.nomem_error,
                _ => self.read_error,
            })
    }

    fn fill_private(&mut self, va: usize, frame: PhysAddr) -> Result<(), &'static str> {
        let address = va as u64;
        let low = core::cmp::max(address, self.file_low);
        let high = core::cmp::min(address + PAGE_SIZE, self.file_high);
        let page_size = PAGE_SIZE as usize;
        if low < high {
            let lead = (low - address) as usize;
            let count = (high - low) as usize;
            let trail_off = lead + count;
            if lead > 0 {
                // SAFETY: freshly allocated owned frame, identity-mapped RAM.
                unsafe { phys::zero_identity(self.ram, frame, lead) };
            }
            let offset = self.seg_offset + (low - self.seg_vaddr);
            // SAFETY: freshly allocated owned frame; `[lead..lead+count]` in bounds.
            unsafe {
                phys::with_identity_slice_mut(
                    self.ram,
                    PhysAddr(frame.0 + lead),
                    count,
                    |dst| -> Result<(), &'static str> {
                        let got = self
                            .cache
                            .read_bytes(
                                self.filesystem,
                                self.pool,
                                self.ram,
                                self.disk_node,
                                offset,
                                dst,
                            )
                            .map_err(|error| match error {
                                gensokyo::fs::ext4_ro::FsError::NoMemory => self.nomem_error,
                                _ => self.read_error,
                            })?;
                        if got != count {
                            return Err(self.short_error);
                        }
                        Ok(())
                    },
                )?;
            }
            if trail_off < page_size {
                // SAFETY: freshly allocated owned frame; trailing BSS bytes in bounds.
                unsafe {
                    phys::zero_identity(
                        self.ram,
                        PhysAddr(frame.0 + trail_off),
                        page_size - trail_off,
                    )
                };
            }
        } else {
            // SAFETY: pure BSS page inside freshly allocated owned frame.
            unsafe { phys::zero_identity(self.ram, frame, page_size) };
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn map_segment_disk_cached<'pool, 'storage>(
    space: &mut UserAddressSpace<'pool, 'storage>,
    pool: &'pool FramePool<'storage>,
    ram: &'pool IdentityRam,
    filesystem: &mut dyn crate::file::FileSystem,
    cache: &mut Ext4PageCache<'pool, 'storage>,
    disk_node: gensokyo::fs::ext4_file::Node,
    file_len: u64,
    segment: &gensokyo::elf::Segment,
    nomem_error: &'static str,
    read_error: &'static str,
    short_error: &'static str,
) -> Result<(), &'static str> {
    let permissions = Permissions {
        read: segment.readable(),
        write: segment.writable(),
        execute: segment.executable(),
        user: true,
        device: false,
    };
    let (first, last) = segment_page_range(segment).ok_or("the segment range overflowed")?;
    if !permissions.write && (permissions.read || permissions.execute) && space.can_map_ro_segment()
    {
        let page_count = ((last - first) / PAGE_SIZE) as usize;
        if let Some(ro_segment) = cache
            .get_or_build_ro_segment(
                filesystem,
                pool,
                ram,
                disk_node,
                segment.vaddr,
                segment.offset,
                segment.filesz,
                page_count,
            )
            .map_err(|error| match error {
                gensokyo::fs::ext4_ro::FsError::NoMemory => nomem_error,
                _ => read_error,
            })?
        {
            return space
                .map_ro_segment(first as usize, permissions, ro_segment)
                .map_err(|_| "the page could not be mapped");
        }
    }
    let file_low = segment.vaddr;
    let file_high = segment.vaddr + segment.filesz;
    let file_end_page = if segment.filesz == 0 {
        first as usize
    } else {
        (file_high.next_multiple_of(PAGE_SIZE) as usize).clamp(first as usize, last as usize)
    };
    let batch_end_page = (segment.offset + segment.filesz)
        .div_ceil(PAGE_SIZE)
        .min(u32::MAX as u64) as u32;
    let mut source = DiskCachedSegmentSource {
        filesystem,
        cache,
        pool,
        ram,
        disk_node,
        file_len,
        seg_vaddr: segment.vaddr,
        seg_offset: segment.offset,
        file_low,
        file_high,
        batch_end_page,
        nomem_error,
        read_error,
        short_error,
    };
    space
        .map_segment_pages_cached(
            first as usize,
            last as usize,
            file_end_page,
            permissions,
            UserPagePolicy::AllowWritableExecutable,
            &mut source,
        )
        .map_err(|err| match err {
            Ok(_) => "the page could not be mapped",
            Err(reason) => reason,
        })
}

/// Map the pages of one loadable segment and copy its file content.
///
/// The permissions come from the segment itself. The file bytes are written
/// through the identity mapping of the freshly allocated frame, so a page that
/// is executable and read only is filled before it is entered.
fn map_segment(
    space: &mut UserAddressSpace<'_, '_>,
    ram: &IdentityRam,
    source: &mut SegmentSource<'_>,
    segment: &gensokyo::elf::Segment,
) -> Result<(), &'static str> {
    let permissions = Permissions {
        read: segment.readable(),
        write: segment.writable(),
        execute: segment.executable(),
        user: true,
        device: false,
    };
    let (first, last) = segment_page_range(segment).ok_or("the segment range overflowed")?;
    let file_low = segment.vaddr;
    let file_high = segment.vaddr + segment.filesz;
    let page_size = PAGE_SIZE as usize;
    space
        .map_segment_pages(
            first as usize,
            last as usize,
            permissions,
            UserPagePolicy::AllowWritableExecutable,
            |address_usize, frame| -> Result<(), &'static str> {
                let address = address_usize as u64;
                let low = core::cmp::max(address, file_low);
                let high = core::cmp::min(address + PAGE_SIZE, file_high);
                if low < high {
                    let lead = (low - address) as usize;
                    let count = (high - low) as usize;
                    let trail_off = lead + count;
                    if lead > 0 {
                        // SAFETY: freshly allocated owned frame, identity-mapped RAM.
                        unsafe { phys::zero_identity(ram, frame, lead) };
                    }
                    let offset = segment.offset + (low - segment.vaddr);
                    let bytes = source.bytes(offset, count)?;
                    // SAFETY: freshly allocated owned frame; `[lead..lead+count]` in bounds.
                    unsafe { phys::copy_to_identity(ram, PhysAddr(frame.0 + lead), bytes) };
                    if trail_off < page_size {
                        // SAFETY: freshly allocated owned frame; trailing BSS bytes in bounds.
                        unsafe {
                            phys::zero_identity(
                                ram,
                                PhysAddr(frame.0 + trail_off),
                                page_size - trail_off,
                            )
                        };
                    }
                } else {
                    // SAFETY: pure BSS page inside freshly allocated owned frame.
                    unsafe { phys::zero_identity(ram, frame, page_size) };
                }
                Ok(())
            },
        )
        .map_err(|err| match err {
            Ok(_) => "the page could not be mapped",
            Err(reason) => reason,
        })?;
    Ok(())
}

/// Build a 64KiB owned stack with argv[0], optional library path and bounded auxv.
/// The initial SP is 16-byte aligned; PHDR/ENTRY refer to the main image while
/// BASE names the interpreter relocation adjustment. All bytes are copied
/// through validated owned user pages, including across physical page edges.
fn build_stack(
    space: &mut UserAddressSpace<'_, '_>,
    options: &RunOptions<'_>,
    program: &Program,
    interpreter_base: u64,
    exec: Option<&gensokyo::exec::Input>,
) -> Result<usize, &'static str> {
    let stack_low = USER_VA_END - USER_STACK_BYTES as usize;
    for address in (stack_low..USER_VA_END).step_by(PAGE_SIZE as usize) {
        space
            .map_user_page(address, Permissions::RW)
            .map_err(|_| "stack page not mapped")?;
    }
    // Root credentials and USER_HZ=100 are bootstrap policy. HWCAP/vector
    // properties are omitted rather than advertising unsaved hardware state.
    // Random data comes only from the seeded private boot stream, never an
    // address/time/fixed-value fallback or a copy of the firmware key itself.
    let random = crate::entropy::startup_bytes();
    if random.is_none() && program.interpreter.is_some() {
        return Err("no startup entropy for interpreter");
    }
    let mut auxiliary: Vec<(u64, u64)> = Vec::new();
    auxiliary
        .try_reserve_exact(16)
        .map_err(|_| "no auxiliary vector memory")?;
    if let Some(phdr) = program.phdr {
        auxiliary.extend_from_slice(&[
            (3, phdr),
            (4, u64::from(program.phent)),
            (5, u64::from(program.phnum)),
        ]);
    }
    auxiliary.extend_from_slice(&[
        (6, PAGE_SIZE),
        (7, interpreter_base),
        (8, 0),
        (9, program.entry),
        (11, 0),
        (12, 0),
        (13, 0),
        (14, 0),
        (17, gensokyo::task::accounting::USER_HZ),
        (23, 0),
    ]);
    // Reserve the AT_EXECFN pair before layout computation, then fill its
    // actual copied string pointer. AT_NULL is always emitted last.
    if random.is_some() {
        auxiliary.push((25, 0));
    }
    auxiliary.push((31, 0));
    if let Some(input) = exec {
        return build_args_stack(
            space,
            &input.path,
            input.argv.iter().map(Vec::as_slice),
            input.env.iter().map(Vec::as_slice),
            auxiliary,
            random,
        );
    }
    let program_name = options.program_name;
    #[cfg(feature = "disk-suite")]
    let has_ltp_env = options.ltp_root.is_some();
    #[cfg(not(feature = "disk-suite"))]
    let has_ltp_env = false;
    if options.command.is_some() || options.library_env.is_some() || has_ltp_env {
        let mut envs: Vec<Vec<u8>> = Vec::new();
        if let Some(lib) = options.library_env {
            envs.push(lib.to_vec());
        }
        // Single-core glibc runtime tuning for command-driven glibc suites
        // (keeps LTP malloc-default tests on `options.ltp_root` untouched).
        // Standard GNU glibc `GLIBC_TUNABLES`: single arena avoids multi-core
        // arena lock/mmap churn; larger tcache and bounded 128 MiB pthread
        // stack cache fit comfortably within `USER_VA_END` (1 GiB).
        #[cfg(feature = "disk-suite")]
        if options.command.is_some() && options.directory == b"/glibc" {
            envs.push(
                b"GLIBC_TUNABLES=glibc.malloc.arena_max=1:glibc.malloc.tcache_count=4096:\
                  glibc.malloc.mxfast=0:\
                  glibc.pthread.stack_cache_size=134217728"
                    .to_vec(),
            );
        }
        #[cfg(feature = "disk-suite")]
        if let Some(root) = options.ltp_root {
            let prefix = if root == b"/" { b"" } else { root };
            let mut ltp_root_env = Vec::with_capacity(12 + prefix.len());
            ltp_root_env.extend_from_slice(b"LTPROOT=");
            ltp_root_env.extend_from_slice(prefix);
            ltp_root_env.extend_from_slice(b"/ltp");
            envs.push(ltp_root_env);

            let mut path_env = Vec::with_capacity(48 + prefix.len() * 2);
            path_env.extend_from_slice(b"PATH=");
            path_env.extend_from_slice(prefix);
            path_env.extend_from_slice(b"/ltp/testcases/bin:");
            if !prefix.is_empty() {
                path_env.extend_from_slice(prefix);
                path_env.push(b':');
            }
            path_env.extend_from_slice(b"/bin:/usr/bin");
            envs.push(path_env);
            envs.push(b"KCONFIG_PATH=/etc/kconfig".to_vec());
            envs.push(b"LTP_DEV=/dev/loop0".to_vec());
        }
        return build_args_stack(
            space,
            program_name,
            core::iter::once(program_name).chain(
                options
                    .command
                    .into_iter()
                    .flat_map(|command| command.arguments()),
            ),
            envs.iter().map(Vec::as_slice),
            auxiliary,
            random,
        );
    }
    let layout = startup_layout_aux_data(
        stack_low,
        USER_STACK_BYTES as usize,
        program_name.len(),
        auxiliary.len(),
        if random.is_some() { 16 } else { 0 },
    )
    .ok_or("startup block does not fit")?;
    auxiliary.last_mut().expect("execfn pair").1 = layout.name as u64;
    if let Some(bytes) = random {
        let address = layout
            .name
            .checked_sub(16)
            .ok_or("random buffer underflow")?;
        auxiliary
            .iter_mut()
            .find(|(key, _)| *key == 25)
            .expect("random pair")
            .1 = address as u64;
        space
            .copy_to_user(address, &bytes)
            .map_err(|_| "random bytes copy failed")?;
    }
    space
        .copy_to_user(layout.name, program_name)
        .map_err(|_| "program name copy failed")?;
    space
        .copy_to_user(layout.terminator(), &[0])
        .map_err(|_| "program name terminator failed")?;
    let mut words = Vec::new();
    words
        .try_reserve_exact((4 + 2 * (auxiliary.len() + 1)) * 8)
        .map_err(|_| "no startup vector memory")?;
    for value in [1u64, layout.name as u64, 0, 0] {
        words.extend_from_slice(&value.to_le_bytes());
    }
    for (key, value) in auxiliary {
        words.extend_from_slice(&key.to_le_bytes());
        words.extend_from_slice(&value.to_le_bytes());
    }
    words.extend_from_slice(&[0u8; 16]);
    space
        .copy_to_user(layout.block, &words)
        .map_err(|_| "startup block copy failed")?;
    // The block is read back through the user pages, so the check covers what
    // the program will really see. A wrong block must stop the load.
    verify_startup_block(space, program_name, &layout)?;
    let mut readback = Vec::new();
    readback
        .try_reserve_exact(words.len())
        .map_err(|_| "no startup readback memory")?;
    readback.resize(words.len(), 0);
    space
        .copy_from_user(layout.block, &mut readback)
        .map_err(|_| "auxiliary vector readback failed")?;
    if readback != words {
        return Err("startup vector verification failed");
    }
    Ok(layout.stack_pointer())
}

/// Check the startup block that was written into the user stack.
///
/// The block is read back from the user pages: the argument count, the
/// program name pointer, the ends of the argument and the environment vector,
/// and the program name with its terminator.
fn verify_startup_block(
    space: &UserAddressSpace<'_, '_>,
    program_name: &[u8],
    layout: &StartupLayout,
) -> Result<(), &'static str> {
    let mut words = [0u8; 4 * 8];
    space
        .copy_from_user(layout.block, &mut words)
        .map_err(|_| "the argument block cannot be read back")?;
    let word = |index: usize| {
        let start = index * 8;
        u64::from_le_bytes([
            words[start],
            words[start + 1],
            words[start + 2],
            words[start + 3],
            words[start + 4],
            words[start + 5],
            words[start + 6],
            words[start + 7],
        ])
    };
    if word(0) != 1 {
        return Err("the argument count is not one");
    }
    let pointer = word(1);
    if pointer != layout.name as u64 {
        return Err("the program name pointer does not name the program name");
    }
    if !(USER_VA_START..USER_VA_END).contains(&(pointer as usize)) {
        return Err("the program name pointer is outside the user window");
    }
    if word(2) != 0 || word(3) != 0 {
        return Err("the argument or the environment vector is not terminated");
    }
    let mut name = Vec::new();
    name.try_reserve_exact(program_name.len() + 1)
        .map_err(|_| "no name verification memory")?;
    name.resize(program_name.len() + 1, 0);
    space
        .copy_from_user(layout.name, &mut name)
        .map_err(|_| "the program name cannot be read back")?;
    if &name[..program_name.len()] != program_name {
        return Err("the program name does not match");
    }
    if name[program_name.len()] != 0 {
        return Err("the program name is not terminated");
    }
    if layout.stack_pointer() % 16 != 0 {
        return Err("the stack pointer is not aligned");
    }
    Ok(())
}

/// Private inactive space, mapped zeroed 64KiB stack. All addresses below are
/// checked before copy; owned Input has no user aliases to the old mm.
fn build_args_stack<'a>(
    space: &mut UserAddressSpace<'_, '_>,
    path: &[u8],
    argv: impl Iterator<Item = &'a [u8]> + Clone,
    env: impl ExactSizeIterator<Item = &'a [u8]>,
    mut aux: Vec<(u64, u64)>,
    random: Option<[u8; 16]>,
) -> Result<usize, &'static str> {
    let low = USER_VA_END - USER_STACK_BYTES as usize;
    let mut cursor = USER_VA_END;
    let mut push = |bytes: &[u8], nul: bool| -> Result<usize, &'static str> {
        cursor = cursor
            .checked_sub(bytes.len() + usize::from(nul))
            .filter(|&a| a >= low)
            .ok_or("exec stack too large")?;
        space
            .copy_to_user(cursor, bytes)
            .map_err(|_| "exec stack copy failed")?;
        if nul {
            space
                .copy_to_user(cursor + bytes.len(), &[0])
                .map_err(|_| "exec string NUL failed")?;
        }
        Ok(cursor)
    };
    let execfn = push(path, true)?;
    aux.last_mut().expect("execfn").1 = execfn as u64;
    if let Some(random) = random {
        let a = push(&random, false)?;
        aux.iter_mut()
            .find(|(k, _)| *k == 25)
            .expect("random aux")
            .1 = a as u64;
    }
    let argc = argv.clone().count();
    let envc = env.len();
    let mut pointers = Vec::new();
    pointers
        .try_reserve_exact(argc + envc)
        .map_err(|_| "no exec vector memory")?;
    for s in argv.chain(env) {
        pointers.push(push(s, true)? as u64);
    }
    let word_count = 1 + argc + 1 + envc + 1 + 2 * (aux.len() + 1);
    let block = cursor
        .checked_sub(word_count * 8)
        .map(|a| a & !15)
        .filter(|&a| a >= low)
        .ok_or("exec stack too large")?;
    let mut words = Vec::new();
    words
        .try_reserve_exact(word_count * 8)
        .map_err(|_| "no exec vector memory")?;
    let mut word = |v: u64| words.extend_from_slice(&v.to_le_bytes());
    word(argc as u64);
    for &p in &pointers[..argc] {
        word(p);
    }
    word(0);
    for &p in &pointers[argc..] {
        word(p);
    }
    word(0);
    for (k, v) in aux {
        word(k);
        word(v);
    }
    word(0);
    word(0);
    space
        .copy_to_user(block, &words)
        .map_err(|_| "exec vectors copy failed")?;
    Ok(block)
}
