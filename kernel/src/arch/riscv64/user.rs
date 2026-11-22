//! RISC-V user-mode entry, return and unwind.
//!
//! The mode switch itself lives in assembly; this module owns the private trap
//! stack, the recorded outcome and the Rust-visible wrappers.

use core::{arch::global_asm, mem::offset_of};

use crate::user::UserEvent;

/// Owned integer user context. No field borrows the live trap frame. S-mode
/// CSRs are deliberately absent: resume reinstalls the fixed UXL64/FS-off,
/// SUM-off, non-interruptible-S policy rather than accepting privilege bits.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserContext {
    pub(crate) registers: [usize; 32],
    pub(crate) pc: usize,
}

/// Size of the dedicated trap stack.
///
/// A trap taken in user mode must not build its frame on the user stack, so the
/// kernel keeps a private stack for it.
pub const TRAP_STACK_SIZE: usize = 8192;

#[repr(align(16))]
#[allow(dead_code)]
pub struct TrapStack(pub [u8; TRAP_STACK_SIZE]);

/// Private stack for traps taken in user mode.
///
/// It lives in the kernel image, so every kernel half exposes it to the kernel
/// only (`U=0`).
#[no_mangle]
pub static mut RISCV64_TRAP_STACK: TrapStack = TrapStack([0; TRAP_STACK_SIZE]);

/// Thread pointer the kernel uses while it handles a trap.
///
/// The kernel uses no thread-local storage. `tp` is pointed at a kernel-owned
/// address so that a user value never reaches kernel code; the interrupted
/// `tp` is restored when the program continues.
#[no_mangle]
pub static mut RISCV64_KERNEL_THREAD_POINTER: usize = 0;

/// Kernel stack pointer saved by `riscv64_enter_user` for the unwind path.
#[no_mangle]
pub static mut RISCV64_USER_ENTRY_CONTEXT: usize = 0;

/// Offset of the saved kernel status inside the kernel context.
pub const CONTEXT_STATUS_OFFSET: usize = 104;
/// Offset of the saved kernel gp inside the kernel context.
pub const CONTEXT_GP_OFFSET: usize = 112;
/// Offset of the saved kernel tp inside the kernel context.
pub const CONTEXT_TP_OFFSET: usize = 120;

global_asm!(
    include_str!("user.S"),
    trap_stack_size = const TRAP_STACK_SIZE,
    context_status = const CONTEXT_STATUS_OFFSET,
    context_gp = const CONTEXT_GP_OFFSET,
    context_tp = const CONTEXT_TP_OFFSET,
    user_registers = const offset_of!(UserContext, registers),
    user_pc = const offset_of!(UserContext, pc),
);

// The user-mode entry path exists in every build, but only the user-probe
// feature reaches it in this stage.
#[allow(dead_code)]
unsafe extern "C" {
    fn riscv64_enter_user(entry: usize, stack: usize, argument: usize);
    fn riscv64_resume_user(context: *const UserContext);
    fn riscv64_unwind_to_kernel();
}

/// Enter user mode and return when the program exits or faults.
///
/// `argument` is passed to the program in its first argument register.
///
/// # Safety
/// The caller must publish a live address space and install the trusted trap
/// entry/stack and kernel continuation mappings. User PC/SP are never used as
/// S-mode pointers; invalid values produce user faults, including the SP=0 probe.
#[allow(dead_code)]
pub unsafe fn enter_user(entry: usize, stack: usize, argument: usize) -> UserEvent {
    // SAFETY: the caller guarantees the mappings above. The assembly never
    // returns through a normal call; the unwind path restores the kernel
    // context and continues after this call.
    unsafe { riscv64_enter_user(entry, stack, argument) };
    crate::user::take_outcome()
}

/// Resume an owned snapshot with all integer registers, without repeating
/// fresh-entry register initialization. The immutable context stays alive
/// across the call and is not modified by trap handling.
///
/// # Safety
/// Same active-space/trap/kernel-mapping contract as enter_user. The context
/// must describe the intended user continuation; CSR policy is fixed here.
#[allow(dead_code)]
pub unsafe fn resume_user(context: &UserContext) -> UserEvent {
    // SAFETY: context is aligned, initialized and live, and the caller keeps
    // the user/kernel mappings and trusted trap stack intact until return.
    unsafe { riscv64_resume_user(context) };
    crate::user::take_outcome()
}
