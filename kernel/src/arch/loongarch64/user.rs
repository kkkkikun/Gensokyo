//! LoongArch64 PLV3 user-mode entry, resume, and kernel unwind.
//!
//! Kernel builds keep `loongarch64-unknown-none-softfloat` (`CSR_EUEN = 0` in
//! PLV0). Stage 3 enables hardware scalar floating-point (`CSR_EUEN.FPE = 1`,
//! with `SXE = 0` and `ASXE = 0`) for PLV3 user contexts, eagerly zeroing,
//! saving, restoring, fork-inheriting, and unwinding `$f0..$f31` plus `$fcsr0` and all eight independent `$fcc` condition bits.

use core::{
    arch::global_asm,
    mem::{align_of, offset_of, size_of},
    sync::atomic::AtomicUsize,
};

use crate::user::UserEvent;

/// Fixed PLV3 entry/resume policy written to `CSR_PRMD (0x1)`:
/// `PPLV = 3` (PLV3 user mode), `PIE = 0` (interrupts disabled), `PWE = 0`.
/// Checked against LoongArch Reference Manual Vol. 1 Section 7.4 (`PRMD`).
pub(super) const USER_PRMD: usize = 3;

/// `CSR_PRMD.PIE` (`1 << 2`), set in `LOONGARCH64_USER_PRMD` only while a
/// timed run owns the architectural timer (`TI`) watchdog. PLV0 `CRMD.IE` stays `0`.
#[cfg(feature = "disk-suite")]
pub(super) const PRMD_PIE: usize = 1 << 2;

/// `CSR_EUEN (0x2)` scalar floating-point enable (`FPE = 1`, `SXE = 0`, `ASXE = 0`).
pub(super) const CSR_EUEN_FPE: usize = 1;

/// Dynamic `CSR_PRMD` value installed on PLV3 entry/resume. Remains `USER_PRMD`
/// (`3`) whenever no single-owner timer watchdog is armed, and temporarily
/// enables `PRMD.PIE` (`7`) only while `watchdog::Budget` is active.
#[no_mangle]
pub static LOONGARCH64_USER_PRMD: AtomicUsize = AtomicUsize::new(USER_PRMD);

const _: () = assert!(size_of::<AtomicUsize>() == size_of::<usize>());
const _: () = assert!(align_of::<AtomicUsize>() == align_of::<usize>());

/// Owned LoongArch64 user integer and scalar FP context. No field borrows the
/// live trap frame. `PRMD`/`CRMD`/`EUEN` are deliberately omitted so resume always
/// enforces fixed `PLV3`, `EUEN.FPE=1` (`SXE`/`ASXE=0`), and watchdog-controlled
/// `PIE` policy.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserContext {
    pub(crate) registers: [usize; 32],
    pub(crate) fregisters: [u64; 32],
    pub(crate) pc: usize,
    pub(crate) fcsr: usize,
    /// FCC0..FCC7 packed into bits 0..7; remaining bits are always zero.
    pub(crate) fcc: usize,
}

const _: () = assert!(offset_of!(UserContext, registers) == 0);
const _: () = assert!(offset_of!(UserContext, fregisters) == 32 * 8);
const _: () = assert!(offset_of!(UserContext, pc) == 64 * 8);
const _: () = assert!(offset_of!(UserContext, fcsr) == 65 * 8);
const _: () = assert!(offset_of!(UserContext, fcc) == 66 * 8);
const _: () = assert!(size_of::<UserContext>() == 67 * 8);

impl UserContext {
    /// Construct a fresh zeroed user context starting at `entry` with user stack `stack`.
    #[allow(dead_code)]
    pub fn fresh(entry: usize, stack: usize) -> Self {
        let mut registers = [0; 32];
        registers[3] = stack;
        Self {
            registers,
            fregisters: [0; 32],
            pc: entry,
            fcsr: 0,
            fcc: 0,
        }
    }

    /// Read the user stack pointer (`$sp` / `$r3` on LoongArch64).
    pub const fn stack_pointer(&self) -> usize {
        self.registers[3]
    }

    /// Set the user stack pointer (`$sp` / `$r3` on LoongArch64).
    #[allow(dead_code)]
    pub fn set_stack_pointer(&mut self, sp: usize) {
        self.registers[3] = sp;
    }

    /// Read the user thread pointer (`$tp` / `$r2` on LoongArch64).
    #[allow(dead_code)]
    pub const fn tls(&self) -> usize {
        self.registers[2]
    }

