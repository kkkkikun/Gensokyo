//! Self-written user-mode probes.
//!
//! These are project probes, not official competition tests: they exercise the
//! restricted user-mode mechanism with a hand-written program. They cover the
//! write and exit system calls, register and stack preservation across a
//! system call, descriptor and pointer validation, protection of kernel and
//! read-only pages, and the reclamation of user frames and page tables.
//!
//! The scenarios run repeatedly inside one QEMU instance. Repeating them
//! shows that the mechanism does not leak frames or page tables over time and
//! that the result of every scenario is stable across rounds. Two directed
//! checks are counted separately, because they cover invariants that the
//! scenarios do not: the initial general purpose registers and the behaviour
//! of a user program that breaks its own stack pointer.

use core::arch::global_asm;
use core::fmt::Write;

use gensokyo::mm::owned::FramePool;
use gensokyo::mm::paging::{PageTables, Permissions, TableStore, PAGE_SIZE};
use gensokyo::mm::phys::IdentityRam;
use gensokyo::mm::user::{UserAddressSpace, USER_VA_END};
use gensokyo::mm::PhysAddr;

use crate::user::UserEnd;

/// First user page; also the link address of the official basic programs.
const USER_CODE_BASE: usize = 0x1000;
/// Second user page, used for program data.
const USER_DATA_BASE: usize = 0x2000;
/// Page mapped without execute permission for the instruction fault probe.
const USER_NOEXEC_BASE: usize = 0x4000;
/// Page mapped read-only for the store protection probe.
const USER_READONLY_BASE: usize = 0x5000;
/// First address of the heap of the probe program.
///
/// The probe program and its data live in the first two user pages, so the
/// heap starts behind them.
const USER_HEAP_BASE: usize = 0x3000;
/// Top of the user stack; the stack page is the last page of the user window.
const USER_STACK_TOP: usize = USER_VA_END;

/// Message written to file descriptor 1.
const MESSAGE_ONE: &[u8] = b"user-probe-write-stdout\n";
/// Message written to file descriptor 2.
const MESSAGE_TWO: &[u8] = b"user-probe-write-stderr\n";

const MESSAGE_ONE_LEN: usize = MESSAGE_ONE.len();
const MESSAGE_TWO_LEN: usize = MESSAGE_TWO.len();

/// The first byte of the `sysname` field that `uname` writes.
///
/// The kernel names itself "Gensokyo", so the first byte of the structure is
/// the letter "G".
const UTSNAME_FIRST_BYTE: u8 = b'G';
/// The offset of the terminator behind the name of the kernel.
///
/// "Gensokyo" is eight bytes long, so the terminator of the first field of the
/// structure stands behind it.
const UTSNAME_TERMINATOR_OFFSET: usize = 8;

#[cfg(target_arch = "riscv64")]
global_asm!(
    include_str!("arch/riscv64/user_probe.S"),
    data_base = const USER_DATA_BASE,
    message_one_len = const MESSAGE_ONE_LEN,
    message_two_len = const MESSAGE_TWO_LEN,
    stack_top = const USER_STACK_TOP,
    noexec_page = const USER_NOEXEC_BASE,
    readonly_page = const USER_READONLY_BASE,
    utsname_first_byte = const UTSNAME_FIRST_BYTE,
    utsname_terminator_offset = const UTSNAME_TERMINATOR_OFFSET,
);

#[cfg(target_arch = "loongarch64")]
global_asm!(
    include_str!("arch/loongarch64/user_probe.S"),
    data_base = const USER_DATA_BASE,
    message_one_len = const MESSAGE_ONE_LEN,
    message_two_len = const MESSAGE_TWO_LEN,
    stack_top = const USER_STACK_TOP,
    noexec_page = const USER_NOEXEC_BASE,
    readonly_page = const USER_READONLY_BASE,
    utsname_first_byte = const UTSNAME_FIRST_BYTE,
    utsname_terminator_offset = const UTSNAME_TERMINATOR_OFFSET,
);

unsafe extern "C" {
    #[cfg(target_arch = "riscv64")]
    static riscv64_user_probe_entry: u8;
    #[cfg(target_arch = "riscv64")]
    static riscv64_user_probe_end: u8;
    #[cfg(target_arch = "loongarch64")]
    static loongarch64_user_probe_entry: u8;
    #[cfg(target_arch = "loongarch64")]
    static loongarch64_user_probe_end: u8;
}

/// What a probe scenario must produce.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The program must exit with this code.
    Exit(i32),
    /// The program must fault with this exception cause.
    Fault(usize),
}

/// One probe scenario.
struct Scenario {
    /// Name used in the report.
    name: &'static str,
    /// Scenario number handed to the program in its first argument.
    id: usize,
    /// Extra page with special permissions, if the scenario needs one.
    extra_page: Option<(usize, Permissions)>,
    /// The number of frames that the space may still take.
    ///
    /// This is a controlled injection: the budget makes the failure of an
    /// allocation reachable without taking the memory of the machine.
    frame_budget: Option<usize>,
    /// The required outcome.
    expected: Expected,
}

#[cfg(target_arch = "riscv64")]
const SCENARIO_THREE_NAME: &str = "noexec-page";
#[cfg(target_arch = "riscv64")]
const SCENARIO_THREE_EXTRA_PAGE: Option<(usize, Permissions)> =
    Some((USER_NOEXEC_BASE, Permissions::RW));
