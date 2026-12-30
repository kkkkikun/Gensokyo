//! RISC-V 64 (`riscv64imac-unknown-none-elf`, QEMU `virt`) platform module.
//!
//! Embeds the physical assembly entry (`entry.S`), exposes SBI SRST shutdown,
//! 16550 UART console output, OpenSBI DTB boot discovery, Sv39 paging/ASID,
//! S-mode trap handling with pure-assembly express lanes, user context/Lazy
//! FPU management, timer/watchdog, and VirtIO-MMIO block device support.

use core::arch::{asm, global_asm};

global_asm!(include_str!("entry.S"),per_cpu=const super::local::SMP,stack=const super::local::STACK);

pub mod boot;
pub mod paging;
#[cfg(feature = "smp-boot")]
pub mod secondary;
pub mod time;
pub mod trap;
pub mod user;
#[cfg(feature = "disk-suite")]
pub mod watchdog;
// The memory mapped VirtIO slots of the platform. The module exists only
// together with the probe that observes them, so that a default build does
// not carry code that nothing uses.
#[cfg(feature = "virtio-probe")]
pub mod virtio;
// The VirtIO block device of the platform. The module exists only together
// with a probe that reads a sector of it.
#[cfg(any(
    feature = "block-probe",
    feature = "ext4-probe",
    feature = "ext4-file-probe",
    feature = "disk-elf"
))]
pub mod block;

pub const NAME: &str = "riscv64";

pub fn put_byte(byte: u8) {
    super::uart_put_byte(0x1000_0000, byte);
}

pub fn shutdown(failed: bool) -> ! {
    // SAFETY: SBI SRST, function 0: shutdown (type 0), with the appropriate reason.
    // The firmware owns this call; all argument/result registers are declared.
    unsafe {
        asm!(
            "ecall",
            inlateout("a0") 0usize => _,
            inlateout("a1") usize::from(failed) => _,
            in("a6") 0usize,
            in("a7") 0x5352_5354usize,
            options(nostack),
        );
    }
    loop {
        // SAFETY: interrupts stay disabled; if firmware rejects reset, park.
        unsafe { asm!("wfi", options(nomem, nostack)) };
    }
}
