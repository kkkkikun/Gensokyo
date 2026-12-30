//! Gensokyo kernel binary entry point.
//!
//! Orchestrates the early boot pipeline shared across `riscv64` and
//! `loongarch64`: BSS verification and zeroing, trap vector installation,
//! firmware/DTB memory discovery, physical frame allocator setup, kernel
//! paging activation, fixed kernel heap initialization, and dispatch to the
//! selected runtime mode (default `contest` disk suite or development probes).
//!
//! # Concurrency & Safety Model
//! After the isolated boot IRQ test, only the boot CPU runs tasks with interrupts
//! disabled except for bounded user-mode timer preemption alarms, and always
//! restores the kernel page table root and audits physical frame / heap
//! balance upon user program exit.

#![no_std]
#![no_main]
#![feature(alloc_error_handler, allocator_api)]

extern crate alloc;
mod cpu;
mod entropy;
#[cfg(feature = "smp-boot")]
mod smp;

mod arch;
#[cfg(feature = "block-probe")]
mod block_probe;
mod console;
mod heap;
#[cfg(feature = "disk-suite")]
mod itimer;
mod memory;
mod paging;
mod perf_prof;
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
mod rtc;
mod syscall;
mod trap;
mod user;
#[cfg(feature = "user-probe")]
mod user_probe;
mod wall_clock;
// The loader of a user program. The entry that reads the program from the
// initrd and the entry that reads it from a disk share it, so that there is
// only one loader in the kernel.
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
mod event_io;
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
mod file;
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
mod poll;
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
mod process;
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
mod signal_frame;
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
mod user_elf;
// The block device of the platform as a device of blocks.
//
// The module is used by the entry that reads a program from a disk. The
// probes of the file system carry their own copy of the same helper, because
// each of them was written before the module existed.
#[cfg(feature = "disk-elf")]
mod block_device;
// Reading a user program from a disk.
#[cfg(feature = "disk-elf")]
mod disk_elf;
#[cfg(feature = "disk-suite")]
mod disk_suite;
// The focused probe of the VirtIO transport slots or PCIe ECAM devices.
#[cfg(feature = "virtio-probe")]
mod virtio_probe;
// The bounded reader of the format of ext4.
#[cfg(feature = "ext4-probe")]
mod ext4_probe;
// The probe of the files of a file system of ext4.
//
// The two probes of the file system take the block device of the platform
// over, so that only one of them is built into a kernel.
#[cfg(feature = "ext4-file-probe")]
mod ext4_file_probe;

use core::panic::PanicInfo;

// Only one entry may take the block device of the platform over: two of them
// would fight for the same device.
#[cfg(any(
    all(feature = "block-probe", feature = "ext4-probe"),
    all(feature = "block-probe", feature = "ext4-file-probe"),
    all(feature = "block-probe", feature = "disk-elf"),
    all(feature = "ext4-probe", feature = "ext4-file-probe"),
    all(feature = "ext4-probe", feature = "disk-elf"),
    all(feature = "ext4-file-probe", feature = "disk-elf"),
))]
compile_error!("only one entry may take the block device of the platform over");

// A kernel runs either the program of the initrd or the program of the disk,
// not both.
#[cfg(all(feature = "user-elf", feature = "disk-elf"))]
compile_error!("a kernel runs either the program of the initrd or the program of the disk");

// Boot-only memory probes. Raw volatile accesses keep the actual storage/loads
// in release builds. There are no concurrent accesses with interrupts disabled.
static mut BSS_PROBE: usize = 0;
static mut DATA_PROBE: usize = 0x4753;

unsafe extern "C" {
    pub(crate) static kernel_start: u8;
    pub(crate) static mut bss_start: u8;
    pub(crate) static mut bss_end: u8;
    static boot_stack_bottom: u8;
    static boot_stack_top: u8;
    pub(crate) static kernel_end: u8;
}

