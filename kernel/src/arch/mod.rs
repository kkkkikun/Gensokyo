//! Architecture abstraction dispatch for `riscv64` and `loongarch64`.
//!
//! Re-exports the active target's boot, paging, timer, trap, user-context,
//! watchdog, and VirtIO platform modules behind a uniform internal interface
//! while keeping ISA-specific CSR layouts, page-table formats, and assembly
//! routines isolated inside `arch/{riscv64,loongarch64}/`.

pub(crate) mod local;
#[cfg(target_arch = "riscv64")]
mod riscv64;
#[cfg(target_arch = "riscv64")]
pub use riscv64::*;

#[cfg(target_arch = "loongarch64")]
mod loongarch64;
#[cfg(target_arch = "loongarch64")]
pub use loongarch64::*;

#[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
compile_error!("Gensokyo currently supports only riscv64 and loongarch64");

/// Poll the QEMU virt 16550 UART; caller supplies its physical MMIO base.
fn uart_put_byte(base: usize, byte: u8) {
    // SAFETY: each supported machine maps this UART, paging is off, and only the
    // boot CPU accesses it. LSR bit 5 means the transmit holding register is empty.
    unsafe {
        while ((base + 5) as *const u8).read_volatile() & 0x20 == 0 {
            core::hint::spin_loop();
        }
        (base as *mut u8).write_volatile(byte);
    }
}
