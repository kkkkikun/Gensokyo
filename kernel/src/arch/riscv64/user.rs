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
    /// Zeroed context used for static fallback storage and in-place initialization.
    pub const ZERO: Self = Self {
        registers: [0; 32],
        fregisters: [0; 32],
        pc: 0,
        fcsr: 0,
        fp_enabled: 0,
    };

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
#[cfg(not(feature = "smp-boot"))]
pub struct TrapStack(pub [u8; TRAP_STACK_SIZE]);

/// Private stack for traps taken in user mode.
///
/// It lives in the kernel image, so every kernel half exposes it to the kernel
/// only (`U=0`).
#[used]
#[no_mangle]
#[cfg(not(feature = "smp-boot"))]
pub static mut RISCV64_TRAP_STACK: TrapStack = TrapStack([0; TRAP_STACK_SIZE]);

/// Thread pointer the kernel uses while it handles a trap.
///
/// The kernel uses no thread-local storage. `tp` is pointed at a kernel-owned
/// address so that a user value never reaches kernel code; the interrupted
/// `tp` is restored when the program continues.
#[used]
#[no_mangle]
#[cfg(not(feature = "smp-boot"))]
pub static mut RISCV64_KERNEL_THREAD_POINTER: usize = 0;

/// Kernel stack pointer saved by `riscv64_enter_user` for the unwind path.
#[used]
#[no_mangle]
#[cfg(not(feature = "smp-boot"))]
pub static mut RISCV64_USER_ENTRY_CONTEXT: usize = 0;

/// Non-zero while the currently running user slice has loaded live hardware FP
/// state that must be saved on `TERMINATE` and scrubbed on unwind. Written by
/// `global_asm!` (`user.S`); all Rust accesses must be volatile under fat LTO.
#[used]
#[no_mangle]
#[cfg(not(feature = "smp-boot"))]
pub static mut RISCV64_USER_FP_ENABLED: usize = 0;

/// Non-zero if the currently running user slice triggered a lazy FP trap
/// (`code == 2` while `FS == Off`), used to promote hot FP threads (`2`) even
/// when they only execute FP stores like `glibc` `_setjmp` (`fsd`).
#[used]
#[no_mangle]
#[cfg(not(feature = "smp-boot"))]
pub static mut RISCV64_USER_FP_TRAPPED: usize = 0;

/// Live pointer to the immutable `UserContext` backing the current
/// `riscv64_resume_user` slice (`0` during `enter_user` or outside a slice).
/// Used to lazily restore saved FP registers on first FP trap or preserve them
/// into the next `UserContext` snapshot without touching hardware FP CSRs.
/// Written by `global_asm!` (`user.S`); all Rust accesses must be volatile under fat LTO.
#[used]
#[no_mangle]
#[cfg(not(feature = "smp-boot"))]
pub static mut RISCV64_USER_FP_SOURCE: usize = 0;

/// Offset of the saved kernel status inside the kernel context.
pub const CONTEXT_STATUS_OFFSET: usize = 104;
/// Offset of the saved kernel gp inside the kernel context.
pub const CONTEXT_GP_OFFSET: usize = 112;
/// Offset of the saved kernel tp inside the kernel context.
pub const CONTEXT_TP_OFFSET: usize = 120;