#[cfg(target_arch = "riscv64")]
const CAUSE_INSTRUCTION_FAULT: usize = 12;
#[cfg(target_arch = "riscv64")]
const CAUSE_LOAD_FAULT: usize = 13;
#[cfg(target_arch = "riscv64")]
const CAUSE_STORE_FAULT: usize = 15;
#[cfg(target_arch = "riscv64")]
const CAUSE_READONLY_FAULT: usize = 15;
#[cfg(target_arch = "riscv64")]
const CAUSE_KERNEL_READ_FAULT: usize = 13;
#[cfg(target_arch = "riscv64")]
const CAUSE_KERNEL_WRITE_FAULT: usize = 15;

// On QEMU 10.0.2 LoongArch64, executing a mapped NX page loops recursively in
// EXCCODE_PNX BADI fetch before entering EENTRY (`loongarch64/paging-noexec`
// remains an honest XFAIL). Scenario 3 explicitly probes unmapped-page fetch
// (`PIF = 3`) instead of falsifying a mapped NX test.
#[cfg(target_arch = "loongarch64")]
const SCENARIO_THREE_NAME: &str = "unmapped-exec";
#[cfg(target_arch = "loongarch64")]
const SCENARIO_THREE_EXTRA_PAGE: Option<(usize, Permissions)> = None;
#[cfg(target_arch = "loongarch64")]
const CAUSE_INSTRUCTION_FAULT: usize = 3; // PIF
#[cfg(target_arch = "loongarch64")]
const CAUSE_LOAD_FAULT: usize = 1; // PIL
#[cfg(target_arch = "loongarch64")]
const CAUSE_STORE_FAULT: usize = 2; // PIS
#[cfg(target_arch = "loongarch64")]
const CAUSE_READONLY_FAULT: usize = 4; // PME
#[cfg(target_arch = "loongarch64")]
const CAUSE_KERNEL_READ_FAULT: usize = 7; // PPI
#[cfg(target_arch = "loongarch64")]
const CAUSE_KERNEL_WRITE_FAULT: usize = 7; // PPI

/// The scenarios, repeated in every round.
const SCENARIOS: [Scenario; 12] = [
    Scenario {
        name: "write-exit",
        id: 1,
        extra_page: None,
        frame_budget: None,
        expected: Expected::Exit(0),
    },
    Scenario {
        name: "syscall-errors",
        id: 2,
        extra_page: None,
        frame_budget: None,
        expected: Expected::Exit(0),
    },
    Scenario {
        name: SCENARIO_THREE_NAME,
        id: 3,
        extra_page: SCENARIO_THREE_EXTRA_PAGE,
        frame_budget: None,
        expected: Expected::Fault(CAUSE_INSTRUCTION_FAULT),
    },
    Scenario {
        name: "readonly-page",
        id: 4,
        extra_page: Some((USER_READONLY_BASE, Permissions::READ)),
        frame_budget: None,
        expected: Expected::Fault(CAUSE_READONLY_FAULT),
    },
    Scenario {
        name: "kernel-read",
        id: 5,
        extra_page: None,
        frame_budget: None,
        expected: Expected::Fault(CAUSE_KERNEL_READ_FAULT),
    },
    Scenario {
        name: "kernel-write",
        id: 6,
        extra_page: None,
        frame_budget: None,
        expected: Expected::Fault(CAUSE_KERNEL_WRITE_FAULT),
    },
    Scenario {
        name: "uname-pointer",
        id: 9,
        extra_page: None,
        frame_budget: None,
        expected: Expected::Exit(0),
    },
    Scenario {
        name: "brk-grow",
        id: 10,
        extra_page: None,
        frame_budget: None,
        expected: Expected::Exit(0),
    },
    Scenario {
        name: "brk-shrink",
        id: 11,
        extra_page: None,
        frame_budget: None,
        expected: Expected::Fault(CAUSE_STORE_FAULT),
    },
    Scenario {
        name: "brk-budget",
        id: 12,
        extra_page: None,
        // Three frames: the first growth takes two pages, the second growth
        // takes the last frame for its first page and then fails, so the
        // rollback has a frame to retire.
        frame_budget: Some(3),
        expected: Expected::Fault(CAUSE_LOAD_FAULT),
    },
    Scenario {
        name: "gettimeofday",
        id: 13,
        extra_page: None,
        frame_budget: None,
        expected: Expected::Exit(0),
    },
    Scenario {
        name: "nanosleep",
        id: 14,
        extra_page: None,
        frame_budget: None,
        expected: Expected::Exit(0),
    },
];

/// How often the scenarios are repeated inside one QEMU run.
///
/// More than one round is needed to show that repeated runs neither leak
/// frames nor change the outcome of a scenario.
const ROUNDS: usize = 3;

/// A directed check, counted separately from the scenarios.
struct DirectedCheck {
    /// Name used in the report.
    name: &'static str,
    /// The scenario the check runs.
    scenario: Scenario,
    /// Whether the check also inspects the trap frame of the last user trap.
    inspect_trap: bool,
}