/// Entered with an aligned boot stack, interrupts disabled, and physical addressing.
#[no_mangle]
extern "C" fn rust_main(arg0: usize, arg1: usize, arg2: usize) -> ! {
    initialize_bss();
    trap::initialize();
    println!("Gensokyo: entered Rust (arch={})", arch::NAME);
    println!("Gensokyo: BSS/data checks passed");

    let kernel_start_addr = core::ptr::addr_of!(kernel_start) as usize;
    let bss_start_addr = core::ptr::addr_of!(bss_start) as usize;
    let bss_end_addr = core::ptr::addr_of!(bss_end) as usize;
    let boot_stack_bottom_addr = core::ptr::addr_of!(boot_stack_bottom) as usize;
    let boot_stack_top_addr = core::ptr::addr_of!(boot_stack_top) as usize;
    let kernel_end_addr = core::ptr::addr_of!(kernel_end) as usize;

    assert_eq!(
        boot_stack_top_addr.checked_sub(boot_stack_bottom_addr),
        Some(256 * 1024),
        "invalid boot stack size"
    );
    assert!(kernel_start_addr <= bss_start_addr);
    assert!(boot_stack_top_addr <= kernel_end_addr);

    println!("kernel_start      = {:#x}", kernel_start_addr);
    println!("bss_start         = {:#x}", bss_start_addr);
    println!("bss_end           = {:#x}", bss_end_addr);
    println!("boot_stack_bottom = {:#x}", boot_stack_bottom_addr);
    println!("boot_stack_top    = {:#x}", boot_stack_top_addr);
    println!("kernel_end        = {:#x}", kernel_end_addr);

    println!(
        "stack size        = {:#x} (expect 0x10000)",
        boot_stack_top_addr - boot_stack_bottom_addr
    );
    println!(
        "bss/stack overlap = {}",
        bss_end_addr > boot_stack_bottom_addr && bss_start_addr < boot_stack_top_addr
    );

    println!("boot args = {:#x}, {:#x}, {:#x}", arg0, arg1, arg2);
    // The vendored VirtIO guest driver library is compiled and linked into
    // the kernel when the feature `virtio-blk` is on. The line shows that the
    // library is really there; it touches no device and starts no queue.
    #[cfg(feature = "virtio-blk")]
    println!(
        "Gensokyo: the virtio driver library is linked: page size {}, block id {}, dma error {}",
        gensokyo::virtio_driver::LIBRARY_PAGE_SIZE,
        gensokyo::virtio_driver::BLOCK_DEVICE_ID,
        gensokyo::virtio_driver::DMA_ERROR
    );
    // SAFETY: these are the original supported firmware arguments, preserved by
    // the entry stub/compiler; paging is still off and the firmware data is stable.
    let mut boot_info = unsafe { arch::boot::discover([arg0, arg1, arg2]) }
        .expect("firmware memory discovery failed");
    #[cfg(feature = "smp-boot")]
    let secondary_session = smp::Session::start(&mut boot_info, arg0);
    #[cfg(target_arch = "riscv64")]
    {
        #[cfg(feature = "disk-suite")]
        let sstc_ready = arch::watchdog::init_sstc(boot_info.has_sstc);
        #[cfg(not(feature = "disk-suite"))]
        let sstc_ready = boot_info.has_sstc;
        println!(
            "Gensokyo: riscv64 zicboz-64 ready={} zbb ready={} sstc ready={}",
            gensokyo::mm::phys::init_riscv64_cboz(boot_info.cboz_block_size),
            gensokyo::mm::phys::init_riscv64_zbb(boot_info.has_zbb),
            sstc_ready
        );
    }
    #[cfg(target_arch = "loongarch64")]
    println!(
        "Gensokyo: loongarch64 lasx ready={}",
        gensokyo::mm::phys::init_loongarch64_lasx()
    );
    println!(
        "Gensokyo: startup entropy ready={}",
        entropy::initialize(boot_info.entropy.take())
    );
    boot_info
        .reserve(gensokyo::boot::Region {
            start: kernel_start_addr,
            end: kernel_end_addr,
        })
        .expect("reserve kernel image and boot stack");
    // The clock of the machine: resolved from DTB timebase or architectural
    // CPUCFG constant-counter parameters, anchored at boot.
    {
        let origin = arch::time::ticks();
        match arch::time::frequency(&boot_info) {
            Some(frequency) => match arch::time::CLOCK.start(frequency, origin) {
                Ok(()) => println!(
                    "Gensokyo: the clock counts {} ticks per second, the origin is {}",
                    frequency, origin
                ),
                Err(error) => println!("Gensokyo: the clock could not be started: {:?}", error),
            },
            None => {
                println!("Gensokyo: the platform reported no timer frequency, there is no clock")
            }
        }
    }
    // SAFETY: the firmware map describes actual RAM; platform boot data, the
    // kernel and current stack are reserved. One CPU owns all remaining RAM and
    // is still using physical addressing, with no DMA or other memory users.
    let mut frames =
        unsafe { memory::initialize(&mut boot_info) }.expect("physical allocator bootstrap");
    // SAFETY: the allocator just bootstrapped from that exclusive mapped RAM.
    unsafe { memory::check_basic(&mut frames, &boot_info) };
    #[cfg(feature = "memory-stress")]
    memory::check_exhaustion(&mut frames);

    // SAFETY: the sole boot hart publishes the pool once, before handing out leases.
    let pool = unsafe { memory::pin_pool(frames) };
    memory::check_owned(pool);

    // SAFETY: boot owns all described RAM; the builder preserves the active
    // identity-mapped stack, code, UART, traps and allocator/table storage.
    let mut address_space =
        unsafe { paging::initialize(&boot_info, pool) }.expect("kernel page-table initialization");
    address_space.check_aliases();
    // SAFETY: paging preserves exclusive pool RAM as writable identity mappings;
    // this single initialization pins its backing for the rest of the kernel.
    unsafe { heap::initialize(pool) };
    heap::check();
    heap::maybe_trigger_oom();
    #[cfg(feature = "ramfs-probe")]
    {
        let before = heap::stats();
        gensokyo::fs::ramfs_probe::check().expect("imported RAM filesystem probe");
        gensokyo::fs::ramfs_probe::check_bounded_kernel_heap();
        // SAFETY: the kernel direct map is active; the pool vouches for its
        // managed RAM and the probe runs before starting any user or DMA.
        let ram = unsafe { gensokyo::mm::phys::IdentityRam::new() };
        gensokyo::fs::ramfs_probe::check_frame_backing(pool, ram);
        println!(
            "Gensokyo: frame-backed RAMFS probe passed: 3 MiB/quota/shared-lease/frame-reclamation"
        );
        gensokyo::fs::vfs::check_mounts();
        let after = heap::stats();
        assert_eq!(before, after, "RAM filesystem component leaked heap");
        println!("Gensokyo: imported RAM filesystem probe passed: rounds=32 lifecycle/bytes/heap");
        println!("Gensokyo: bounded RAM filesystem probe passed: quota/open-unlink/overflow/real-heap-OOM");
        println!("Gensokyo: VFS mount probe passed: lower/RAM ownership, dotdot and open-unlink");
    }
    address_space.maybe_trigger_fault();

    // The user-mode probes run in their own address space and return to the
    // kernel, so they stay out of the fatal probe paths below.
    #[cfg(feature = "user-probe")]
    {
        // SAFETY: the kernel mapping exposes the managed RAM via `phys_to_virt`,
        // the pool owns every frame it hands out, and no device or second CPU
        // writes that RAM.
        let identity_ram = unsafe { gensokyo::mm::phys::IdentityRam::new() };
        user_probe::run(pool, &identity_ram, &address_space);
    }

    #[cfg(feature = "user-elf")]
    {
        // The initrd is the only source of a user program in this stage. It
        // is reserved during boot, so its content is stable while the loader
        // reads it.
        // SAFETY: the kernel mapping exposes the managed RAM at its physical
        // address, the pool owns every frame it hands out, and no device or
        // second CPU writes that RAM.
        let identity_ram = unsafe { gensokyo::mm::phys::IdentityRam::new() };
        // The task table lives as long as the boot, so the identity of the
        // running program stays owned while the program runs and is released
        // when it stops.
        let mut tasks = gensokyo::task::TaskTable::new();
        let outcome = user_elf::run(
            pool,
            &identity_ram,
            &address_space,
            &boot_info,
            user_elf::DEFAULT_PROGRAM_NAME,
            &mut tasks,
        );
        match outcome {
            user_elf::LoadOutcome::NoInitrd => {}
            user_elf::LoadOutcome::Rejected(reason) => {
                crate::println!("Gensokyo: user elf did not run: {}", reason)
            }
            user_elf::LoadOutcome::Ran(result) => {
                crate::println!("Gensokyo: user elf program result: {:?}", result)
            }
        }
    }

    // The VirtIO probe observes the devices of the platform. It runs after
    // the page tables are active, because the device windows are mapped then.
    #[cfg(feature = "virtio-probe")]
    {
        // SAFETY: the kernel mapping exposes the managed RAM at its physical
        // address, the pool owns every frame it hands out, and no device or
        // second CPU writes that RAM.
        let identity_ram = unsafe { gensokyo::mm::phys::IdentityRam::new() };
        match virtio_probe::run(pool, &identity_ram, &mut address_space, &boot_info) {
            Ok(summary) => crate::println!(
                "Gensokyo: virtio probe: the observation succeeded: {} candidate(s), {} block device(s)",
                summary.candidates, summary.blocks
            ),
            // The observation failed, so the boot does not announce success.
            Err(failure) => panic!("the virtio probe failed: {}", failure),
        }
    }

    // The disk loader reads a user program from the disk of the platform and
    // runs it. It takes the device over, so the build with the feature does
    // not contain a probe that takes the device over, and it does not need an
    // initrd: it never falls back to one.
    #[cfg(feature = "disk-elf")]
    {
        // SAFETY: the kernel mapping exposes the managed RAM at its physical
        // address, the pool owns every frame it hands out, and no device or
        // second CPU writes that RAM.
        let identity_ram = unsafe { gensokyo::mm::phys::IdentityRam::new() };
        rtc::initialize(&mut address_space, &boot_info);
        #[cfg(all(feature = "disk-suite", not(feature = "contest")))]
        disk_suite::run(pool, &identity_ram, &mut address_space, &boot_info);
        #[cfg(feature = "contest")]
        disk_suite::run_plan(pool, &identity_ram, &mut address_space, &boot_info);
        #[cfg(not(feature = "disk-suite"))]
        {
            // The task table lives as long as the boot, so the identity of the
            // running program stays owned while the program runs and is released
            // when it stops.
            let mut tasks = gensokyo::task::TaskTable::new();
            let outcome = disk_elf::run(
                pool,
                &identity_ram,
                &mut address_space,
                &boot_info,
                &mut tasks,
            );
            match outcome {
                #[cfg(feature = "user-elf")]
                user_elf::LoadOutcome::NoInitrd => {}
                user_elf::LoadOutcome::Rejected(reason) => {
                    crate::println!("Gensokyo: disk elf: the program was not loaded: {}", reason)
                }
                user_elf::LoadOutcome::Ran(result) => {
                    crate::println!("Gensokyo: disk elf program result: {:?}", result)
                }
            }
        }
    }

    // The block probe reads a few sectors of the block device of the
    // platform. It runs after the page tables are active, because the device
    // windows are mapped then.
    #[cfg(feature = "block-probe")]
    match block_probe::run(&mut address_space, &boot_info) {
        Ok(()) => crate::println!("Gensokyo: block probe: the observation succeeded"),
        // The observation failed, so the boot does not announce success.
        Err(failure) => panic!("the block probe failed: {}", failure),
    }

    // The ext4 probe reads the format of the file system of the block device
    // of the platform. It runs after the page tables are active, because the
    // device windows are mapped then. It takes the device over, so the build
    // with the feature does not contain the block probe.
    #[cfg(feature = "ext4-probe")]
    match ext4_probe::run(&mut address_space, &boot_info) {
        Ok(()) => crate::println!("Gensokyo: ext4 probe: the observation succeeded"),
        // The observation failed, so the boot does not announce success.
        Err(failure) => panic!("the ext4 probe failed: {}", failure),
    }

    // The ext4 file probe reads the files of the file system of the block
    // device of the platform through the generic path lookup and the generic
    // read of a regular file. It takes the device over, so the build with the
    // feature does not contain the probe of the root directory.
    #[cfg(feature = "ext4-file-probe")]
    match ext4_file_probe::run(&mut address_space, &boot_info) {
        Ok(()) => crate::println!("Gensokyo: ext4 file probe: the observation succeeded"),
        // The observation failed, so the boot does not announce success.
        Err(failure) => panic!("the ext4 file probe failed: {}", failure),
    }

    // Even deliberate fatal probes must leave no outstanding peer work.
    #[cfg(feature = "smp-boot")]
    secondary_session.stop();

    #[cfg(feature = "trap-nested")]
    {
        crate::println!("Gensokyo: nested trap probe: illegal instruction");
        arch::trap::trigger_illegal();
    }

    #[cfg(feature = "boot-panic")]
    panic!("intentional boot panic");

    #[cfg(feature = "trap-illegal")]
    arch::trap::trigger_illegal();

    #[cfg(feature = "trap-breakpoint")]
    arch::trap::trigger_breakpoint();

    #[cfg(not(any(
        feature = "boot-panic",
        feature = "trap-illegal",
        feature = "trap-breakpoint",
        feature = "trap-nested"
    )))]
    {
        println!("Gensokyo: boot ok (arch={})", arch::NAME);
        println!("Gensokyo: shutdown");
        arch::shutdown(false)
    }
}

