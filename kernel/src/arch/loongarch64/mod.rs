//! LoongArch 64 (`loongarch64-unknown-none-softfloat`, QEMU `virt`) platform module.
//!
//! Embeds the physical assembly entry (`entry.S`), exposes ACPI GED shutdown,
//! 16550 UART console output, EFI/DTB memory discovery, LA48 four-level paging
//! with software STLB refill, PLV0 trap handling with pure-assembly express
//! lanes, user context/Lazy FPU+FCC management, core timer watchdog, and
//! PCIe ECAM VirtIO-PCI block device support.

use core::arch::{asm, global_asm};

global_asm!(include_str!("entry.S"),per_cpu=const super::local::SMP,stack=const super::local::STACK);

#[cfg(any(
    feature = "block-probe",
    feature = "ext4-probe",
    feature = "ext4-file-probe",
    feature = "disk-elf"
))]
pub mod block;
pub mod boot;
pub mod paging;
#[cfg(feature = "smp-boot")]
pub mod secondary;
pub mod time;
pub mod trap;
pub mod user;
#[cfg(any(
    feature = "virtio-probe",
    feature = "block-probe",
    feature = "ext4-probe",
    feature = "ext4-file-probe",
    feature = "disk-elf"
))]
pub mod virtio;
#[cfg(feature = "disk-suite")]
pub mod watchdog;

pub const NAME: &str = "loongarch64";

pub fn put_byte(byte: u8) {
    super::uart_put_byte(0x1fe0_01e0, byte);
}

pub fn shutdown(_failed: bool) -> ! {
    // SAFETY: QEMU virt ACPI GED sleep-control register. S5 (5 << 2) plus
    // SLP_EN (1 << 5) powers the machine off. Unlike SBI, it carries no reason;
    // the smoke runner must also check the console for a panic.
    unsafe { (0x100e_001c as *mut u8).write_volatile(0x34) };
    loop {
        // SAFETY: no further work after shutdown; interrupts remain disabled.
        unsafe { asm!("idle 0", options(nomem, nostack)) };
    }
}
