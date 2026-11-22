use core::arch::{asm, global_asm};

global_asm!(include_str!("entry.S"));

pub mod boot;
pub mod paging;
pub mod trap;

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