fn initialize_bss() {
    let start = core::ptr::addr_of_mut!(bss_start);
    let end = core::ptr::addr_of_mut!(bss_end);
    let stack_bottom = core::ptr::addr_of!(boot_stack_bottom) as usize;

    // Reject a bad linker layout before clearing anything on the active stack.
    assert!(start as usize <= end as usize);
    assert!(end as usize <= stack_bottom, "BSS overlaps boot stack");

    // SAFETY: the linker owns this writable range; only the boot CPU executes,
    // interrupts are off, and the active stack is outside the cleared range.
    // Probe accesses are aligned raw accesses, with no live references to them.
    unsafe {
        let probe = core::ptr::addr_of_mut!(BSS_PROBE);
        assert!(probe as usize >= start as usize);
        assert!(probe as usize + size_of::<usize>() <= end as usize);

        // ELF loading may already zero BSS. Poison a probe first so this check
        // proves our own clearing loop ran, rather than relying on the loader.
        probe.write_volatile(0xa55a);
        assert_eq!(probe.read_volatile(), 0xa55a);

        #[cfg(not(feature = "boot-skip-bss-clear"))]
        {
            let mut cursor = start;
            while cursor < end {
                cursor.write_volatile(0);
                cursor = cursor.add(1);
            }
        }

        assert_eq!(probe.read_volatile(), 0, "BSS clearing failed");
        assert_eq!(
            core::ptr::addr_of!(DATA_PROBE).read_volatile(),
            0x4753,
            "DATA initialization failed"
        );
    }
}

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    println!("Gensokyo: PANIC: {}", info);
    arch::shutdown(true)
}
