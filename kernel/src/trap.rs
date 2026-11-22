//! Fatal kernel exception reporting. No normal trap return or userspace entry.
//! LA's separate TLB-refill retry path does not enter this fatal reporter.

use core::sync::atomic::{AtomicBool, Ordering};

static REPORTING: AtomicBool = AtomicBool::new(false);

const _: () = assert!(
    cfg!(feature = "boot-panic") as usize
        + cfg!(feature = "heap-oom") as usize
        + cfg!(feature = "trap-illegal") as usize
        + cfg!(feature = "trap-breakpoint") as usize
        + cfg!(feature = "paging-unmapped") as usize
        + cfg!(feature = "paging-text-write") as usize
        + cfg!(feature = "paging-ro-write") as usize
        + cfg!(feature = "paging-noexec") as usize
        + cfg!(feature = "trap-nested") as usize
        <= 1,
    "select at most one fatal exception/panic probe"
);

pub fn initialize() {
    crate::arch::trap::initialize();
    crate::println!("Gensokyo: trap handler ready (arch={})", crate::arch::NAME);
}

pub fn begin_report(reason: &str, pc: usize) {
    // A reporting fault must not recurse through formatting indefinitely.
    // This guard does not handle invalid SP, double exceptions before Rust entry,
    // or SMP. The current handler only accepts a valid kernel boot stack.
    if REPORTING.swap(true, Ordering::Relaxed) {
        crate::arch::shutdown(true);
    }
    crate::println!(
        "Gensokyo: TRAP arch={} cause={} pc={:#x}",
        crate::arch::NAME,
        reason,
        pc
    );
}

pub fn dump_registers(prefix: &str, registers: &[usize; 32]) {
    for (index, value) in registers.iter().enumerate() {
        crate::println!("  {}{:02}={:#018x}", prefix, index, value);
    }
}

pub fn finish_report() -> ! {
    crate::println!("Gensokyo: fatal exception; shutdown");
    crate::arch::shutdown(true)
}
