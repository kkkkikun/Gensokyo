//! Sequential boot execution on one read-only volume.
//!
//! Discovery is bounded and content based; the loader owns a fresh address
//! space and identity for each attempt. This is not a shell, test oracle or
//! scheduler. A program that never traps can be terminated by the architecture's
//! single-owner watchdog timer in a timed run. Kernel mode stays
//! non-interruptible; polling syscalls must cooperate. The host still bounds the
//! entire boot.

use core::fmt;

use gensokyo::boot::BootInfo;
use gensokyo::boot_programs;
use gensokyo::fs::ext4_file::ReadOnlyVolume;
use gensokyo::mm::owned::FramePool;
use gensokyo::mm::phys::IdentityRam;
use gensokyo::task::TaskTable;

use crate::block_device::SectorDevice;
use crate::disk_elf;
use crate::paging::KernelPaging;
use crate::user::UserEnd;
use crate::user_elf::{LoadOutcome, RunOptions};

// Directory bytes must not inject lines or control sequences into diagnostics.
struct Path<'a>(&'a [u8]);
impl fmt::Display for Path<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for &byte in self.0 {
            if (0x20..=0x7e).contains(&byte) && byte != b'\\' {
                write!(f, "{}", byte as char)?;
            } else {
                write!(f, "\\x{byte:02x}")?;
            }
        }
        Ok(())
    }
}

#[cfg(not(feature = "contest"))]
pub fn run(
    pool: &'static FramePool<'static>,
    ram: &IdentityRam,
    kernel: &mut KernelPaging<'_, '_>,
    boot: &BootInfo,
) {
    let mut volume = match disk_elf::open_volume(kernel, boot) {
        Ok(volume) => volume,
        Err(reason) => {
            crate::println!("Gensokyo: disk suite unavailable: {reason}");
            return;
        }
    };
    let discovery = match boot_programs::discover(&mut volume) {
        Ok(discovery) => discovery,
        Err(error) => {
            crate::println!("Gensokyo: disk suite discovery failed: {error}");
            return;
        }
    };
    crate::println!("Gensokyo: disk suite discovery: directories={} entries={} programs={} non-elf={} refused={} limited={}",
        discovery.directories, discovery.entries, discovery.programs.len(), discovery.non_elf, discovery.refused, discovery.limited);
    if let Some((path, error)) = &discovery.first_error {
        crate::println!(
            "Gensokyo: disk suite first refusal: {}: {}",
            Path(path),
            error
        );
    }
    let mut tasks = TaskTable::new();
    let budget = gensokyo::time::Timespec::new(5, 0).expect("fixed valid budget");
    if run_batch(
        pool,
        ram,
        kernel,
        &mut volume,
        discovery.programs.iter().map(alloc::vec::Vec::as_slice),
        &mut tasks,
        BatchPolicy {
            budget,
            bindings: &[],
            additions: None,
            ltp_root: None,
            library_env: None,
            command: None,
        },
    )
    .is_none()
    {
        crate::arch::shutdown(true);
    }
}

