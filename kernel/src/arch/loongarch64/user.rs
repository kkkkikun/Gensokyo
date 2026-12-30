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
pub(crate) const USER_PRMD: usize = 3;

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
#[cfg(not(feature = "smp-boot"))]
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
    /// `0` when the thread has not yet touched FP (all FP state is architectural
    /// zero); `1` when `fregisters`/`fcsr`/`fcc` hold live user FP state.
    pub(crate) fp_enabled: usize,
}

const _: () = assert!(offset_of!(UserContext, registers) == 0);
const _: () = assert!(offset_of!(UserContext, fregisters) == 32 * 8);
const _: () = assert!(offset_of!(UserContext, pc) == 64 * 8);
const _: () = assert!(offset_of!(UserContext, fcsr) == 65 * 8);
const _: () = assert!(offset_of!(UserContext, fcc) == 66 * 8);
const _: () = assert!(offset_of!(UserContext, fp_enabled) == 67 * 8);
const _: () = assert!(size_of::<UserContext>() == 68 * 8);

impl UserContext {
    /// Zeroed context used for static fallback storage and in-place initialization.
    pub const ZERO: Self = Self {
        registers: [0; 32],
        fregisters: [0; 32],
        pc: 0,
        fcsr: 0,
        fcc: 0,
        fp_enabled: 0,
    };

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
            fp_enabled: 0,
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
#[cfg(not(feature = "smp-boot"))]
pub struct TrapStack(pub [u8; TRAP_STACK_SIZE]);

/// Private kernel stack for traps taken in PLV3 user mode.
#[used]
#[no_mangle]
#[cfg(not(feature = "smp-boot"))]
pub static mut LOONGARCH64_TRAP_STACK: TrapStack = TrapStack([0; TRAP_STACK_SIZE]);

/// Saved kernel continuation `$sp` captured by `save_kernel_context` for unwind.
#[used]
#[no_mangle]
#[cfg(not(feature = "smp-boot"))]
pub static mut LOONGARCH64_USER_ENTRY_CONTEXT: usize = 0;

/// Non-zero while the active PLV3 slice has loaded live scalar FP state
/// (`CSR_EUEN.FPE = 1`) that must be saved on `TERMINATE` and scrubbed on unwind.
/// Written by `global_asm!` (`user.S`); all Rust accesses must be volatile under fat LTO.
#[used]
#[no_mangle]
#[cfg(not(feature = "smp-boot"))]
pub static mut LOONGARCH64_USER_FP_ENABLED: usize = 0;

/// Live pointer to the immutable `UserContext` backing the current
/// `loongarch64_resume_user` slice (`0` during `enter_user` or outside a slice).
/// Written by `global_asm!` (`user.S`); all Rust accesses must be volatile under fat LTO.
#[used]
#[no_mangle]
#[cfg(not(feature = "smp-boot"))]
pub static mut LOONGARCH64_USER_FP_SOURCE: usize = 0;

/// Offset of saved kernel `CRMD` inside the 128-byte continuation frame.
pub const CONTEXT_CRMD_OFFSET: usize = 88;
/// Offset of saved kernel `$r21` inside the 128-byte continuation frame.
pub const CONTEXT_R21_OFFSET: usize = 96;
/// Offset of saved kernel `$tp` (`$r2`) inside the 128-byte continuation frame.
pub const CONTEXT_TP_OFFSET: usize = 104;

global_asm!(
    include_str!("user.S"),
    per_cpu=const super::super::local::SMP,
    cpu_entry=const core::mem::offset_of!(super::super::local::Header,entry),
    cpu_prmd=const core::mem::offset_of!(super::super::local::Header,prmd),
    cpu_fp_enabled=const core::mem::offset_of!(super::super::local::Header,fp_enabled),
    cpu_fp_source=const core::mem::offset_of!(super::super::local::Header,fp_source),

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
    fn loongarch64_init_user_fp();
    fn loongarch64_restore_user_fp(context: *const UserContext);
    fn loongarch64_save_user_fp(fregisters: *mut u64, fcsr: *mut usize, fcc: *mut usize);
}

/// Read whether the active PLV3 slice has loaded hardware scalar FP.
#[inline]
pub(super) fn user_fp_enabled() -> bool {
    // SAFETY: sole hart in PLV0 with interrupts disabled; volatile load sees
    // stores performed by `global_asm!` (`user.S`) under fat LTO.
    unsafe { fp_enabled().read_volatile() != 0 }
}

/// Lazily activate scalar FP on the slice's first `FPD` trap: restores saved
/// FP state from `LOONGARCH64_USER_FP_SOURCE` when `fp_enabled != 0`, or
/// zeroes hardware FP registers for a fresh FP user.
///
/// # Safety
/// Sole hart in PLV0 with interrupts disabled while handling a PLV3 `FPD` trap.
/// Returns `true` iff both hardware FP (`EUEN.FPE == 0`) and the live saved
/// `UserContext` have zero/unused FP state, allowing zero-unwind in-trap signal
/// delivery/return without saving or restoring FP registers.
/// Capture a zero-copy reference to the active slice's scalar FP state for
/// in-trap signal delivery and `rt_sigreturn` verification.
///
/// When hardware FP is active (`EUEN.FPE == 1`) and `LOONGARCH64_USER_FP_SOURCE`
/// points to the live in-place `UserContext`, saves hardware FP directly into
/// that context and leaves `EUEN.FPE = 0` (`LOONGARCH64_USER_FP_ENABLED = 0`),
/// so subsequent integer signal cycles perform zero hardware FP saves.
///
/// # Safety
/// Sole hart in PLV0 with interrupts disabled while handling a PLV3 trap.
/// Inline fast check for inactive scalar FP state (`!EUEN.FPE && fp_enabled == 0`)
/// before falling back to the out-of-line [`capture_trap_fp`] save path.
///
/// # Safety
/// Sole hart in PLV0 with interrupts disabled while handling a PLV3 trap.
#[inline(always)]
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn capture_trap_fp_fast() -> crate::signal_frame::TrapFpRef {
    if !user_fp_enabled() {
        let src = unsafe { fp_source().read_volatile() } as *const UserContext;
        if src.is_null() {
            return crate::signal_frame::TrapFpRef::ZERO;
        }
        let saved = unsafe { &*src };
        if saved.fp_enabled == 0 {
            return crate::signal_frame::TrapFpRef::ZERO;
        }
        return crate::signal_frame::TrapFpRef {
            fregisters: &saved.fregisters,
            fcsr: saved.fcsr,
            fcc: saved.fcc,
            active: true,
        };
    }
    unsafe { capture_trap_fp() }
}

#[inline(never)]
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
/// Capture live or parked scalar FP/FCC state for in-trap signal delivery.
///
/// # Safety
/// Sole hart in PLV0 with interrupts disabled while handling a PLV3 trap;
/// `LOONGARCH64_USER_FP_SOURCE` must be null or point to the active thread's
/// live `UserContext` for the duration of the returned reference.
pub(super) unsafe fn capture_trap_fp() -> crate::signal_frame::TrapFpRef {
    let src = unsafe { fp_source().read_volatile() } as *mut UserContext;
    if user_fp_enabled() && !src.is_null() {
        unsafe {
            loongarch64_save_user_fp(
                core::ptr::addr_of_mut!((*src).fregisters).cast::<u64>(),
                core::ptr::addr_of_mut!((*src).fcsr),
                core::ptr::addr_of_mut!((*src).fcc),
            );
            (*src).fp_enabled = 1;
            fp_enabled().write_volatile(0);
        }
        let saved = unsafe { &*src };
        return crate::signal_frame::TrapFpRef {
            fregisters: &saved.fregisters,
            fcsr: saved.fcsr,
            fcc: saved.fcc,
            active: true,
        };
    }
    if !src.is_null() {
        let saved = unsafe { &*src };
        if saved.fp_enabled != 0 {
            return crate::signal_frame::TrapFpRef {
                fregisters: &saved.fregisters,
                fcsr: saved.fcsr,
                fcc: saved.fcc,
                active: true,
            };
        }
    }
    crate::signal_frame::TrapFpRef::ZERO
}

/// Park active hardware scalar FP state into the outgoing thread's `UserContext`
/// and leave `EUEN.FPE = 0` before an in-trap direct context switch so the
/// incoming peer restores its own FP lazily only if it executes an FP instruction.
///
/// # Safety
/// Sole hart in PLV0 with interrupts disabled while handling a PLV3 trap;
/// `LOONGARCH64_USER_FP_SOURCE` must still point to the outgoing thread's `UserContext`.
#[inline]
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn park_user_fp_for_switch() {
    if !user_fp_enabled() {
        return;
    }
    let src = unsafe { fp_source().read_volatile() } as *mut UserContext;
    if !src.is_null() {
        unsafe {
            loongarch64_save_user_fp(
                core::ptr::addr_of_mut!((*src).fregisters).cast::<u64>(),
                core::ptr::addr_of_mut!((*src).fcsr),
                core::ptr::addr_of_mut!((*src).fcc),
            );
            (*src).fp_enabled = 1;
            fp_enabled().write_volatile(0);
        }
    }
}

/// Switch hardware scalar FP ownership from the outgoing thread
/// (`LOONGARCH64_USER_FP_SOURCE`) to incoming sibling `next` during an in-trap
/// direct futex switch.
///
/// Saves outgoing FP if active (`EUEN.FPE == 1`), updates `LOONGARCH64_USER_FP_SOURCE`
/// to `next`, and eagerly restores `next`'s FP (re-enabling `EUEN.FPE = 1`) when
/// `(*next).fp_enabled != 0` so glibc `start_thread`/`_setjmp` incurs zero FPD
/// traps while integer threads (`fp_enabled == 0`) remain `EUEN.FPE = 0`.
///
/// # Safety
/// Sole hart in PLV0 with interrupts disabled while handling a PLV3 trap;
/// `next` points to the incoming thread's live `UserContext`.
#[inline]
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn switch_user_fp_for_switch(next: *const UserContext) {
    if user_fp_enabled() {
        let src = unsafe { fp_source().read_volatile() } as *mut UserContext;
        if !src.is_null() {
            unsafe {
                loongarch64_save_user_fp(
                    core::ptr::addr_of_mut!((*src).fregisters).cast::<u64>(),
                    core::ptr::addr_of_mut!((*src).fcsr),
                    core::ptr::addr_of_mut!((*src).fcc),
                );
                (*src).fp_enabled = 1;
            }
        }
    }
    unsafe {
        fp_source().write_volatile(next as usize);
    }
    if !next.is_null() && unsafe { (*next).fp_enabled != 0 } {
        unsafe { loongarch64_restore_user_fp(next) };
    } else {
        unsafe { fp_enabled().write_volatile(0) };
    }
}

/// Snapshot the running parent's active hardware scalar FP registers into its
/// `UserContext` before an in-trap `clone(CLONE_THREAD)` so the child inherits
/// exact FP state while keeping `EUEN.FPE = 1` live for the returning parent.
///
/// # Safety
/// Sole hart in PLV0 with interrupts disabled while handling a PLV3 trap.
#[inline]
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn save_user_fp_for_clone() {
    if user_fp_enabled() {
        let src = unsafe { fp_source().read_volatile() } as *mut UserContext;
        if !src.is_null() {
            unsafe {
                loongarch64_save_user_fp(
                    core::ptr::addr_of_mut!((*src).fregisters).cast::<u64>(),
                    core::ptr::addr_of_mut!((*src).fcsr),
                    core::ptr::addr_of_mut!((*src).fcc),
                );
                (*src).fp_enabled = 1;
                // Re-enable `EUEN.FPE = 1`: hardware FP regs still hold the
                // parent's exact values, avoiding an immediate FPD trap on return.
                core::arch::asm!("li.d $t0, 1", "csrwr $t0, 0x2", out("$t0") _, options(nostack));
            }
        }
    }
}

/// Transfer live hardware FP ownership from the parent to a newly spawned
/// same-process child during a child-runs-first in-trap `clone3` handoff.
///
/// # Safety
/// Sole hart in PLV0 with interrupts disabled inside a PLV3 trap immediately
/// after [`save_user_fp_for_clone`] saved the parent's FP state and copied it
/// into `next`. Hardware FP registers already hold the child's exact values.
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn set_user_fp_source_for_clone(next: *const UserContext) {
    // SAFETY: sole hart with CRMD.IE=0; volatile write synchronizes with `user.S`.
    unsafe {
        fp_source().write_volatile(next as usize);
    }
}

/// Discard the dying thread's hardware scalar FP ownership (without reading or
/// writing the already-dropped `LOONGARCH64_USER_FP_SOURCE`) and switch to
/// incoming sibling `next` during an in-trap `exit(93)` handoff.
///
/// # Safety
/// Sole hart in PLV0 with interrupts disabled while handling a PLV3 trap;
/// `next` points to the incoming sibling thread's live `UserContext`.
#[inline]
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn discard_user_fp_for_exit(next: *const UserContext) {
    unsafe {
        fp_source().write_volatile(next as usize);
    }
    if !next.is_null() && unsafe { (*next).fp_enabled != 0 } {
        unsafe { loongarch64_restore_user_fp(next) };
    } else if user_fp_enabled() {
        unsafe {
            core::arch::asm!("csrwr $zero, 0x2", options(nostack));
            fp_enabled().write_volatile(0);
        }
    }
}

/// Lazily activate PLV3 hardware scalar FP (`EUEN.FPE = 1`) on first FP fault,
/// restoring from `LOONGARCH64_USER_FP_SOURCE` if previously enabled or
/// zero-initializing registers otherwise.
///
/// # Safety
/// Sole hart in PLV0 with interrupts disabled while handling a PLV3 FPD trap;
/// `LOONGARCH64_USER_FP_SOURCE` must be null or point to a valid `UserContext`.
pub(super) unsafe fn activate_user_fp() {
    let src = unsafe { fp_source().read_volatile() } as *const UserContext;
    if !src.is_null() && unsafe { (*src).fp_enabled != 0 } {
        unsafe { loongarch64_restore_user_fp(src) };
    } else {
        unsafe { loongarch64_init_user_fp() };
    }
}

/// Save the active slice's scalar FP state directly into `dst` without copying
/// 256 bytes of `fregisters` when `dst` is already the live in-place context
/// (`LOONGARCH64_USER_FP_SOURCE == dst`) and FP was not activated this slice.
///
/// # Safety
/// Sole hart in PLV0 with interrupts disabled while handling a PLV3 trap.
/// `dst` must point to valid, aligned, exclusively writable `UserContext` memory.
pub(super) unsafe fn snapshot_user_fp_in_place(dst: *mut UserContext) {
    if user_fp_enabled() {
        unsafe {
            loongarch64_save_user_fp(
                core::ptr::addr_of_mut!((*dst).fregisters).cast::<u64>(),
                core::ptr::addr_of_mut!((*dst).fcsr),
                core::ptr::addr_of_mut!((*dst).fcc),
            );
            (*dst).fp_enabled = 1;
        }
        return;
    }
    let src = unsafe { fp_source().read_volatile() } as *const UserContext;
    if core::ptr::eq(src, dst) {
        // In-place fast path: `dst` already holds any saved FP state and `fp_enabled`.
        return;
    }
    if !src.is_null() {
        let saved_en = unsafe { (*src).fp_enabled };
        if saved_en != 0 {
            unsafe {
                (*dst).fregisters = (*src).fregisters;
                (*dst).fcsr = (*src).fcsr;
                (*dst).fcc = (*src).fcc;
                (*dst).fp_enabled = 1;
            }
            return;
        }
    }
    unsafe { (*dst).fp_enabled = 0 };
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
/// Takes a raw pointer so trap-exit in-place saving never aliases a Rust ref.
///
/// # Safety
/// Same active-space/trap/kernel-mapping contract as [`enter_user`]; `context`
/// must remain aligned, initialized, and live for the duration of the call.
#[allow(dead_code)]
pub unsafe fn resume_user(context: *const UserContext) -> UserEvent {
    crate::cpu::user();
    // SAFETY: `context` points to live kernel storage and the caller maintains
    // active mappings until return.
    unsafe { loongarch64_resume_user(context) };
    crate::user::take_outcome()
}

#[inline(always)]
pub(super) fn fp_source() -> *mut usize {
    #[cfg(not(feature = "smp-boot"))]
    {
        core::ptr::addr_of_mut!(LOONGARCH64_USER_FP_SOURCE)
    }
    #[cfg(feature = "smp-boot")]
    // SAFETY: project only the aligned field of this CPU's permanent header.
    unsafe {
        core::ptr::addr_of_mut!((*super::super::local::header()).fp_source)
    }
}

#[inline(always)]
pub(super) fn fp_enabled() -> *mut usize {
    #[cfg(not(feature = "smp-boot"))]
    {
        core::ptr::addr_of_mut!(LOONGARCH64_USER_FP_ENABLED)
    }
    #[cfg(feature = "smp-boot")]
    // SAFETY: project only the aligned field of this CPU's permanent header.
    unsafe {
        core::ptr::addr_of_mut!((*super::super::local::header()).fp_enabled)
    }
}

#[inline(always)]
#[cfg(any(feature = "disk-suite", feature = "user-probe"))]
pub(super) fn trap_base() -> usize {
    #[cfg(not(feature = "smp-boot"))]
    {
        core::ptr::addr_of!(LOONGARCH64_TRAP_STACK) as usize
    }
    #[cfg(feature = "smp-boot")]
    {
        super::super::local::header() as usize - TRAP_STACK_SIZE
    }
}

#[cfg(feature = "disk-suite")]
pub(super) fn prmd() -> &'static AtomicUsize {
    #[cfg(not(feature = "smp-boot"))]
    {
        &LOONGARCH64_USER_PRMD
    }
    #[cfg(feature = "smp-boot")]
    // SAFETY: permanent, aligned atomic. Only this CPU writes with interrupts masked.
    unsafe {
        &(*super::super::local::header()).prmd
    }
}