/// The two directed checks.
///
/// They cover invariants that the scenarios do not reach, so they are
/// reported and counted on their own.
const DIRECTED_CHECKS: [DirectedCheck; 2] = [
    DirectedCheck {
        name: "gpr-init",
        scenario: Scenario {
            name: "gpr-init",
            id: 7,
            extra_page: None,
            frame_budget: None,
            expected: Expected::Exit(0),
        },
        inspect_trap: false,
    },
    DirectedCheck {
        name: "invalid-sp",
        scenario: Scenario {
            name: "invalid-sp",
            id: 8,
            extra_page: None,
            frame_budget: None,
            expected: Expected::Exit(0),
        },
        inspect_trap: true,
    },
];

/// Maximum length of one report line.
const LINE_CAPACITY: usize = 512;

/// A fixed stack buffer that formats one report line.
///
/// The probe formats into a stack buffer instead of allocating, so the
/// reporting itself cannot change the free frame count that the reclamation
/// check compares before and after every run.
struct ReportLine {
    bytes: [u8; LINE_CAPACITY],
    length: usize,
}

impl ReportLine {
    const fn new() -> Self {
        ReportLine {
            bytes: [0; LINE_CAPACITY],
            length: 0,
        }
    }

    /// The formatted line as text.
    fn text(&self) -> &str {
        // SAFETY: only ASCII text is written into the buffer.
        unsafe { core::str::from_utf8_unchecked(&self.bytes[..self.length]) }
    }
}

impl Write for ReportLine {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        // A line that does not fit is truncated. The checker then reports the
        // missing line, which is louder than a silently corrupted one.
        let room = LINE_CAPACITY - self.length;
        let take = room.min(text.len());
        self.bytes[self.length..self.length + take].copy_from_slice(&text.as_bytes()[..take]);
        self.length += take;
        Ok(())
    }
}

/// The hand-written user program.
fn probe_program() -> &'static [u8] {
    // SAFETY: both symbols live in the kernel image, which is mapped and
    // readable, and the bytes are copied into a user page before they run.
    unsafe {
        #[cfg(target_arch = "riscv64")]
        let (start, end) = (
            core::ptr::addr_of!(riscv64_user_probe_entry) as usize,
            core::ptr::addr_of!(riscv64_user_probe_end) as usize,
        );
        #[cfg(target_arch = "loongarch64")]
        let (start, end) = (
            core::ptr::addr_of!(loongarch64_user_probe_entry) as usize,
            core::ptr::addr_of!(loongarch64_user_probe_end) as usize,
        );
        core::slice::from_raw_parts(start as *const u8, end - start)
    }
}

/// Run every user-mode probe and report the per-scenario results.
pub fn run(pool: &FramePool<'_>, ram: &IdentityRam, kernel: &crate::paging::KernelPaging<'_, '_>) {
    check_thread_exit(pool, ram, kernel);
    check_vm_memory(pool, ram, kernel);
    check_fork_memory(pool, ram, kernel);
    let (tables, store) = kernel.kernel_half();
    let kernel_roots = tables.roots();
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut line = ReportLine::new();

    for round in 1..=ROUNDS {
        // The free frame count at the start of a round shows that the previous
        // rounds released everything they took.
        crate::println!(
            "Gensokyo: user probe round-start={}/{} free-at-start={}",
            round,
            ROUNDS,
            pool.free_frames()
        );
        for scenario in SCENARIOS.iter() {
            let before = pool.free_frames();
            let outcome = run_scenario(pool, ram, tables, store, kernel_roots, scenario);
            let after = pool.free_frames();
            // The user space must release every frame it took, including its page
            // tables; otherwise repeated runs would grow the kernel's memory use.
            let reclaimed = before == after;
            let matched = matches_outcome(&outcome, scenario.expected);
            if matched && reclaimed {
                passed += 1;
            } else {
                failed += 1;
            }
            report(
                &mut line,
                &Report {
                    round: Some(round),
                    name: scenario.name,
                    expected: scenario.expected,
                    matched,
                    reclaimed,
                    before,
                    after,
                },
                &outcome,
            );
        }
    }

    let mut checks_passed = 0usize;
    let mut checks_failed = 0usize;
    for check in DIRECTED_CHECKS.iter() {
        let before = pool.free_frames();
        let outcome = run_scenario(pool, ram, tables, store, kernel_roots, &check.scenario);
        let after = pool.free_frames();
        let reclaimed = before == after;
        let mut matched = matches_outcome(&outcome, check.scenario.expected) && reclaimed;
        if check.inspect_trap {
            // The user program broke its own stack pointer. The trap must still
            // have used the trusted kernel trap stack, and the broken pointer
            // must be reported as the interrupted stack pointer.
            match crate::arch::trap::last_user_trap() {
                Some(record) => {
                    let in_stack =
                        record.frame >= record.stack_low && record.frame < record.stack_high;
                    matched &= in_stack && record.interrupted_sp == 0;
                    crate::println!(
                        "Gensokyo: user probe trap-check={} trap-frame={:#x} trap-stack={:#x}..{:#x} interrupted-sp={:#x} frame-in-stack={}",
                        check.name,
                        record.frame,
                        record.stack_low,
                        record.stack_high,
                        record.interrupted_sp,
                        in_stack
                    );
                }
                None => {
                    matched = false;
                    crate::println!(
                        "Gensokyo: user probe trap-check={} trap-frame=- trap-stack=-..- interrupted-sp=- frame-in-stack=false",
                        check.name
                    );
                }
            }
        }
        if matched {
            checks_passed += 1;
        } else {
            checks_failed += 1;
        }
        report(
            &mut line,
            &Report {
                round: None,
                name: check.name,
                expected: check.scenario.expected,
                matched,
                reclaimed,
                before,
                after,
            },
            &outcome,
        );
    }

    crate::println!(
        "Gensokyo: user probe summary rounds={} scenarios-per-round={} passed={} failed={} checks-passed={} checks-failed={}",
        ROUNDS,
        SCENARIOS.len(),
        passed,
        failed,
        checks_passed,
        checks_failed
    );
    assert_eq!(failed, 0, "user-mode probe failed");
    assert_eq!(checks_failed, 0, "directed user-mode check failed");
}

