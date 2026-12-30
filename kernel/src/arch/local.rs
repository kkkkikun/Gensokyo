//! Trusted CPU anchor for smp-boot. The trap stack grows down immediately
//! below the header. Kernel tp points at the header; user tp is untrusted
//! until the trap frame has recovered the saved kernel context.
use core::mem::offset_of;

#[repr(C)]
pub struct Header {
    pub index: usize,
    pub entry: usize,
    pub fp_enabled: usize,
    pub fp_source: usize,
    pub fp_trapped: usize,
    pub prmd: core::sync::atomic::AtomicUsize,
    pub ticks: usize,
    pub ipis: usize,
    pub frame: usize,
}

pub const STACK: usize = 32768;
#[cfg(feature = "smp-boot")]
pub const STRIDE: usize = STACK + 4096;
pub const SMP: usize = cfg!(feature = "smp-boot") as usize;
const _: () = assert!(offset_of!(Header, index) == 0 && size_of::<Header>() <= 4096);
const _: () = assert!(STACK == super::user::TRAP_STACK_SIZE);

#[cfg(feature = "smp-boot")]
core::arch::global_asm!(
    ".pushsection .bss.cpu_traps,\"aw\",@nobits",
    ".balign 4096",
    ".globl CPU_TRAPS",
    "CPU_TRAPS:",
    ".skip {total}",
    ".popsection",
    total=const STRIDE * gensokyo::boot::topology::LIMIT,
);

/// No reference to the whole header may survive an assembly transition.
#[cfg(feature = "smp-boot")]
#[inline(always)]
pub fn header() -> *mut Header {
    let p: *mut Header;
    // SAFETY: both physical entry paths establish tp before Rust; trap.S
    // recovers it from the privileged stack before calling kernel code.
    unsafe {
        #[cfg(target_arch = "riscv64")]
        core::arch::asm!("mv {}, tp",out(reg) p,options(nomem,nostack));
        #[cfg(target_arch = "loongarch64")]
        core::arch::asm!("move {}, $tp",out(reg) p,options(nomem,nostack));
    }
    p
}