    /// Set the user thread pointer (`$tp` / `$r2` on LoongArch64).
    #[allow(dead_code)]
    pub fn set_tls(&mut self, tls: usize) {
        self.registers[2] = tls;
    }

    /// Read the syscall number register (`$a7` / `$r11` on LoongArch64).
    pub const fn syscall_number(&self) -> usize {
        self.registers[11]
    }

    /// Set the syscall return value register (`$a0` / `$r4` on LoongArch64).
    pub fn set_return(&mut self, value: usize) {
        self.registers[4] = value;
    }
}

/// Read the kernel's reserved ABI registers (`$r21` and `$tp` / `$r2`) to
/// verify a user slice did not disturb the kernel call environment.
pub fn kernel_call_environment() -> (usize, usize) {
    let r21: usize;
    let tp: usize;
    // SAFETY: reading GPRs has no side effect and leaves state unmodified.
    unsafe {
        core::arch::asm!("move {0}, $r21", out(reg) r21, options(nomem, nostack));
        core::arch::asm!("move {0}, $tp", out(reg) tp, options(nomem, nostack));
    }
    (r21, tp)
}

/// Size of the dedicated trap stack used when trapping out of PLV3 user mode.
pub const TRAP_STACK_SIZE: usize = 32768;

#[repr(align(16))]
#[allow(dead_code)]
pub struct TrapStack(pub [u8; TRAP_STACK_SIZE]);

/// Private kernel stack for traps taken in PLV3 user mode.
#[no_mangle]
pub static mut LOONGARCH64_TRAP_STACK: TrapStack = TrapStack([0; TRAP_STACK_SIZE]);

/// Saved kernel continuation `$sp` captured by `save_kernel_context` for unwind.
#[no_mangle]
pub static mut LOONGARCH64_USER_ENTRY_CONTEXT: usize = 0;

/// Offset of saved kernel `CRMD` inside the 128-byte continuation frame.
pub const CONTEXT_CRMD_OFFSET: usize = 88;
/// Offset of saved kernel `$r21` inside the 128-byte continuation frame.
pub const CONTEXT_R21_OFFSET: usize = 96;
/// Offset of saved kernel `$tp` (`$r2`) inside the 128-byte continuation frame.
pub const CONTEXT_TP_OFFSET: usize = 104;

global_asm!(
    include_str!("user.S"),
    trap_stack_size = const TRAP_STACK_SIZE,
    context_crmd = const CONTEXT_CRMD_OFFSET,
    context_r21 = const CONTEXT_R21_OFFSET,
    context_tp = const CONTEXT_TP_OFFSET,
    user_registers = const offset_of!(UserContext, registers),
    user_fregisters = const offset_of!(UserContext, fregisters),
    user_pc = const offset_of!(UserContext, pc),
    user_fcsr = const offset_of!(UserContext, fcsr),
    user_fcc = const offset_of!(UserContext, fcc),
    euen_fpe = const CSR_EUEN_FPE,
);

#[allow(dead_code)]
unsafe extern "C" {
    fn loongarch64_enter_user(entry: usize, stack: usize, argument: usize);
    fn loongarch64_resume_user(context: *const UserContext);
    fn loongarch64_unwind_to_kernel();
}

/// Enter PLV3 user mode at `entry` with stack `stack` and return on slice end.
///
/// # Safety
/// Caller must activate a complete address space sharing the kernel mappings
/// (`U=0`) covering all kernel code/stacks and install `EENTRY`/`TLBRENTRY`.
/// Single-hart, interrupts disabled. User `entry`/`stack` are never dereferenced
/// in PLV0.
#[allow(dead_code)]
pub unsafe fn enter_user(entry: usize, stack: usize, argument: usize) -> UserEvent {
    crate::cpu::user();
    // SAFETY: caller upholds live mapping and trap-entry invariants; unwind
    // restores the kernel continuation frame after recording `USER_OUTCOME`.
    unsafe { loongarch64_enter_user(entry, stack, argument) };
    crate::user::take_outcome()
}

/// Resume an owned `UserContext` snapshot at PLV3 without clearing GPRs to zero.
///
/// # Safety
/// Same active-space/trap/kernel-mapping contract as [`enter_user`]; `context`
/// must remain aligned, initialized, and live for the duration of the call.
#[allow(dead_code)]
pub unsafe fn resume_user(context: &UserContext) -> UserEvent {
    crate::cpu::user();
    // SAFETY: `context` points to live immutable kernel storage and the caller
    // maintains active mappings until return.
    unsafe { loongarch64_resume_user(context) };
    crate::user::take_outcome()
}