fn check_thread_exit(
    pool: &FramePool<'_>,
    ram: &IdentityRam,
    kernel: &crate::paging::KernelPaging<'_, '_>,
) {
    use gensokyo::task::thread::{ThreadState, UserMemory, OWNER_DIED, WAITERS};
    let before = pool.free_frames();
    let (tables, store) = kernel.kernel_half();
    {
        let mut space = UserAddressSpace::new(crate::arch::paging::FORMAT, pool, ram).unwrap();
        space.share_kernel_half(tables, store).unwrap();
        space
            .map_user_page(USER_DATA_BASE, Permissions::RW)
            .unwrap();
        let head = USER_DATA_BASE;
        let first = head + 128;
        let pending = head + 192;
        let clear = head + 256;
        let mut put =
            |address: usize, value: u64| space.copy_to_user(address, &value.to_le_bytes()).unwrap();
        put(head, first as u64);
        put(head + 8, (-8i64) as u64);
        put(head + 16, pending as u64);
        put(first, pending as u64);
        put(pending, head as u64);
        space
            .copy_to_user(first - 8, &(41u32 | WAITERS).to_le_bytes())
            .unwrap();
        space
            .copy_to_user(pending - 8, &41u32.to_le_bytes())
            .unwrap();
        space.copy_to_user(clear, &99u32.to_le_bytes()).unwrap();
        let mut state = ThreadState::new();
        state.set_tid_address(clear);
        assert!(state.set_robust_list(head, 24));
        let r = state.cleanup(&mut space, 41, false);
        assert_eq!((r.visited, r.owner_died, r.faults), (2, 2, 0));
        assert_eq!(
            UserMemory::read_u32(&space, first - 8),
            Some(WAITERS | OWNER_DIED)
        );
        assert_eq!(UserMemory::read_u32(&space, pending - 8), Some(OWNER_DIED));
        assert_eq!(UserMemory::read_u32(&space, clear), Some(99));
        assert!(!r.clear_tid_written);
        let readonly = USER_DATA_BASE + PAGE_SIZE;
        let frame = space.map_user_page(readonly, Permissions::READ).unwrap();
        let mut bytes = [0u8; 16];
        bytes[..4].copy_from_slice(&41u32.to_le_bytes());
        bytes[8..].copy_from_slice(&(head as u64).to_le_bytes());
        // SAFETY: this new inactive READ page is initialized through its
        // exclusively owned RAM frame; the source kernel buffer is disjoint.
        unsafe {
            gensokyo::mm::phys::copy_to_identity(ram, frame, &bytes);
        }
        space
            .copy_to_user(head, &((readonly + 8) as u64).to_le_bytes())
            .unwrap();
        space.copy_to_user(head + 16, &0u64.to_le_bytes()).unwrap();
        state.set_robust_list(head, 24);
        let r = state.cleanup(&mut space, 41, false);
        assert_eq!(r.faults, 1);
        assert_eq!(UserMemory::read_u32(&space, readonly), Some(41));
        state.set_robust_list(1, 24);
        assert_eq!(state.cleanup(&mut space, 41, false).faults, 1);
        assert_eq!(state.robust_head(), 0);
    }
    assert_eq!(pool.free_frames(), before, "thread cleanup leaked frames");
    crate::println!("Gensokyo: thread exit probe passed: real owner-death stores, pending de-duplication, private clear-tid policy, readonly/bad user access and frame reclamation");
}

