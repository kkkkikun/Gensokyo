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
/// Fixed U-mode entry/resume policy with FPU disabled (on-demand lazy FPU):
/// UXL64, SPP=0, SIE/SPIE/SUM=0, FS=Off.
const USER_SSTATUS_OFF: usize = SSTATUS_UXL_64;
/// Fixed U-mode resume policy for hot FP contexts: UXL64, SPP=0, SIE/SPIE/SUM=0,
/// FS=Clean.
const USER_SSTATUS_CLEAN: usize = SSTATUS_UXL_64 | SSTATUS_FS_CLEAN;

/// Owned user integer and floating-point context. No field borrows the live
/// trap frame. S-mode CSRs are deliberately absent: resume reinstalls the fixed
/// UXL64, SUM-off, non-interruptible-S policy rather than accepting privilege
/// bits, and lazily activates FS only when `fp_enabled != 0`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserContext {
    pub(crate) registers: [usize; 32],
    pub(crate) fregisters: [u64; 32],
    pub(crate) pc: usize,
    pub(crate) fcsr: usize,
    /// `0` when the thread has not yet touched FP (all FP state is architectural
    /// zero); `1` when `fregisters`/`fcsr` hold live user FP state.
    pub(crate) fp_enabled: usize,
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
            fp_enabled: 0,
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
const _: () = assert!(offset_of!(UserContext, fp_enabled) == 66 * 8);
const _: () = assert!(size_of::<UserContext>() == 67 * 8);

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

/// Non-zero while the currently running user slice has loaded live hardware FP
/// state that must be saved on `TERMINATE` and scrubbed on unwind.
#[no_mangle]
pub static mut RISCV64_USER_FP_ENABLED: usize = 0;

/// Non-zero if the currently running user slice triggered a lazy FP trap
/// (`code == 2` while `FS == Off`), used to promote hot FP threads (`2`) even
/// when they only execute FP stores like `glibc` `_setjmp` (`fsd`).
#[no_mangle]
pub static mut RISCV64_USER_FP_TRAPPED: usize = 0;

/// Live pointer to the immutable `UserContext` backing the current
/// `riscv64_resume_user` slice (`0` during `enter_user` or outside a slice).
/// Used to lazily restore saved FP registers on first FP trap or preserve them
/// into the next `UserContext` snapshot without touching hardware FP CSRs.
#[no_mangle]
pub static mut RISCV64_USER_FP_SOURCE: usize = 0;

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
    user_fp_enabled = const offset_of!(UserContext, fp_enabled),
    user_sstatus_off = const USER_SSTATUS_OFF,
    user_sstatus_clean = const USER_SSTATUS_CLEAN,
    sstatus_fs_mask = const SSTATUS_FS_MASK,
    sstatus_fs_dirty = const SSTATUS_FS_DIRTY,
);

// The user-mode entry path exists in every build, but only the user-probe
// feature reaches it in this stage.
#[allow(dead_code)]
unsafe extern "C" {
    fn riscv64_enter_user(entry: usize, stack: usize, argument: usize);
    fn riscv64_resume_user(context: *const UserContext);
    fn riscv64_unwind_to_kernel();
    fn riscv64_init_user_fp();
    fn riscv64_restore_user_fp(context: *const UserContext);
    fn riscv64_save_user_fp(fregisters: *mut u64, fcsr: *mut usize);
}

