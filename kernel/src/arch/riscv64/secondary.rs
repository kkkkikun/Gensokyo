//! SBI HSM and sPI extensions on QEMU virt. See SBI v2.0, HSM
//! hart_start and IPI send_ipi. The boot CPU is supplied by OpenSBI.
use core::arch::asm;

pub fn boot_id(arg: usize) -> usize {
    arg
}

fn sbi(extension: usize, first: usize, second: usize, third: usize) -> isize {
    let error: isize;
    // SAFETY: S-mode SBI function 0; only a0/a1 are clobbered. No Rust
    // references are passed to firmware. Do not reorder memory across ecall.
    unsafe {
        asm!("ecall", inlateout("a0") first => error, inlateout("a1") second => _,
        in("a2") third, in("a6") 0usize, in("a7") extension, options(nostack))
    };
    error
}

pub fn start(id: usize, entry: usize, index: usize) -> isize {
    sbi(0x48534d, id, entry, index)
}

pub fn wake(id: usize) -> isize {
    // A single bit relative to the hardware ID also handles sparse harts.
    sbi(0x735049, 1, id, 0)
}

pub fn park() {
    // SAFETY: SIE stays globally clear. SSIE permits WFI to resume on
    // a pending software interrupt, including one sent just before WFI.
    unsafe { asm!("csrsi sie, 2", "wfi", options(nostack)) };
}

pub fn mask() {
    // SAFETY: private secondary CSRs. The early vector is masked before scheduler use.
    unsafe { asm!("csrw sie, zero", "csrci sip, 2", options(nostack)) };
}

pub fn halt() -> ! {
    // SAFETY: permanent masked park. The boot CPU owns system reset.
    unsafe { asm!("2:", "wfi", "j 2b", options(noreturn, nostack)) };
}

/// Temporary direct S-mode vector, only SSIE initially unmasked.
pub fn install(vector: usize) {
    // SAFETY: early physical boot with SIE off and no other interrupt owner.
    unsafe {
        asm!("csrw stvec, {}", "csrci sip, 2","csrwi sie, 2",in(reg) vector,options(nostack))
    };
}

pub fn timer(deadline: u64) -> bool {
    // SBI TIME, FID 0. Disarm with the maximum absolute deadline.
    if sbi(0x5449_4d45, deadline as usize, 0, 0) != 0 {
        return false;
    }
    if deadline != u64::MAX {
        // SAFETY: boot IRQ vector masks STIE before returning.
        unsafe { asm!("csrs sie, {}",in(reg) 32usize,options(nostack)) };
    }
    true
}

/// Only the register-preserving early IRQ vector may execute here.
pub fn poll_irq() {
    // SAFETY: no active Rust references to IRQ counters or private trap stack.
    unsafe {
        asm!(
            "csrsi sstatus, 2",
            "nop",
            "csrci sstatus, 2",
            options(nostack)
        )
    };
}