fn check_vm_memory(
    pool: &FramePool<'_>,
    ram: &IdentityRam,
    kernel: &crate::paging::KernelPaging<'_, '_>,
) {
    use gensokyo::mm::user::{MemoryBacking, UserError, MMAP_BASE};
    let before = pool.free_frames();
    let (tables, store) = kernel.kernel_half();
    {
        let mut parent =
            UserAddressSpace::new(crate::arch::paging::FORMAT, pool, ram).expect("VM probe parent");
        parent
            .share_kernel_half(tables, store)
            .expect("VM probe kernel");
        parent
            .map_user_page(USER_CODE_BASE, Permissions::RX)
            .expect("VM probe image");
        parent
            .set_heap(
                USER_HEAP_BASE,
                USER_HEAP_BASE + gensokyo::mm::user::MAX_HEAP_BYTES,
            )
            .expect("VM heap");
        parent
            .set_break(USER_HEAP_BASE + PAGE_SIZE)
            .expect("VM heap page");
        let none = Permissions {
            read: false,
            write: false,
            execute: false,
            user: true,
            device: false,
        };
        // SAFETY for every VM operation below: this directed check runs on
        // the kernel root with SIE0 before any U slice, no user translations
        // or active-space borrow exists, and both spaces remain uniquely owned.
        unsafe {
            parent
                .map_region(
                    MMAP_BASE,
                    3 * PAGE_SIZE,
                    Permissions::RW,
                    false,
                    |offset, buffer| {
                        buffer[0] = (offset / PAGE_SIZE + 41) as u8;
                        Ok(MemoryBacking::FilePrivate { beyond_eof: false })
                    },
                )
                .expect("VM private mapping");
            parent
                .protect_region(MMAP_BASE + PAGE_SIZE, PAGE_SIZE, none)
                .expect("VM no-access");
        }
        assert!(parent.mapping_at(MMAP_BASE + PAGE_SIZE).is_none());
        let owned = parent.mapping_at(MMAP_BASE).unwrap();
        {
            let mut child = parent
                .fork_copy(tables, store)
                .expect("VM fork with no-access");
            assert!(child.mapping_at(MMAP_BASE + PAGE_SIZE).is_none());
            unsafe {
                child
                    .protect_region(MMAP_BASE + PAGE_SIZE, PAGE_SIZE, Permissions::RW)
                    .unwrap();
            }
            let mut byte = [0];
            child
                .copy_from_user(MMAP_BASE + PAGE_SIZE, &mut byte)
                .unwrap();
            assert_eq!(byte, [42]);
            child.copy_to_user(MMAP_BASE + PAGE_SIZE, &[99]).unwrap();
            assert_ne!(
                child.mapping_at(MMAP_BASE).unwrap().physical,
                owned.physical
            );
        }
        unsafe {
            parent
                .protect_region(MMAP_BASE + PAGE_SIZE, PAGE_SIZE, Permissions::READ)
                .unwrap();
        }
        let mut byte = [0];
        parent
            .copy_from_user(MMAP_BASE + PAGE_SIZE, &mut byte)
            .unwrap();
        assert_eq!(byte, [42]);
        assert!(parent.copy_to_user(MMAP_BASE + PAGE_SIZE, &[1]).is_err());
        let roots = parent.roots();
        let free = pool.free_frames();
        parent.set_frame_budget(1);
        assert_eq!(
            unsafe {
                parent.map_region(MMAP_BASE, 3 * PAGE_SIZE, Permissions::RW, true, |_, _| {
                    Ok(MemoryBacking::Anonymous)
                })
            },
            Err(UserError::NoFrames)
        );
        assert_eq!(parent.roots(), roots);
        assert_eq!(pool.free_frames(), free);
        parent.set_frame_budget(usize::MAX);
        parent.probe_vm_table_budget(1);
        assert!(unsafe {
            parent.map_region(MMAP_BASE, 2 * PAGE_SIZE, Permissions::RW, true, |_, _| {
                Ok(MemoryBacking::Anonymous)
            })
        }
        .is_err());
        assert_eq!(parent.roots(), roots);
        assert_eq!(pool.free_frames(), free);
        assert_eq!(
            unsafe {
                parent.map_region(
                    MMAP_BASE,
                    2 * PAGE_SIZE,
                    Permissions::RW,
                    true,
                    |offset, _| {
                        if offset == PAGE_SIZE {
                            Err(UserError::BackingIo)
                        } else {
                            Ok(MemoryBacking::Anonymous)
                        }
                    },
                )
            },
            Err(UserError::BackingIo)
        );
        assert_eq!(parent.roots(), roots);
        assert_eq!(pool.free_frames(), free);
        assert_eq!(parent.mapping_at(MMAP_BASE).unwrap(), owned);
        parent
            .copy_from_user(MMAP_BASE + PAGE_SIZE, &mut byte)
            .unwrap();
        assert_eq!(byte, [42]);
        // Platform UART MMIO window stays U=0 kernel-only even when no VirtIO
        // block/device driver is enabled in user-probe builds.
        let device = crate::arch::paging::MMIO[0].0;
        let old_device = parent.mapping_at(device).unwrap();
        assert_eq!(
            unsafe {
                parent.map_region(device, PAGE_SIZE, Permissions::RW, true, |_, _| {
                    Ok(MemoryBacking::Anonymous)
                })
            },
            Err(UserError::NotUser)
        );
        assert_eq!(parent.mapping_at(device).unwrap(), old_device);
        unsafe {
            parent
                .unmap_region(MMAP_BASE + PAGE_SIZE, PAGE_SIZE)
                .unwrap();
        }
        assert!(parent.mapping_at(MMAP_BASE + PAGE_SIZE).is_none());
        let first = parent.mapping_at(MMAP_BASE).unwrap();
        assert_eq!(
            unsafe { parent.protect_region(MMAP_BASE, 3 * PAGE_SIZE, Permissions::READ) },
            Err(UserError::NotMapped)
        );
        assert_eq!(parent.mapping_at(MMAP_BASE).unwrap(), first);
        unsafe {
            parent
                .map_region(MMAP_BASE, PAGE_SIZE, Permissions::RW, true, |_, _| {
                    Ok(MemoryBacking::Anonymous)
                })
                .unwrap();
        }
        parent.copy_from_user(MMAP_BASE, &mut byte).unwrap();
        assert_eq!(byte, [0]);
        // Real canonical RAM pages: table rollback must not replace an old
        // private page or leak mapping leases. Fork retains physical identity.
        let mut fs =
            gensokyo::fs::ramfs::RamFs::new(Default::default(), Default::default()).unwrap();
        let f = fs
            .create(
                &fs.root(),
                b"shared",
                gensokyo::fs::ramfs::Kind::File,
                0o600,
            )
            .unwrap();
        fs.truncate(&f, PAGE_SIZE as u64).unwrap();
        let mut shared = f.shared_pages(0, PAGE_SIZE, true).unwrap().into_iter();
        parent.probe_vm_table_budget(0);
        let old = parent.mapping_at(MMAP_BASE).unwrap();
        assert_eq!(
            unsafe {
                parent.map_region(MMAP_BASE, PAGE_SIZE, Permissions::RW, true, |_, _| {
                    Ok(MemoryBacking::FileShared(shared.next().unwrap()))
                })
            },
            Err(UserError::Page(gensokyo::mm::paging::PageError::NoFrames))
        );
        assert_eq!(parent.mapping_at(MMAP_BASE).unwrap(), old);
        fs.truncate(&f, (2 * PAGE_SIZE) as u64)
            .expect("failed transaction dropped shared lease");
        let mut shared = f.shared_pages(0, 2 * PAGE_SIZE, true).unwrap().into_iter();
        unsafe {
            parent
                .map_region(MMAP_BASE, 2 * PAGE_SIZE, Permissions::RW, true, |_, _| {
                    Ok(MemoryBacking::FileShared(shared.next().unwrap()))
                })
                .unwrap();
        }
        let physical = parent.mapping_at(MMAP_BASE).unwrap().physical;
        {
            let mut child = parent.fork_copy(tables, store).unwrap();
            assert_eq!(child.mapping_at(MMAP_BASE).unwrap().physical, physical);
            child.copy_to_user(MMAP_BASE, b"S").unwrap();
            parent.copy_from_user(MMAP_BASE, &mut byte).unwrap();
            assert_eq!(byte, [b'S']);
            fs.read_at(&f, 0, &mut byte).unwrap();
            assert_eq!(byte, [b'S']);
        }
        let prior = parent.mapping_at(MMAP_BASE).unwrap();
        parent.probe_vm_table_budget(0);
        assert_eq!(
            unsafe { parent.unmap_region(MMAP_BASE, 2 * PAGE_SIZE) },
            Err(UserError::Page(gensokyo::mm::paging::PageError::NoFrames))
        );
        assert_eq!(parent.mapping_at(MMAP_BASE).unwrap(), prior);
        assert_eq!(fs.truncate(&f, 0), Err(gensokyo::fs::ramfs::Error::Busy));
        unsafe {
            parent.unmap_region(MMAP_BASE, 2 * PAGE_SIZE).unwrap();
        }
        fs.truncate(&f, 0)
            .expect("last unmap releases length guard");
        crate::println!("Gensokyo: shared VM transaction probe passed: canonical fork identity, fd coherence, map/unmap table OOM rollback and lease release");
        // Heap ownership is retained across permission changes/unmap/remap;
        // brk must reclaim a no-access replacement without a stale leaf.
        unsafe {
            parent
                .protect_region(USER_HEAP_BASE, PAGE_SIZE, none)
                .unwrap();
        }
        parent.set_break(USER_HEAP_BASE).unwrap();
        crate::arch::paging::flush();
        unsafe {
            parent.release_retired();
        }
        assert_eq!(parent.heap_pages(), 0);
    }
    assert_eq!(pool.free_frames(), before, "VM transaction leaked frames");
    crate::println!("Gensokyo: VM ownership probe passed: private/no-access fork, fixed rollback, shadow table failure, protections, heap and kernel isolation");
}

