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
    pool: &FramePool<'_>,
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
        &discovery,
        &mut tasks,
        BatchPolicy {
            budget,
            bindings: &[],
            additions: None,
            ltp_root: None,
            library_env: None,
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
pub fn run_plan(
    pool: &FramePool<'_>,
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
    // Retained filesystem data may grow between families. Check pages/tasks
    // each time, but audit the entire heap at the namespace lifetime boundary.
    // This does not relabel every per-program heap delta as filesystem memory.
    let namespace_before = crate::heap::stats();
    let mut additions = if cfg!(all(
        feature = "writable-root",
        not(feature = "writable-tmp")
    )) {
        crate::println!("Gensokyo: root namespace active: additive RAM, lower files readonly");
        match gensokyo::fs::overlay::RootState::new() {
            Ok(mut state) => {
                if let Ok(mut ns) =
                    gensokyo::fs::namespace::ReadOnlyNamespace::new(&mut volume, plan.bindings())
                {
                    use gensokyo::fs::vfs::FileSystem as _;
                    let mut overlay = gensokyo::fs::overlay::RootOverlay::new(&mut ns, &mut state);
                    if matches!(
                        overlay.lookup(b"/tmp"),
                        Err(gensokyo::fs::ext4_ro::FsError::NotFound)
                    ) {
                        let _ =
                            overlay.create(b"/tmp", gensokyo::fs::ramfs::Kind::Directory, 0o1777);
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
        let budget = gensokyo::time::Timespec::new(i64::from(group.budget_seconds), 0)
            .expect("validated boot budget");
        crate::println!("#### OS COMP TEST GROUP START {} ####", group.label);
        if run_batch(
            pool,
            ram,
            kernel,
            &mut volume,
            &discovery,
            &mut tasks,
            BatchPolicy {
                budget,
                bindings: plan.bindings(),
                additions: additions.as_mut(),
                ltp_root,
                library_env: group.library_env,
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
        crate::println!("#### OS COMP TEST GROUP END {} ####", group.label);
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
        if !balanced {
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
}

fn run_batch(
    pool: &FramePool<'_>,
    ram: &IdentityRam,
    kernel: &KernelPaging<'_, '_>,
    volume: &mut ReadOnlyVolume<SectorDevice>,
    discovery: &boot_programs::Discovery,
    tasks: &mut TaskTable,
    mut policy: BatchPolicy<'_>,
) -> Option<()> {
    let mut exited = 0;
    let mut failed = 0;
    let mut rejected = 0;
    let mut timed_out = 0;
    for path in &discovery.programs {
        let frames_before = pool.free_frames();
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
            crate::println!("RUN LTP CASE {}", Path(name));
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
            crate::println!("FAIL LTP CASE {} : {}", Path(name), code);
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
        let frames_after = pool.free_frames();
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