/// Read the whole boot plan before claiming the block device. Missing/unsupported
/// groups do not get fabricated START/END records. Every emitted group uses
/// the same generic loader and reports actual attempts, not oracle results.
#[cfg(feature = "contest")]
#[inline(never)]
pub fn run_plan(
    pool: &'static FramePool<'static>,
    ram: &IdentityRam,
    kernel: &mut KernelPaging<'_, '_>,
    boot: &BootInfo,
) {
    #[cfg(target_arch = "riscv64")]
    let plan_bytes = include_bytes!("../../config/boot-plan.conf");
    #[cfg(target_arch = "loongarch64")]
    let plan_bytes = include_bytes!("../../config/boot-plan-la.conf");
    let plan = match gensokyo::boot_plan::parse(plan_bytes) {
        Ok(plan) => plan,
        Err(error) => {
            crate::println!(
                "Gensokyo: invalid boot plan: line={} {}",
                error.line,
                error.reason
            );
            crate::arch::shutdown(true);
        }
    };
    let mut volume = match disk_elf::open_volume(kernel, boot) {
        Ok(volume) => volume,
        Err(reason) => {
            crate::println!("Gensokyo: boot plan unavailable: {reason}");
            return;
        }
    };
    let mut tasks = TaskTable::new();
    let mut groups_run = 0;
    // Per-family checks include filesystem-owned frames. After the namespace
    // is dropped there must be no residual frame or heap charge at all.
    let namespace_before = crate::heap::stats();
    let namespace_frames_before = pool.free_frames();
    let mut additions = if cfg!(all(
        feature = "writable-root",
        not(feature = "writable-tmp")
    )) {
        crate::println!("Gensokyo: root namespace active: additive RAM, lower files readonly");
        match gensokyo::fs::overlay::RootState::new(gensokyo::mm::shared::PageSource::Frames(
            pool, *ram,
        )) {
            Ok(mut state) => {
                if let Ok(mut ns) =
                    gensokyo::fs::namespace::ReadOnlyNamespace::new(&mut volume, plan.bindings())
                {
                    use gensokyo::fs::vfs::FileSystem as _;
                    let mut overlay = gensokyo::fs::overlay::RootOverlay::new(&mut ns, &mut state);
                    // Provision writable locations and standard account tables
                    // in the same boot-owned overlay when absent on lower ext4.
                    let directories: [(&[u8], u32); 4] = [
                        (b"/tmp", 0o1777),
                        (b"/dev", 0o755),
                        (b"/dev/shm", 0o1777),
                        (b"/etc", 0o755),
                    ];
                    for (path, mode) in directories {
                        if matches!(
                            overlay.lookup(path),
                            Err(gensokyo::fs::ext4_ro::FsError::NotFound)
                        ) {
                            let _ =
                                overlay.create(path, gensokyo::fs::ramfs::Kind::Directory, mode);
                        }
                    }
                    let etc_files: [(&[u8], &[u8]); 3] = [
                        (
                            b"/etc/passwd",
                            b"root:x:0:0:root:/root:/bin/sh\ndaemon:x:1:1:daemon:/usr/sbin:/usr/sbin/nologin\nbin:x:2:2:bin:/bin:/usr/sbin/nologin\nnobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\n",
                        ),
                        (
                            b"/etc/group",
                            b"root:x:0:\ndaemon:x:1:\nbin:x:2:\nsys:x:3:\nadm:x:4:\ntty:x:5:\ndisk:x:6:\nwheel:x:10:\nstaff:x:50:\nusers:x:100:\nnogroup:x:65534:\nnobody:x:65534:\n",
                        ),
                        (
                            b"/etc/kconfig",
                            b"# Gensokyo kernel config\nCONFIG_POSIX_TIMERS=y\nCONFIG_EVENTFD=y\nCONFIG_EPOLL=y\nCONFIG_SIGNALFD=y\nCONFIG_TIMERFD=y\nCONFIG_SHMEM=y\nCONFIG_TMPFS=y\nCONFIG_INOTIFY_USER=y\nCONFIG_SYSVIPC=y\nCONFIG_POSIX_MQUEUE=y\nCONFIG_FUTEX=y\nCONFIG_FUTEX_PI=y\nCONFIG_MMU=y\nCONFIG_MULTIUSER=y\nCONFIG_UNIX=y\nCONFIG_INET=y\nCONFIG_PROC_FS=y\nCONFIG_ADVISE_SYSCALLS=y\nCONFIG_MEMFD_CREATE=y\nCONFIG_FHANDLE=y\nCONFIG_NAMESPACES=y\nCONFIG_UTS_NS=y\nCONFIG_IPC_NS=y\nCONFIG_PID_NS=y\nCONFIG_USER_NS=y\nCONFIG_NET_NS=y\nCONFIG_RT_MUTEXES=y\nCONFIG_PREEMPT=y\nCONFIG_64BIT=y\n# CONFIG_SECCOMP is not set\n# CONFIG_HUGETLBFS is not set\n# CONFIG_SWAP is not set\nCONFIG_KEYS=y\nCONFIG_AIO=y\n# CONFIG_BPF_SYSCALL is not set\nCONFIG_FANOTIFY=y\n",
                        ),
                    ];
                    for (path, content) in etc_files {
                        if matches!(
                            overlay.lookup(path),
                            Err(gensokyo::fs::ext4_ro::FsError::NotFound)
                        ) {
                            if let Ok(node) =
                                overlay.create(path, gensokyo::fs::ramfs::Kind::File, 0o644)
                            {
                                let _ = overlay.write_at(&node, 0, content);
                            }
                        }
                    }
                    #[cfg(target_arch = "loongarch64")]
                    {
                        let shim_path = b"/etc/la-sched-compat.so";
                        if matches!(
                            overlay.lookup(shim_path),
                            Err(gensokyo::fs::ext4_ro::FsError::NotFound)
                        ) {
                            let elf = gensokyo::la_sched_compat::build_elf();
                            if let Ok(node) =
                                overlay.create(shim_path, gensokyo::fs::ramfs::Kind::File, 0o755)
                            {
                                let _ = overlay.write_at(&node, 0, &elf);
                            }
                        }
                    }
                }
                Some(state)
            }
            Err(_) => {
                crate::println!("Gensokyo: root namespace allocation failed");
                return;
            }
        }
    } else {
        None
    };
    let persistent = additions.is_some();
    for group in plan.groups() {
        let bindings = plan.bindings_for(&group);
        let budget = gensokyo::time::Timespec::new(i64::from(group.budget_seconds), 0)
            .expect("validated boot budget");
        if let Some(command) = group.command {
            if matches!(
                volume.lookup(command.executable),
                Err(gensokyo::fs::ext4_ro::FsError::NotFound)
            ) {
                crate::println!(
                    "Gensokyo: boot group not run: {}: command unavailable",
                    group.label
                );
                continue;
            }
            // The command owns any userspace test protocol markers.
            crate::println!("Gensokyo: boot command: {}", group.label);
            crate::perf_prof::reset();
            if run_batch(
                pool,
                ram,
                kernel,
                &mut volume,
                core::iter::once(command.executable),
                &mut tasks,
                BatchPolicy {
                    budget,
                    bindings: bindings.as_slice(),
                    additions: additions.as_mut(),
                    ltp_root: None,
                    library_env: None,
                    command: Some((group.directory, command)),
                },
            )
            .is_none()
            {
                crate::arch::shutdown(true);
            }
            crate::perf_prof::dump(group.label);
            groups_run += 1;
            continue;
        }
        let (selection, ltp_root) = match group.selected() {
            Some(names) => (
                boot_programs::discover_ltp(&mut volume, group.directory, names),
                Some(group.directory),
            ),
            None => (
                boot_programs::discover_directory(&mut volume, group.directory),
                None,
            ),
        };
        let discovery = match selection {
            Ok(discovery) => discovery,
            Err(error) => {
                crate::println!("Gensokyo: boot group not run: {}: {}", group.label, error);
                continue;
            }
        };
        crate::println!("Gensokyo: boot group selection: {} programs={} non-elf={} refused={} subdirectories={} limited={}",
            group.label, discovery.programs.len(), discovery.non_elf, discovery.refused, discovery.skipped_directories, discovery.limited);
        if let Some((path, error)) = &discovery.first_error {
            crate::println!(
                "Gensokyo: boot group first refusal: {}: {}: {}",
                group.label,
                Path(path),
                error
            );
        }
        if discovery.programs.is_empty() {
            crate::println!(
                "Gensokyo: boot group not run: {}: no ELF candidates",
                group.label
            );
            continue;
        }
        crate::console::protocol(format_args!(
            "#### OS COMP TEST GROUP START {} ####\n",
            group.label
        ));
        if run_batch(
            pool,
            ram,
            kernel,
            &mut volume,
            discovery.programs.iter().map(alloc::vec::Vec::as_slice),
            &mut tasks,
            BatchPolicy {
                budget,
                bindings: bindings.as_slice(),
                additions: additions.as_mut(),
                ltp_root,
                library_env: group.library_env,
                command: None,
            },
        )
        .is_none()
        {
            crate::println!(
                "Gensokyo: boot plan stopped after resource failure: {}",
                group.label
            );
            crate::arch::shutdown(true);
        }
        crate::console::protocol(format_args!(
            "#### OS COMP TEST GROUP END {} ####\n",
            group.label
        ));
        groups_run += 1;
    }
    drop(additions);
    if persistent {
        let namespace_after = crate::heap::stats();
        let balanced = namespace_before == namespace_after;
        crate::println!(
            "Gensokyo: root namespace released: heap={:?}->{:?} balanced={}",
            namespace_before,
            namespace_after,
            balanced
        );
        let namespace_frames_after = pool.free_frames();
        let frames_balanced = namespace_frames_after == namespace_frames_before;
        crate::println!("Gensokyo: root namespace frames released: free={namespace_frames_before}->{namespace_frames_after} balanced={frames_balanced}");
        if !balanced || !frames_balanced {
            crate::arch::shutdown(true);
        }
    }
    crate::println!("Gensokyo: boot plan finished: groups-run={groups_run}");
}