fn check_fork_memory(
    pool: &FramePool<'_>,
    ram: &IdentityRam,
    kernel: &crate::paging::KernelPaging<'_, '_>,
) {
    let baseline = pool.free_frames();
    let (tables, store) = kernel.kernel_half();
    {
        let mut parent =
            UserAddressSpace::new(crate::arch::paging::FORMAT, pool, ram).expect("probe parent");
        parent
            .share_kernel_half(tables, store)
            .expect("probe kernel half");
        let text = parent
            .map_user_page(USER_CODE_BASE, Permissions::RX)
            .expect("probe text");
        parent
            .map_user_page(USER_DATA_BASE, Permissions::RW)
            .expect("probe data");
        // SAFETY: this newly owned inactive RX page is writable through the
        // kernel physical view; the disjoint initialized source is on stack.
        unsafe { gensokyo::mm::phys::copy_to_identity(ram, text, &[0x5Au8; 32]) };
        parent
            .copy_to_user(USER_DATA_BASE, &[1, 2, 3])
            .expect("probe parent bytes");
        parent
            .set_heap(
                USER_HEAP_BASE,
                USER_HEAP_BASE + gensokyo::mm::user::MAX_HEAP_BYTES,
            )
            .expect("probe heap");
        parent
            .set_break(USER_HEAP_BASE + PAGE_SIZE)
            .expect("probe break");
        parent
            .copy_to_user(USER_HEAP_BASE, &[4, 5, 6])
            .expect("probe heap bytes");
        let before_copy = pool.free_frames();
        {
            let mut child = parent.fork_copy(tables, store).expect("eager child");
            assert_ne!(child.roots(), parent.roots());
            for address in [USER_CODE_BASE, USER_DATA_BASE, USER_HEAP_BASE] {
                let old = parent.mapping_at(address).expect("parent mapping");
                let new = child.mapping_at(address).expect("child mapping");
                assert_ne!(old.physical, new.physical);
                assert_eq!(old.permissions, new.permissions);
            }
            let mut bytes = [0u8; 3];
            let mut code = [0u8; 32];
            child
                .copy_from_user(USER_CODE_BASE, &mut code)
                .expect("child text bytes");
            assert_eq!(code, [0x5A; 32]);
            child
                .copy_from_user(USER_HEAP_BASE, &mut bytes)
                .expect("inherited heap bytes");
            assert_eq!(bytes, [4, 5, 6]);
            child
                .copy_from_user(USER_DATA_BASE, &mut bytes)
                .expect("child bytes");
            assert_eq!(bytes, [1, 2, 3]);
            assert!(child.copy_to_user(USER_CODE_BASE, &[0]).is_err());
            child
                .copy_to_user(USER_DATA_BASE, &[9, 9, 9])
                .expect("child private write");
            parent
                .copy_from_user(USER_DATA_BASE, &mut bytes)
                .expect("parent private bytes");
            assert_eq!(bytes, [1, 2, 3]);
            child.set_break(USER_HEAP_BASE).expect("child shrink");
            crate::arch::paging::flush();
            // SAFETY: no child root is active, and the architecture TLB was
            // invalidated before releasing the retired child frame.
            unsafe { child.release_retired() };
            assert_eq!(parent.heap_pages(), 1);
            assert_eq!(child.heap_pages(), 0);
            parent
                .copy_from_user(USER_HEAP_BASE, &mut bytes)
                .expect("parent heap survived");
            assert_eq!(bytes, [4, 5, 6]);
        }
        assert_eq!(pool.free_frames(), before_copy);
        for limit in [1, 2] {
            assert!(matches!(
                parent.probe_fork_copy(tables, store, limit),
                Err(gensokyo::mm::user::UserError::NoFrames)
            ));
            assert_eq!(
                pool.free_frames(),
                before_copy,
                "partial child rollback leaked frames"
            );
        }
        let mut bytes = [0u8; 3];
        parent
            .copy_from_user(USER_DATA_BASE, &mut bytes)
            .expect("parent after failure");
        assert_eq!(bytes, [1, 2, 3]);
    }
    assert_eq!(pool.free_frames(), baseline);
    crate::println!("Gensokyo: fork memory probe passed: independent frames/permissions/heap and partial-copy rollback");
}

