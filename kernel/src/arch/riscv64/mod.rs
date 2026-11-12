use core::arch::{asm, global_asm};

global_asm!(include_str!("entry.S"));

pub mod boot;
pub mod trap;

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