// The only execution loop, shared by discovery probes and configured groups.
// A live task table remains owned by the bootstrap across group boundaries.
struct BatchPolicy<'a> {
    budget: gensokyo::time::Timespec,
    bindings: &'a [gensokyo::fs::namespace::Binding<'a>],
    additions: Option<&'a mut gensokyo::fs::overlay::RootState>,
    ltp_root: Option<&'a [u8]>,
    library_env: Option<&'a [u8]>,
    command: Option<(&'a [u8], gensokyo::boot_plan::Command<'a>)>,
}

#[inline(never)]
fn run_batch<'a>(
    pool: &'static FramePool<'static>,
    ram: &IdentityRam,
    kernel: &KernelPaging<'_, '_>,
    volume: &mut ReadOnlyVolume<SectorDevice>,
    paths: impl IntoIterator<Item = &'a [u8]>,
    tasks: &mut TaskTable,
    mut policy: BatchPolicy<'_>,
) -> Option<()> {
    let mut exited = 0;
    let mut failed = 0;
    let mut rejected = 0;
    let mut timed_out = 0;
    for path in paths {
        let free_before = pool.free_frames();
        let retained_before = policy
            .additions
            .as_deref()
            .map_or(0, |state| state.retained_frames());
        let heap_before = crate::heap::stats();
        crate::println!("Gensokyo: disk suite begin: {}", Path(path));
        // No mutable space or trap-frame borrow survives the shared loader.
        // Its return has already restored the kernel root and flushed TLBs.
        let mut options = RunOptions::named(path);
        let parent = path
            .iter()
            .rposition(|&byte| byte == b'/')
            .expect("absolute discovered path");
        options.directory = policy.ltp_root.unwrap_or(&path[..parent.max(1)]);
        let name = &path[parent + 1..];
        if let Some(root) = policy.ltp_root {
            // The release runs the script from the flavor root with relative
            // argv[0]. Keep the actual ELF path absolute for disk lookup.
            options.program_name = &path[if root == b"/" { 1 } else { root.len() + 1 }..];
            options.ltp_root = Some(root);
            crate::console::protocol(format_args!("RUN LTP CASE {}\n", Path(name)));
        }
        if let Some((directory, command)) = policy.command {
            options.directory = directory;
            options.command = Some(command);
        }
        options.budget = Some(policy.budget);
        options.bindings = policy.bindings;
        options.library_env = policy.library_env;
        let file_policy = disk_elf::FilePolicy {
            options,
            additions: policy.additions.as_deref_mut(),
        };
        let outcome = disk_elf::run_path(pool, ram, kernel, volume, path, file_policy, tasks);
        if policy.ltp_root.is_some() {
            // The release script uses this label for all exits, including 0.
            let code = match &outcome {
                LoadOutcome::Ran(UserEnd::TimedOut { .. }) => 124,
                LoadOutcome::Ran(UserEnd::Exited(code)) => *code & 0xff,
                LoadOutcome::Ran(end) => 128 + (crate::process::wait_status(*end) & 0x7f),
                LoadOutcome::Rejected(_) => 126,
                #[cfg(feature = "user-elf")]
                LoadOutcome::NoInitrd => unreachable!(),
            };
            crate::console::protocol(format_args!("FAIL LTP CASE {} : {}\n", Path(name), code));
        }
        match outcome {
            LoadOutcome::Ran(UserEnd::TimedOut { deadline, observed }) => {
                timed_out += 1;
                crate::println!(
                    "Gensokyo: disk suite result: {}: timed-out deadline={} observed={}",
                    Path(path),
                    deadline,
                    observed
                );
            }
            LoadOutcome::Ran(UserEnd::Exited(0)) => {
                exited += 1;
                crate::println!("Gensokyo: disk suite result: {}: exited=0", Path(path));
            }
            LoadOutcome::Ran(result) => {
                failed += 1;
                crate::println!("Gensokyo: disk suite result: {}: {:?}", Path(path), result);
            }
            LoadOutcome::Rejected(reason) => {
                rejected += 1;
                crate::println!(
                    "Gensokyo: disk suite result: {}: rejected={}",
                    Path(path),
                    reason
                );
            }
            #[cfg(feature = "user-elf")]
            LoadOutcome::NoInitrd => unreachable!(),
        }
        let heap_after = crate::heap::stats();
        let free_after = pool.free_frames();
        let retained_after = policy
            .additions
            .as_deref()
            .map_or(0, |state| state.retained_frames());
        // The established `frames=` field checks the balance of allocatable
        // plus filesystem-owned frames. Log each raw component for audit.
        let frames_before = free_before + retained_before;
        let frames_after = free_after + retained_after;
        crate::println!("Gensokyo: disk suite frames: {}: free={free_before}->{free_after} ramfs={retained_before}->{retained_after}", Path(path));
        crate::println!(
            "Gensokyo: disk suite accounting: {}: frames={}->{} live={} heap={:?}->{:?}",
            Path(path),
            frames_before,
            frames_after,
            tasks.live_count(),
            heap_before,
            heap_after
        );
        if let Some(state) = &policy.additions {
            let (usage, shadows) = state.usage();
            crate::println!("Gensokyo: namespace retained: nodes={} file-capacity={} shadows={} heap-audit=namespace-lifetime", usage.nodes, usage.data_capacity, shadows);
        }
        if frames_before != frames_after
            || tasks.live_count() != 0
            || (policy.additions.is_none() && heap_before != heap_after)
        {
            crate::println!("Gensokyo: disk suite stopped: resource accounting changed");
            return None;
        }
    }
    // Exited(0) counts real exits, not upstream assertion or scoring results.
    crate::println!(
        "Gensokyo: disk suite finished: exited-zero={exited} failed={failed} timed-out={timed_out} rejected={rejected}"
    );
    Some(())
}
