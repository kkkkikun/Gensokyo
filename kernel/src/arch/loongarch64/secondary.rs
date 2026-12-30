//! QEMU 10.0.2 virt direct ELF boot only. Register layout from
//! hw/loongarch/boot.c and hw/intc/loongson_ipi_common.c (see references).
use core::arch::asm;

pub fn boot_id(_: usize) -> usize {
    let id: usize;
    // SAFETY: CPUID is a local read-only CSR, core ID in bits 8:0.
    unsafe { asm!("csrrd {}, 0x20",out(reg) id, options(nostack,nomem)) };
    id & 0x1ff
}

fn send(id: usize, offset: usize, word: usize) {
    // MAIL_SEND: blocking bit 31, target ID from bit 16, byte offset
    // in bits 4:2, high word contains the payload for that mailbox lane.
    let data = (word << 32) | (1 << 31) | (id << 16) | offset;
    // SAFETY: PLV0 on virt, single sender, checked target, fixed IOCSR.
    unsafe { asm!("iocsrwr.d {}, {}",in(reg) data,in(reg) 0x1048usize,options(nostack)) };
}

pub fn start(id: usize, entry: usize, index: usize) -> isize {
    if id >= 256 || entry as u32 == 0 {
        return -1;
    }
    send(id, 8, index);
    send(id, 4, entry >> 32);
    // The ROM polls the low word, so publish it last.
    send(id, 0, entry);
    wake(id)
}

pub fn wake(id: usize) -> isize {
    let target = (1usize << 31) | (id << 16);
    // SAFETY: order RAM/mailbox publication before IOCSR IPI_SEND
    // (0x1040), action zero. Only the primary sends to started cores.
    unsafe {
        asm!("dbar 0","iocsrwr.w {}, {}",in(reg) target,in(reg) 0x1040usize,options(nostack))
    };
    0
}

pub fn park() {
    // SAFETY: ECFG.LIE bit 12 enables local IPI wakeup only. CRMD.IE
    // stays zero, so no interrupt handler uses the global trap stack.
    unsafe { asm!("csrwr {}, 4","idle 0",inout(reg) 4096usize=>_, options(nostack)) };
}

pub fn mask() {
    // SAFETY: local ECFG and CORE_CLEAR, clear IPI action 0 before halt.
    unsafe {
        asm!("csrwr $zero, 4","iocsrwr.w {}, {}",in(reg) 1usize,in(reg) 0x100cusize,options(nostack))
    };
}

pub fn halt() -> ! {
    // SAFETY: the private stack remains reserved until system reset.
    unsafe { asm!("2:", "idle 0", "b 2b", options(noreturn, nostack)) };
}

pub fn install(vector: usize) {
    // SAFETY: early PLV0, IE off. EENTRY is page aligned. ECFG.VS=0,
    // LIE[11:12] enables local timer and mailbox IPIs only.
    // The primary skips the secondary ROM, so it also needs CORE_EN
    // (IOCSR 0x1004) action zero unmasked to receive replies.
    unsafe {
        asm!("iocsrwr.w {}, {}", "dbar 0", in(reg) 1usize, in(reg) 0x1004usize, options(nostack));
        asm!("csrwr {}, 0xc","csrwr {}, 4",inout(reg) vector=>_,inout(reg) 0x1800usize=>_,options(nostack))
    };
}

pub fn timer(deadline: u64) -> bool {
    let conf = if deadline == u64::MAX {
        0
    } else {
        (deadline.saturating_sub(super::time::ticks()).max(16) & !3) | 1
    };
    // SAFETY: local one-shot TCFG.EN=1, PERIODIC=0. No watchdog owner.
    unsafe { asm!("csrwr {}, 0x41",inout(reg) conf as usize=>_,options(nostack)) };
    true
}

pub fn poll_irq() {
    // SAFETY: only toggle CRMD.IE (bit 2); the dedicated PLV0 handler
    // restores its scratch registers and never calls Rust.
    unsafe {
        asm!("csrxchg {v}, {mask}, 0","nop","csrxchg $zero, {mask}, 0",
        v=inout(reg) 4usize=>_,mask=in(reg) 4usize,options(nostack))
    };
}