global_asm!(
    include_str!("user.S"),
    per_cpu=const super::super::local::SMP,
    cpu_entry=const core::mem::offset_of!(super::super::local::Header,entry),
    cpu_fp_enabled=const core::mem::offset_of!(super::super::local::Header,fp_enabled),
    cpu_fp_trapped=const core::mem::offset_of!(super::super::local::Header,fp_trapped),
    cpu_fp_source=const core::mem::offset_of!(super::super::local::Header,fp_source),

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
/// Capture a zero-copy reference to the active slice's scalar FP state for
/// in-trap signal delivery and `rt_sigreturn` verification.
///
/// When hardware FP is dirty and `RISCV64_USER_FP_SOURCE` points to the live
/// in-place `UserContext`, saves hardware FP directly into that context and
/// disables hardware FP (`FS = Off`, `RISCV64_USER_FP_ENABLED = 0`), returning
/// `fs_changed = true` so subsequent integer signal cycles perform zero FP saves.
///
/// # Safety
/// Sole hart in S-mode with interrupts disabled while handling a user trap.
/// Inline fast check for inactive scalar FP state (`!fp_live && fp_enabled == 0`)
/// before falling back to the out-of-line [`capture_trap_fp`] save path.
///
/// # Safety
/// Sole hart in S-mode with interrupts disabled while handling a user trap.
#[inline(always)]
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn capture_trap_fp_fast(
    sstatus: &mut usize,
) -> (crate::signal_frame::TrapFpRef, bool) {
    let fp_live = unsafe { fp_enabled().read_volatile() != 0 };
    if !fp_live {
        let src = unsafe { fp_source().read_volatile() } as *const UserContext;
        if src.is_null() {
            return (crate::signal_frame::TrapFpRef::ZERO, false);
        }
        let saved = unsafe { &*src };
        if saved.fp_enabled == 0 {
            return (crate::signal_frame::TrapFpRef::ZERO, false);
        }
        return (
            crate::signal_frame::TrapFpRef {
                fregisters: &saved.fregisters,
                fcsr: saved.fcsr,
                fcc: 0,
                active: true,
            },
            false,
        );
    }
    unsafe { capture_trap_fp(sstatus) }
}

#[inline(never)]
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn capture_trap_fp(
    sstatus: &mut usize,
) -> (crate::signal_frame::TrapFpRef, bool) {
    // SAFETY: sole hart with SIE=0; volatile loads/stores observe writes made
    // by `global_asm!` (`user.S`) under fat LTO.
    let fp_live = unsafe { fp_enabled().read_volatile() != 0 };
    let src = unsafe { fp_source().read_volatile() } as *mut UserContext;
    if fp_live && (*sstatus & SSTATUS_FS_MASK) == SSTATUS_FS_DIRTY && !src.is_null() {
        unsafe {
            riscv64_save_user_fp(
                core::ptr::addr_of_mut!((*src).fregisters).cast::<u64>(),
                core::ptr::addr_of_mut!((*src).fcsr),
            );
            (*src).fp_enabled = 3;
            fp_enabled().write_volatile(0);
        }
        *sstatus &= !SSTATUS_FS_MASK;
        let saved = unsafe { &*src };
        return (
            crate::signal_frame::TrapFpRef {
                fregisters: &saved.fregisters,
                fcsr: saved.fcsr,
                fcc: 0,
                active: true,
            },
            true,
        );
    }
    if !src.is_null() {
        let saved = unsafe { &*src };
        if saved.fp_enabled != 0 {
            return (
                crate::signal_frame::TrapFpRef {
                    fregisters: &saved.fregisters,
                    fcsr: saved.fcsr,
                    fcc: 0,
                    active: true,
                },
                false,
            );
        }
    }
    (crate::signal_frame::TrapFpRef::ZERO, false)
}

/// Park active hardware FP state before an in-trap direct context switch so the
/// incoming peer resumes with `FS = Off` and restores its own saved FP lazily
/// only if it executes an FP instruction. Returns `true` iff `sstatus` changed.
///
/// # Safety
/// Sole hart in S-mode with interrupts disabled while handling a user trap;
/// `RISCV64_USER_FP_SOURCE` must still point to the outgoing thread's `UserContext`.
#[inline]
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn park_user_fp_for_switch(sstatus: &mut usize) -> bool {
    let fp_live = unsafe { fp_enabled().read_volatile() != 0 };
    if !fp_live && (*sstatus & SSTATUS_FS_MASK) == 0 {
        return false;
    }
    let src = unsafe { fp_source().read_volatile() } as *mut UserContext;
    if fp_live && !src.is_null() {
        if (*sstatus & SSTATUS_FS_MASK) == SSTATUS_FS_DIRTY {
            unsafe {
                riscv64_save_user_fp(
                    core::ptr::addr_of_mut!((*src).fregisters).cast::<u64>(),
                    core::ptr::addr_of_mut!((*src).fcsr),
                );
                (*src).fp_enabled = 1;
            }
        } else if unsafe { (*src).fp_enabled > 1 } {
            unsafe { (*src).fp_enabled = 1 };
        }
    }
    unsafe {
        fp_enabled().write_volatile(0);
        fp_trapped().write_volatile(0);
    }
    *sstatus &= !SSTATUS_FS_MASK;
    true
}

/// Switch hardware FP ownership from the outgoing thread (`RISCV64_USER_FP_SOURCE`)
/// to incoming sibling `next` during an in-trap direct futex switch.
///
/// Saves outgoing FP only if hardware FP is dirty (preserving hot `fp_enabled = 3`
/// hysteresis), updates `RISCV64_USER_FP_SOURCE` to `next`, and eagerly restores
/// `next`'s FP with `FS = Clean` when `(*next).fp_enabled >= 2` (eliminating
/// immediate lazy-FP traps in glibc `start_thread`/`_setjmp`), while keeping
/// integer threads (`fp_enabled <= 1`) at `FS = Off` with zero FP work.
///
/// # Safety
/// Sole hart in S-mode with interrupts disabled while handling a user trap;
/// `next` points to the incoming thread's live `UserContext`.
#[inline]
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn switch_user_fp_for_switch(
    sstatus: &mut usize,
    next: *const UserContext,
) -> bool {
    let fp_live = unsafe { fp_enabled().read_volatile() != 0 };
    if fp_live && (*sstatus & SSTATUS_FS_MASK) == SSTATUS_FS_DIRTY {
        let src = unsafe { fp_source().read_volatile() } as *mut UserContext;
        if !src.is_null() {
            unsafe {
                riscv64_save_user_fp(
                    core::ptr::addr_of_mut!((*src).fregisters).cast::<u64>(),
                    core::ptr::addr_of_mut!((*src).fcsr),
                );
                (*src).fp_enabled = 3;
            }
        }
    }
    unsafe {
        fp_source().write_volatile(next as usize);
        fp_trapped().write_volatile(0);
    }
    if !next.is_null() && unsafe { (*next).fp_enabled >= 2 } {
        unsafe { riscv64_restore_user_fp(next) };
        // `riscv64_restore_user_fp` clears hardware `sstatus.FS` to `Off`, so
        // always return `true` (`RESUME_WITH_SSTATUS`) to install `FS = Clean`.
        *sstatus = (*sstatus & !SSTATUS_FS_MASK) | SSTATUS_FS_CLEAN;
        true
    } else {
        unsafe { fp_enabled().write_volatile(0) };
        if (*sstatus & SSTATUS_FS_MASK) != 0 {
            *sstatus &= !SSTATUS_FS_MASK;
            true
        } else {
            false
        }
    }
}

/// Snapshot the running parent's dirty hardware FP registers into its
/// `UserContext` before an in-trap `clone(CLONE_THREAD)` so the child inherits
/// exact FP state while keeping hardware FP `FS = Clean` for the parent.
///
/// # Safety
/// Sole hart in S-mode with interrupts disabled while handling a user trap.
#[inline]
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn save_user_fp_for_clone(sstatus: &mut usize) -> bool {
    let fp_live = unsafe { fp_enabled().read_volatile() != 0 };
    if fp_live && (*sstatus & SSTATUS_FS_MASK) == SSTATUS_FS_DIRTY {
        let src = unsafe { fp_source().read_volatile() } as *mut UserContext;
        if !src.is_null() {
            unsafe {
                riscv64_save_user_fp(
                    core::ptr::addr_of_mut!((*src).fregisters).cast::<u64>(),
                    core::ptr::addr_of_mut!((*src).fcsr),
                );
                (*src).fp_enabled = 3;
            }
            // Hardware FP registers still hold the parent's exact values; mark
            // `FS = Clean` so the returning parent incurs zero lazy-FP traps.
            *sstatus = (*sstatus & !SSTATUS_FS_MASK) | SSTATUS_FS_CLEAN;
            return true;
        }
    }
    false
}

/// Transfer live hardware FP ownership from the parent to a newly spawned
/// same-process child during a child-runs-first in-trap `clone3` handoff.
///
/// # Safety
/// Sole hart with SIE=0 inside a user trap immediately after
/// [`save_user_fp_for_clone`] saved the parent's FP state and copied it into
/// `next`. Hardware FP registers already hold the child's exact initial values.
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn set_user_fp_source_for_clone(next: *const UserContext) {
    // SAFETY: sole hart with SIE=0; volatile writes synchronize with `user.S`.
    unsafe {
        fp_source().write_volatile(next as usize);
        fp_trapped().write_volatile(0);
    }
}

/// Discard the dying thread's hardware FP ownership (without dereferencing the
/// old `RISCV64_USER_FP_SOURCE`, which has already been dropped) and switch to
/// incoming sibling `next` during an in-trap `exit(93)` handoff.
///
/// # Safety
/// Sole hart in S-mode with interrupts disabled while handling a user trap;
/// `next` points to the incoming sibling thread's live `UserContext`.
#[inline]
#[cfg(all(
    any(feature = "user-elf", feature = "disk-elf"),
    not(feature = "user-probe")
))]
pub(super) unsafe fn discard_user_fp_for_exit(
    sstatus: &mut usize,
    next: *const UserContext,
) -> bool {
    unsafe {
        fp_source().write_volatile(next as usize);
        fp_trapped().write_volatile(0);
    }
    if !next.is_null() && unsafe { (*next).fp_enabled >= 2 } {
        unsafe { riscv64_restore_user_fp(next) };
        *sstatus = (*sstatus & !SSTATUS_FS_MASK) | SSTATUS_FS_CLEAN;
        true
    } else {
        unsafe { fp_enabled().write_volatile(0) };
        if (*sstatus & SSTATUS_FS_MASK) != 0 {
            *sstatus &= !SSTATUS_FS_MASK;
            true
        } else {
            false
        }
    }
}

