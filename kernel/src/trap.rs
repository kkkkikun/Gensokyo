//! Fatal kernel exception reporting. No exception return or userspace entry yet.

use core::sync::atomic::{AtomicBool, Ordering};

static REPORTING: AtomicBool = AtomicBool::new(false);

#[cfg(any(
    all(feature = "boot-panic", feature = "trap-illegal"),
    all(feature = "boot-panic", feature = "trap-breakpoint"),
    all(feature = "trap-illegal", feature = "trap-breakpoint")
))]
compile_error!("select only one of boot-panic, trap-illegal and trap-breakpoint");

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
