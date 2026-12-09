//! RISC-V user-mode entry, return and unwind.
//!
//! The mode switch itself lives in assembly; this module owns the private trap
//! stack, the recorded outcome and the Rust-visible wrappers.

use core::{
    arch::global_asm,
    mem::{offset_of, size_of},
};

use crate::user::UserEvent;

/// RISC-V Privileged Architecture v1.12 `sstatus.UXL = 2` (64-bit U-mode).
const SSTATUS_UXL_64: usize = 2 << 32;
/// Mask for `sstatus.FS` (bits 14:13, RISC-V Privileged Spec v1.12).
pub(super) const SSTATUS_FS_MASK: usize = 0b11 << 13;
/// `sstatus.FS = Initial` (`01`), enabling FPU from clean zero state.
pub(super) const SSTATUS_FS_INITIAL: usize = 0b01 << 13;
/// `sstatus.FS = Clean` (`10`), matching a restored user FP snapshot.
pub(super) const SSTATUS_FS_CLEAN: usize = 0b10 << 13;
/// `sstatus.FS = Dirty` (`11`), used to enable FPU before scrubbing registers.
pub(super) const SSTATUS_FS_DIRTY: usize = 0b11 << 13;
/// Fixed U-mode entry policy: UXL64, SPP=0, SIE/SPIE/SUM=0, FS=Initial.
const USER_SSTATUS_INITIAL: usize = SSTATUS_UXL_64 | SSTATUS_FS_INITIAL;
/// Fixed U-mode resume policy: UXL64, SPP=0, SIE/SPIE/SUM=0, FS=Clean.
const USER_SSTATUS_CLEAN: usize = SSTATUS_UXL_64 | SSTATUS_FS_CLEAN;

/// Owned user integer and floating-point context. No field borrows the live
/// trap frame. S-mode CSRs are deliberately absent: resume reinstalls the fixed
/// UXL64/FS-enabled, SUM-off, non-interruptible-S policy rather than accepting
/// privilege bits.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserContext {
    pub(crate) registers: [usize; 32],
    pub(crate) fregisters: [u64; 32],
    pub(crate) pc: usize,
    pub(crate) fcsr: usize,
}

impl UserContext {
    /// Construct a fresh zeroed user context starting at `entry` with user stack `stack`.
    #[allow(dead_code)]
    pub fn fresh(entry: usize, stack: usize) -> Self {
        let mut registers = [0; 32];
        registers[2] = stack;
        Self {
            registers,
            fregisters: [0; 32],
            pc: entry,
            fcsr: 0,
        }
    }

    /// Read the user stack pointer (`x2` on RISC-V).
    pub const fn stack_pointer(&self) -> usize {
        self.registers[2]
    }

    /// Set the user stack pointer (`x2` on RISC-V).
    #[allow(dead_code)]
    pub fn set_stack_pointer(&mut self, sp: usize) {
        self.registers[2] = sp;
    }

    /// Read the user thread pointer (`tp` / `x4` on RISC-V).
    #[allow(dead_code)]
    pub const fn tls(&self) -> usize {
        self.registers[4]
    }

    /// Set the user thread pointer (`tp` / `x4` on RISC-V).
    #[allow(dead_code)]
    pub fn set_tls(&mut self, tls: usize) {
        self.registers[4] = tls;
    }

    /// Read the syscall number register (`a7` / `x17` on RISC-V).
    pub const fn syscall_number(&self) -> usize {
        self.registers[17]
    }

    /// Set the syscall return value register (`a0` / `x10` on RISC-V).
    pub fn set_return(&mut self, value: usize) {
        self.registers[10] = value;
    }
}

/// Read the kernel's reserved global and thread pointer registers (`gp`, `tp`)
/// to verify a user slice did not disturb kernel register invariants.
pub fn kernel_call_environment() -> (usize, usize) {
    let mut gp: usize;
    let mut tp: usize;
    // SAFETY: reading general-purpose registers has no side effect.
    unsafe {
        core::arch::asm!("mv {0}, gp", out(reg) gp, options(nomem, nostack));
        core::arch::asm!("mv {0}, tp", out(reg) tp, options(nomem, nostack));
    }
    (gp, tp)
}

const _: () = assert!(offset_of!(UserContext, registers) == 0);
const _: () = assert!(offset_of!(UserContext, fregisters) == 32 * 8);
const _: () = assert!(offset_of!(UserContext, pc) == 64 * 8);
const _: () = assert!(offset_of!(UserContext, fcsr) == 65 * 8);
const _: () = assert!(size_of::<UserContext>() == 66 * 8);

/// Size of the dedicated trap stack.
///
/// A trap taken in user mode must not build its frame on the user stack, so the
/// kernel keeps a private stack for it. Sized at 16 KiB to cover the full
/// integer/FP `TrapFrame` and unoptimized debug syscall/event frames.
pub const TRAP_STACK_SIZE: usize = 32768;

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
    user_fregisters = const offset_of!(UserContext, fregisters),
    user_pc = const offset_of!(UserContext, pc),
    user_fcsr = const offset_of!(UserContext, fcsr),
    user_sstatus_initial = const USER_SSTATUS_INITIAL,
    user_sstatus_clean = const USER_SSTATUS_CLEAN,
    sstatus_fs_dirty = const SSTATUS_FS_DIRTY,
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
    crate::cpu::user();
    unsafe { riscv64_enter_user(entry, stack, argument) };
    crate::user::take_outcome()
}

/// Resume an owned snapshot with all integer and floating-point registers,
/// without repeating fresh-entry register initialization. The immutable context
/// stays alive across the call and is not modified by trap handling.
///
/// # Safety
/// Same active-space/trap/kernel-mapping contract as enter_user. The context
/// must describe the intended user continuation; CSR policy is fixed here.
#[allow(dead_code)]
pub unsafe fn resume_user(context: &UserContext) -> UserEvent {
    // SAFETY: context is aligned, initialized and live, and the caller keeps
    // the user/kernel mappings and trusted trap stack intact until return.
    crate::cpu::user();
    unsafe { riscv64_resume_user(context) };
    crate::user::take_outcome()
}
