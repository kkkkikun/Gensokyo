#![no_std]
#![no_main]

mod arch;
mod console;
mod memory;
mod trap;

use core::panic::PanicInfo;

// Boot-only memory probes. Raw volatile accesses keep the actual storage/loads
// in release builds. There are no concurrent accesses with interrupts disabled.
static mut BSS_PROBE: usize = 0;
static mut DATA_PROBE: usize = 0x4753;

unsafe extern "C" {
    static kernel_start: u8;
    static mut bss_start: u8;
    static mut bss_end: u8;
    static boot_stack_bottom: u8;
    static boot_stack_top: u8;
    static kernel_end: u8;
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
        Some(64 * 1024),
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
    // SAFETY: these are the original supported firmware arguments, preserved by
    // the entry stub/compiler; paging is still off and the firmware data is stable.
    let mut boot_info = unsafe { arch::boot::discover([arg0, arg1, arg2]) }
        .expect("firmware memory discovery failed");
    boot_info
        .reserve(gensokyo::boot::Region {
            start: kernel_start_addr,
            end: kernel_end_addr,
        })
        .expect("reserve kernel image and boot stack");
    // SAFETY: the firmware map describes actual RAM; platform boot data, the
    // kernel and current stack are reserved. One CPU owns all remaining RAM and
    // is still using physical addressing, with no DMA or other memory users.
    let mut frames =
        unsafe { memory::initialize(&mut boot_info) }.expect("physical allocator bootstrap");
    // SAFETY: the allocator just bootstrapped from that exclusive mapped RAM.
    unsafe { memory::check_basic(&mut frames, &boot_info) };
    #[cfg(feature = "memory-stress")]
    memory::check_exhaustion(&mut frames);

    #[cfg(feature = "boot-panic")]
    panic!("intentional boot panic");

    #[cfg(feature = "trap-illegal")]
    arch::trap::trigger_illegal();

    #[cfg(feature = "trap-breakpoint")]
    arch::trap::trigger_breakpoint();

    #[cfg(not(any(
        feature = "boot-panic",
        feature = "trap-illegal",
        feature = "trap-breakpoint"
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