/// The result of one probe run, as reported to the log.
struct Report {
    /// Round number, or `None` for a directed check.
    round: Option<usize>,
    /// Name of the scenario or of the directed check.
    name: &'static str,
    /// What the run was expected to produce.
    expected: Expected,
    /// Whether the outcome matched the expectation.
    matched: bool,
    /// Whether the run released every frame it took.
    reclaimed: bool,
    /// Free frames before the run.
    before: usize,
    /// Free frames after the run.
    after: usize,
}

/// Print one report line with a uniform set of fields.
///
/// The fields have the same order for a scenario and for a directed check, so
/// the checker can parse both with one pattern. A field that does not apply is
/// written as `-`.
fn report(line: &mut ReportLine, report: &Report, outcome: &UserEnd) {
    line.length = 0;
    let _ = write!(line, "Gensokyo: user probe ");
    match report.round {
        Some(round) => {
            let _ = write!(line, "round={round}/{ROUNDS} scenario={} ", report.name);
        }
        None => {
            let _ = write!(line, "check={} ", report.name);
        }
    }
    match outcome {
        #[cfg(any(feature = "user-elf", feature = "disk-elf"))]
        UserEnd::Signaled(signal) => {
            let _ = write!(line, "outcome=signaled signal={signal} exit-code=- fault-cause=- fault-address=- fault-pc=- ");
        }
        #[cfg(feature = "disk-suite")]
        UserEnd::TimedOut { .. } => {
            let _ = write!(
                line,
                "outcome=timed-out exit-code=- fault-cause=- fault-address=- fault-pc=- "
            );
        }
        UserEnd::Exited(code) => {
            let _ = write!(
                line,
                "outcome=exited exit-code={code} fault-cause=- fault-address=- fault-pc=- "
            );
        }
        UserEnd::Faulted(fault) => {
            let _ = write!(
                line,
                "outcome=faulted exit-code=- fault-cause={} fault-address={:#x} fault-pc={:#x} ",
                fault.cause, fault.fault_address, fault.program_counter
            );
        }
    }
    let _ = write!(
        line,
        "expected={} matched={} reclaimed={} free-before={} free-after={}",
        describe_expected(report.expected),
        report.matched,
        report.reclaimed,
        report.before,
        report.after
    );
    crate::println!("{}", line.text());
}