/// Lazily activate hardware FP for the running user slice on its first FP trap.
/// Restores saved FP state from `RISCV64_USER_FP_SOURCE` when `fp_enabled != 0`
/// (returning `SSTATUS_FS_CLEAN`), otherwise zeroes hardware FP state
/// (returning `SSTATUS_FS_INITIAL`).
///
/// # Safety
/// Sole hart in S-mode with interrupts disabled while handling a user trap.
/// Any non-null `RISCV64_USER_FP_SOURCE` points to the live `UserContext`
/// borrowed by the active `riscv64_resume_user` call.
/// Returns `true` iff both hardware FP (`sstatus.FS == Off`) and the live saved
/// `UserContext` have zero/unused FP state, allowing zero-unwind in-trap signal
/// delivery/return without saving or restoring FP registers.
/// Capture the active slice's scalar FP state (from hardware if `FS == Dirty`,
/// or from `RISCV64_USER_FP_SOURCE` if lazy/clean) for zero-unwind in-trap
/// signal delivery and `rt_sigreturn` verification.
///
/// # Safety
/// Sole hart in S-mode with interrupts disabled while handling a user trap.
#[inline(never)]
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn capture_trap_fp(sstatus: usize) -> crate::signal_frame::TrapFpSnapshot {
    // SAFETY: sole hart with SIE=0; S-mode never modifies FP registers.
    let fp_live = unsafe { core::ptr::addr_of!(RISCV64_USER_FP_ENABLED).read() != 0 };
    if fp_live && (sstatus & SSTATUS_FS_MASK) == SSTATUS_FS_DIRTY {
        let mut fregisters = [0u64; 32];
        let mut fcsr = 0usize;
        unsafe {
            riscv64_save_user_fp(fregisters.as_mut_ptr(), &mut fcsr as *mut usize);
            // `riscv64_save_user_fp` clears `sstatus.FS = Off` for unwind callers;
            // restore `FS = Dirty` so an in-trap `RESUME` keeps user FP live and
            // `snapshot_user_fp` still saves live hardware FP on a later unwind.
            core::arch::asm!(
                "csrs sstatus, {fs}",
                fs = in(reg) SSTATUS_FS_DIRTY,
                options(nostack, nomem),
            );
        }
        return crate::signal_frame::TrapFpSnapshot {
            fregisters,
            fcsr,
            fcc: 0,
            active: true,
        };
    }
    let src = unsafe { core::ptr::addr_of!(RISCV64_USER_FP_SOURCE).read() } as *const UserContext;
    if !src.is_null() {
        let saved = unsafe { &*src };
        if saved.fp_enabled != 0 {
            return crate::signal_frame::TrapFpSnapshot {
                fregisters: saved.fregisters,
                fcsr: saved.fcsr,
                fcc: 0,
                active: true,
            };
        }
    }
    crate::signal_frame::TrapFpSnapshot::ZERO
}

pub(super) unsafe fn activate_user_fp() -> usize {
    // SAFETY: sole hart with SIE=0; source pointer is live until unwind.
    unsafe { core::ptr::addr_of_mut!(RISCV64_USER_FP_TRAPPED).write(1) };
    let src = unsafe { core::ptr::addr_of!(RISCV64_USER_FP_SOURCE).read() } as *const UserContext;
    if !src.is_null() && unsafe { (*src).fp_enabled != 0 } {
        unsafe { riscv64_restore_user_fp(src) };
        SSTATUS_FS_CLEAN
    } else {
        unsafe { riscv64_init_user_fp() };
        SSTATUS_FS_INITIAL
    }
}

/// Capture the active slice's user FP state into `fregisters`/`fcsr` and return
/// the adaptive `fp_enabled` state (`0` = unused, `1` = cool/lazy, `2..=3` =
/// hot/eager hysteresis).
///
/// Using 2-slice hysteresis (`3 -> 2 -> 1`) keeps newly spawned `glibc` threads
/// hot across their initial `set_robust_list` syscall into `_setjmp` (avoiding
/// a `code == 2` trap), while long integer-only loops like `netperf` demote to
/// `1` (cool, `FS = Off`) after 2 clean slices and pay zero FP overhead.
///
/// # Safety
/// Sole hart in S-mode with interrupts disabled while handling a user trap.
pub(super) unsafe fn snapshot_user_fp(
    sstatus: usize,
    fregisters: &mut [u64; 32],
    fcsr: &mut usize,
) -> usize {
    // SAFETY: sole hart with SIE=0; S-mode never touches FP registers directly.
    let fp_live = unsafe { core::ptr::addr_of!(RISCV64_USER_FP_ENABLED).read() != 0 };
    if fp_live && (sstatus & SSTATUS_FS_MASK) == SSTATUS_FS_DIRTY {
        unsafe { riscv64_save_user_fp(fregisters.as_mut_ptr(), fcsr as *mut usize) };
        return 3;
    }
    let trapped = unsafe { core::ptr::addr_of!(RISCV64_USER_FP_TRAPPED).read() != 0 };
    let src = unsafe { core::ptr::addr_of!(RISCV64_USER_FP_SOURCE).read() } as *const UserContext;
    if !src.is_null() {
        let saved = unsafe { &*src };
        if saved.fp_enabled != 0 {
            *fregisters = saved.fregisters;
            *fcsr = saved.fcsr;
            return if trapped {
                3
            } else if saved.fp_enabled > 1 {
                saved.fp_enabled - 1
            } else {
                1
            };
        }
    }
    if fp_live {
        if trapped {
            3
        } else {
            1
        }
    } else {
        0
    }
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