pub(super) unsafe fn activate_user_fp() -> usize {
    // SAFETY: sole hart with SIE=0; volatile accesses observe `user.S` writes.
    unsafe { fp_trapped().write_volatile(1) };
    let src = unsafe { fp_source().read_volatile() } as *const UserContext;
    if !src.is_null() && unsafe { (*src).fp_enabled != 0 } {
        unsafe { riscv64_restore_user_fp(src) };
        SSTATUS_FS_CLEAN
    } else {
        unsafe { riscv64_init_user_fp() };
        SSTATUS_FS_INITIAL
    }
}

/// Save the active slice's user FP state directly into `dst` without copying
/// 256 bytes of `fregisters` when `dst` is already the live in-place context
/// (`RISCV64_USER_FP_SOURCE == dst`) and hardware FP was not dirtied.
///
/// # Safety
/// Sole hart in S-mode with interrupts disabled while handling a user trap.
/// `dst` must point to valid, aligned, exclusively writable `UserContext` memory.
pub(super) unsafe fn snapshot_user_fp_in_place(sstatus: usize, dst: *mut UserContext) {
    // SAFETY: sole hart with SIE=0; volatile loads observe `user.S` writes under fat LTO.
    let fp_live = unsafe { fp_enabled().read_volatile() != 0 };
    if fp_live && (sstatus & SSTATUS_FS_MASK) == SSTATUS_FS_DIRTY {
        unsafe {
            riscv64_save_user_fp(
                core::ptr::addr_of_mut!((*dst).fregisters).cast::<u64>(),
                core::ptr::addr_of_mut!((*dst).fcsr),
            );
            (*dst).fp_enabled = 3;
        }
        return;
    }
    let trapped = unsafe { fp_trapped().read_volatile() != 0 };
    let src = unsafe { fp_source().read_volatile() } as *const UserContext;
    if core::ptr::eq(src, dst) {
        // In-place fast path: `dst.fregisters` and `dst.fcsr` already hold the
        // saved FP snapshot; only update adaptive hysteresis in `fp_enabled`.
        let cur = unsafe { (*dst).fp_enabled };
        if cur != 0 {
            unsafe {
                (*dst).fp_enabled = if trapped {
                    3
                } else if cur > 1 {
                    cur - 1
                } else {
                    1
                };
            }
            return;
        }
    } else if !src.is_null() {
        let saved_en = unsafe { (*src).fp_enabled };
        if saved_en != 0 {
            unsafe {
                (*dst).fregisters = (*src).fregisters;
                (*dst).fcsr = (*src).fcsr;
                (*dst).fp_enabled = if trapped {
                    3
                } else if saved_en > 1 {
                    saved_en - 1
                } else {
                    1
                };
            }
            return;
        }
    }
    unsafe {
        (*dst).fp_enabled = if fp_live {
            if trapped {
                3
            } else {
                1
            }
        } else {
            0
        };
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
/// without repeating fresh-entry register initialization. Takes a raw pointer
/// so trap-exit in-place context saving never aliases a live Rust reference.
///
/// # Safety
/// Same active-space/trap/kernel-mapping contract as enter_user. `context`
/// must point to aligned, initialized, live kernel memory for the whole slice.
#[allow(dead_code)]
pub unsafe fn resume_user(context: *const UserContext) -> UserEvent {
    // SAFETY: context is aligned, initialized and live, and the caller keeps
    // the user/kernel mappings and trusted trap stack intact until return.
    crate::cpu::user();
    unsafe { riscv64_resume_user(context) };
    crate::user::take_outcome()
}

#[inline(always)]
pub(super) fn fp_source() -> *mut usize {
    #[cfg(not(feature = "smp-boot"))]
    {
        core::ptr::addr_of_mut!(RISCV64_USER_FP_SOURCE)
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
        core::ptr::addr_of_mut!(RISCV64_USER_FP_ENABLED)
    }
    #[cfg(feature = "smp-boot")]
    // SAFETY: project only the aligned field of this CPU's permanent header.
    unsafe {
        core::ptr::addr_of_mut!((*super::super::local::header()).fp_enabled)
    }
}

#[inline(always)]
pub(super) fn fp_trapped() -> *mut usize {
    #[cfg(not(feature = "smp-boot"))]
    {
        core::ptr::addr_of_mut!(RISCV64_USER_FP_TRAPPED)
    }
    #[cfg(feature = "smp-boot")]
    // SAFETY: project only the aligned field of this CPU's permanent header.
    unsafe {
        core::ptr::addr_of_mut!((*super::super::local::header()).fp_trapped)
    }
}

#[inline(always)]
#[cfg(any(feature = "disk-suite", feature = "user-probe"))]
pub(super) fn trap_base() -> usize {
    #[cfg(not(feature = "smp-boot"))]
    {
        core::ptr::addr_of!(RISCV64_TRAP_STACK) as usize
    }
    #[cfg(feature = "smp-boot")]
    {
        super::super::local::header() as usize - TRAP_STACK_SIZE
    }
}