/// Build one user address space, run the program in it and return the outcome.
fn run_scenario(
    pool: &FramePool<'_>,
    ram: &IdentityRam,
    kernel_tables: &PageTables,
    kernel_store: &impl TableStore,
    kernel_roots: [PhysAddr; 2],
    scenario: &Scenario,
) -> UserEnd {
    let mut space =
        UserAddressSpace::new(crate::arch::paging::FORMAT, pool, ram).expect("user address space");
    space
        .share_kernel_half(kernel_tables, kernel_store)
        .expect("kernel half");
    let program = probe_program();
    assert!(
        program.len() <= PAGE_SIZE,
        "user probe program does not fit in one page"
    );
    let code_frame = space
        .map_user_page(USER_CODE_BASE, Permissions::RX)
        .expect("user code page");
    // SAFETY: the frame was just allocated by the space and is exclusively
    // owned by it; the program bytes live in the readable kernel image and fit
    // in the page.
    unsafe { gensokyo::mm::phys::copy_to_identity(ram, code_frame, program) };
    // The program was written into a page that is about to be executed, so the
    // instruction cache must not keep a stale copy.
    crate::arch::paging::flush_instructions();
    space
        .map_user_page(USER_DATA_BASE, Permissions::RW)
        .expect("user data page");
    space
        .copy_to_user(USER_DATA_BASE, MESSAGE_ONE)
        .expect("first message");
    space
        .copy_to_user(USER_DATA_BASE + MESSAGE_ONE_LEN, MESSAGE_TWO)
        .expect("second message");
    space
        .map_user_page(USER_STACK_TOP - PAGE_SIZE, Permissions::RW)
        .expect("user stack page");
    // The heap of the probe program starts behind its two pages, so the heap
    // never overlaps the program or its data.
    let heap_limit = gensokyo::mm::user::heap_limit(USER_HEAP_BASE).expect("heap limit");
    space
        .set_heap(USER_HEAP_BASE, heap_limit)
        .expect("user heap");
    if let Some((address, permissions)) = scenario.extra_page {
        space
            .map_user_page(address, permissions)
            .expect("probe protection page");
    }
    if let Some(frames) = scenario.frame_budget {
        // The controlled injection: from now on the space may take only this
        // many frames, so the failure of an allocation is reachable.
        space.set_frame_budget(frames);
    }
    // The space is handed over as a raw pointer, so no mutable reference to it
    // stays alive while the trap handler uses the same space.
    let space_pointer: *mut UserAddressSpace<'_, '_> = &mut space;
    // SAFETY: the space is published with the kernel half, the program and the
    // stack are mapped inside it, and no other reference is used meanwhile.
    let outcome = unsafe {
        crate::user::run_user(
            space_pointer,
            kernel_roots,
            USER_CODE_BASE,
            USER_STACK_TOP,
            scenario.id,
        )
    };
    // The space is still alive, so the invariants of the heap can be checked
    // before it is destroyed.
    check_heap_invariants(&mut space, pool);
    outcome
}

/// Check the invariants of the heap after a probe run.
///
/// The checks reach the paths that a user program cannot reach on its own:
/// the retirement of the frames, the refusal of a second heap and the error
/// path of the removal of a page.
fn check_heap_invariants(space: &mut UserAddressSpace<'_, '_>, pool: &FramePool<'_>) {
    // The frames of the pages that left the heap must not pile up: the kernel
    // releases them right after it has invalidated the translation cache.
    assert_eq!(
        space.retired_frames(),
        0,
        "the heap kept the frames of the pages that left it"
    );
    let break_address = space.break_address();
    let pages = space.heap_pages();
    // A second heap must be refused, and the first one must stay as it is.
    let limit = gensokyo::mm::user::heap_limit(USER_HEAP_BASE).expect("heap limit");
    assert!(
        space.set_heap(USER_HEAP_BASE, limit).is_err(),
        "a second heap was accepted"
    );
    assert_eq!(
        space.break_address(),
        break_address,
        "the heap was replaced by a second one"
    );
    if pages > 0 {
        // The pages of the heap must still be mapped.
        assert!(
            space.user_page_is_mapped(USER_HEAP_BASE),
            "the page of the heap is not mapped any more"
        );
        // A removal that fails must not release the frame of a page that is
        // still mapped. The failure is injected on purpose.
        let free_before = pool.free_frames();
        space.inject_unmap_failure();
        assert!(
            space.probe_remove_heap_page(USER_HEAP_BASE).is_err(),
            "the injected failure of the removal was ignored"
        );
        assert_eq!(
            pool.free_frames(),
            free_before,
            "a failed removal released the frame of a mapped page"
        );
        assert!(
            space.user_page_is_mapped(USER_HEAP_BASE),
            "a failed removal took the page out of the address space"
        );
    }
}

/// Check the outcome against the scenario's expectation.
fn matches_outcome(outcome: &UserEnd, expected: Expected) -> bool {
    match (outcome, expected) {
        (UserEnd::Exited(code), Expected::Exit(wanted)) => *code == wanted,
        (UserEnd::Faulted(fault), Expected::Fault(cause)) => fault.cause == cause,
        _ => false,
    }
}

/// Describe the expected outcome of a scenario.
fn describe_expected(expected: Expected) -> &'static str {
    match expected {
        Expected::Exit(_) => "exit",
        Expected::Fault(_) => "fault",
    }
}
