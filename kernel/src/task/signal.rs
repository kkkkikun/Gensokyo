//! Per-process dispositions and shared pending signals, plus per-thread masks
//! and directed pending signals. Real-time signals 32 and 33 use bounded
//! per-thread FIFOs and share the user handler ABI with SIGINT and SIGPIPE.
//! Child exit notifications are consumed synchronously by rt_sigtimedwait.

use alloc::{boxed::Box, vec::Vec};

pub const MAX_SIGNALS: usize = 64;
pub const SIGSET_BYTES: usize = 8;
pub const SIGACTION_BYTES: usize = 24;
pub const SIGINFO_BYTES: usize = 128;

pub const SIG_DFL: u64 = 0;
pub const SIG_IGN: u64 = 1;
pub const SIGINT: u8 = 2;
pub const SIGKILL: u8 = 9;
pub const SIGUSR1: u8 = 10;
pub const SIGSEGV: u8 = 11;
pub const SIGUSR2: u8 = 12;
pub const SIGPIPE: u8 = 13;
pub const SIGALRM: u8 = 14;
pub const SIGTERM: u8 = 15;
pub const SIGCHLD: u8 = 17;
pub const SIGCONT: u8 = 18;
pub const SIGSTOP: u8 = 19;
pub const SIGTSTP: u8 = 20;
pub const SIGTTIN: u8 = 21;
pub const SIGTTOU: u8 = 22;
/// Linux realtime signals used internally for thread cancellation by glibc (32)
/// and musl (33).
pub const SIGRT_32: u8 = 32;
pub const SIGRT_33: u8 = 33;
const RT_QUEUE_CAPACITY: usize = 8;

pub const SIG_BLOCK: i32 = 0;
pub const SIG_UNBLOCK: i32 = 1;
pub const SIG_SETMASK: i32 = 2;

const UNMASKABLE_MASK: u64 = (1u64 << (SIGKILL - 1)) | (1u64 << (SIGSTOP - 1));
pub const UNMASKABLE_SIG_MASK: u64 = UNMASKABLE_MASK;
const _: () = assert!(UNMASKABLE_SIG_MASK == 0x40100);
pub const SIGCHLD_MASK: u64 = 1u64 << (SIGCHLD - 1);
const DEFAULT_FATAL: [u8; 8] = [
    SIGINT, SIGUSR1, SIGUSR2, SIGPIPE, SIGALRM, SIGTERM, SIGRT_32, SIGRT_33,
];
/// Standard POSIX/Linux signals whose default action terminates the process
/// (1..=64 excluding SIGCHLD, SIGCONT, SIGSTOP, SIGTSTP, SIGTTIN, SIGTTOU,
/// SIGURG, and SIGWINCH).
pub const fn is_default_fatal(signal: u8) -> bool {
    signal >= 1 && signal <= 64 && !matches!(signal, 17 | 18 | 19 | 20 | 21 | 22 | 23 | 28)
}

/// Signals whose default action is to ignore (or continue, which is a no-op
/// for a running task).
pub const fn is_default_ignored(signal: u8) -> bool {
    matches!(signal, 17 | 18 | 23 | 28)
}

/// Signals whose default action is to stop the process (job control).
pub const fn is_stop_signal(signal: u8) -> bool {
    matches!(signal, SIGSTOP | SIGTSTP | SIGTTIN | SIGTTOU)
}

/// Signals whose default termination produces a core dump (`WCOREDUMP = 0x80`
/// in wait status when `RLIMIT_CORE.soft > 0`).
pub const fn is_core_dump_signal(signal: u8) -> bool {
    matches!(signal, 3 | 4 | 5 | 6 | 7 | 8 | 11 | 24 | 25 | 31)
}
const CAUGHT_SIGNALS: [u8; 7] = [
    SIGINT, SIGUSR1, SIGUSR2, SIGPIPE, SIGALRM, SIGRT_32, SIGRT_33,
];
// Linux asm-generic signal flags, common to RV64 and LA64.
const SA_NODEFER: u64 = 0x4000_0000;
const SA_RESETHAND: u64 = 0x8000_0000;

/// Snapshot of the exit notification, independent of the waitable zombie.
/// CPU times use Linux USER_HZ units, and the status uses the wait4 encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChildExit {
    pub pid: u32,
    pub wait_status: i32,
    pub user_time: i64,
    pub system_time: i64,
}

/// Native LP64 siginfo, with a zero-initialized union and padding.
pub struct SignalInfo {
    pub number: u8,
    code: i32,
    sender: u32,
    addr: Option<usize>,
    child: Option<ChildExit>,
}

impl SignalInfo {
    fn from_sender(number: u8, sender: u32, directed: bool) -> Self {
        let code = match (number, directed && sender != 0) {
            (SIGALRM, _) => 0x80, // SI_KERNEL
            (_, true) => -6,      // SI_TKILL
            _ => 0,               // SI_USER
        };
        Self {
            number,
            code,
            sender,
            addr: None,
            child: None,
        }
    }

    pub fn user_kill(number: u8, sender: u32) -> Self {
        Self::from_sender(number, sender, false)
    }

    pub fn fault(number: u8, fault_address: usize) -> Self {
        Self {
            number,
            code: 2, // SEGV_ACCERR
            sender: 0,
            addr: Some(fault_address),
            child: None,
        }
    }

    /// Write the non-zero fields of this `siginfo_t` into an already-zeroed
    /// buffer of at least `SIGINFO_BYTES` bytes (avoids 128-byte memset+memcpy
    /// on the hot in-trap signal delivery path).
    #[inline(always)]
    pub fn write_into_zeroed(&self, dst: &mut [u8]) {
        debug_assert!(dst.len() >= SIGINFO_BYTES);
        dst[..4].copy_from_slice(&i32::from(self.number).to_le_bytes());
        dst[8..12].copy_from_slice(&self.code.to_le_bytes());
        if let Some(child) = self.child {
            dst[16..20].copy_from_slice(&child.pid.to_le_bytes());
            dst[20..24].copy_from_slice(&super::ROOT_UID.to_le_bytes());
            let signal = child.wait_status & 0x7f;
            let status = if signal != 0 {
                signal
            } else {
                child.wait_status >> 8
            };
            dst[24..28].copy_from_slice(&status.to_le_bytes());
            dst[32..40].copy_from_slice(&child.user_time.to_le_bytes());
            dst[40..48].copy_from_slice(&child.system_time.to_le_bytes());
        } else if let Some(addr) = self.addr {
            dst[16..24].copy_from_slice(&(addr as u64).to_le_bytes());
        } else if self.code != 0x80 {
            // SI_KERNEL has no sender payload.
            dst[16..20].copy_from_slice(&self.sender.to_le_bytes());
            dst[20..24].copy_from_slice(&super::ROOT_UID.to_le_bytes());
        }
    }

    /// Write `siginfo_t` fields directly into an already-zeroed 8-byte-aligned
    /// buffer of length `>= SIGINFO_BYTES` using naturally aligned word stores
    /// (avoiding byte-at-a-time `sb` expansion on RV64 `sig_overhead`).
    ///
    /// # Safety
    /// `dst` must be 8-byte aligned and valid for writes of `SIGINFO_BYTES` bytes.
    #[inline(always)]
    pub unsafe fn write_into_zeroed_aligned(&self, dst: *mut u8) {
        debug_assert!((dst as usize).is_multiple_of(8));
        // SAFETY: `dst` is 8-byte aligned with `>= 128` writable bytes; every
        // offset (`0, 8, 16, 20, 24, 32, 40`) is naturally aligned.
        unsafe {
            *(dst as *mut i32) = i32::from(self.number);
            *(dst.add(8) as *mut i32) = self.code;
            if let Some(child) = self.child {
                *(dst.add(16) as *mut u32) = child.pid;
                *(dst.add(20) as *mut u32) = super::ROOT_UID;
                let signal = child.wait_status & 0x7f;
                let status = if signal != 0 {
                    signal
                } else {
                    child.wait_status >> 8
                };
                *(dst.add(24) as *mut i32) = status;
                *(dst.add(32) as *mut i64) = child.user_time;
                *(dst.add(40) as *mut i64) = child.system_time;
            } else if let Some(addr) = self.addr {
                *(dst.add(16) as *mut u64) = addr as u64;
            } else if self.code != 0x80 {
                // SI_KERNEL has no sender payload.
                *(dst.add(16) as *mut u32) = self.sender;
                *(dst.add(20) as *mut u32) = super::ROOT_UID;
            }
        }
    }

    pub fn to_bytes(&self) -> [u8; SIGINFO_BYTES] {
        let mut bytes = [0; SIGINFO_BYTES];
        self.write_into_zeroed(&mut bytes);
        bytes
    }
}

pub trait SignalMemory {
    fn check_writable(&self, address: usize, length: usize) -> bool;
    fn read_slice(&self, address: usize, out: &mut [u8]) -> bool;
    fn write_slice(&mut self, address: usize, data: &[u8]) -> bool;
}

impl SignalMemory for crate::mm::user::UserAddressSpace<'_, '_> {
    fn check_writable(&self, address: usize, length: usize) -> bool {
        self.check_writable(address, length).is_ok()
    }
    fn read_slice(&self, address: usize, out: &mut [u8]) -> bool {
        self.copy_from_user(address, out).is_ok()
    }
    fn write_slice(&mut self, address: usize, data: &[u8]) -> bool {
        self.copy_to_user(address, data).is_ok()
    }
}

/// Kernel `struct sigaction` on 64-bit asm-generic / RV64 Linux (`24` bytes,
/// no `sa_restorer` field). Verified against RV64 glibc `__libc_sigaction`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SigAction {
    pub handler: u64,
    pub flags: u64,
    pub mask: u64,
}
const _: () = assert!(core::mem::size_of::<SigAction>() == SIGACTION_BYTES);
const _: () = assert!(core::mem::offset_of!(SigAction, handler) == 0);
const _: () = assert!(core::mem::offset_of!(SigAction, flags) == 8);
const _: () = assert!(core::mem::offset_of!(SigAction, mask) == 16);

impl SigAction {
    pub fn from_bytes(bytes: &[u8; SIGACTION_BYTES]) -> Self {
        Self {
            handler: u64::from_le_bytes(bytes[0..8].try_into().expect("handler")),
            flags: u64::from_le_bytes(bytes[8..16].try_into().expect("flags")),
            mask: u64::from_le_bytes(bytes[16..24].try_into().expect("mask")) & !UNMASKABLE_MASK,
        }
    }

    pub fn to_bytes(self) -> [u8; SIGACTION_BYTES] {
        let mut out = [0u8; SIGACTION_BYTES];
        out[0..8].copy_from_slice(&self.handler.to_le_bytes());
        out[8..16].copy_from_slice(&self.flags.to_le_bytes());
        out[16..24].copy_from_slice(&self.mask.to_le_bytes());
        out
    }

    fn is_default(self) -> bool {
        self.handler == SIG_DFL && self.flags == 0 && self.mask == 0
    }
}

fn alloc_table() -> Result<Box<[SigAction; MAX_SIGNALS]>, i64> {
    let mut vec = Vec::new();
    vec.try_reserve_exact(MAX_SIGNALS).map_err(|_| -12i64)?;
    vec.resize(MAX_SIGNALS, SigAction::default());
    let boxed: Box<[SigAction]> = vec.into_boxed_slice();
    boxed.try_into().map_err(|_| -12i64)
}

/// Per-thread signal mask and thread-directed pending set.
///
/// Shares signal actions (`SignalState`) across all threads of one process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThreadSignals {
    mask: u64,
    pending: u64,
    int_sender: u32,
    usr1_sender: u32,
    usr2_sender: u32,
    pipe_sender: u32,
    term_sender: u32,
    rt32_senders: [u32; RT_QUEUE_CAPACITY],
    rt32_len: usize,
    rt33_senders: [u32; RT_QUEUE_CAPACITY],
    rt33_len: usize,
}

impl ThreadSignals {
    pub const fn new() -> Self {
        Self {
            mask: 0,
            pending: 0,
            int_sender: 0,
            usr1_sender: 0,
            usr2_sender: 0,
            pipe_sender: 0,
            term_sender: 0,
            rt32_senders: [0; RT_QUEUE_CAPACITY],
            rt32_len: 0,
            rt33_senders: [0; RT_QUEUE_CAPACITY],
            rt33_len: 0,
        }
    }

    pub const fn forked(mask: u64) -> Self {
        Self {
            mask,
            ..Self::new()
        }
    }

    pub fn mask(&self) -> u64 {
        self.mask
    }

    pub fn pending_mask(&self) -> u64 {
        self.pending
    }

    #[inline(always)]
    pub fn mask_ptr(&mut self) -> *mut u64 {
        &mut self.mask as *mut u64
    }

    #[inline(always)]
    pub fn pending_ptr(&self) -> *const u64 {
        &self.pending as *const u64
    }

    pub fn restore_mask(&mut self, mask: u64) {
        self.mask = mask & !UNMASKABLE_MASK;
    }

    pub fn is_blocked(&self, signum: u8) -> bool {
        (1..=MAX_SIGNALS as u8).contains(&signum) && (self.mask & (1u64 << (signum - 1))) != 0
    }

    pub fn clear(&mut self) {
        *self = Self::new();
    }

    pub fn discard_pending(&mut self, signum: u8) {
        if (1..=MAX_SIGNALS as u8).contains(&signum) {
            self.pending &= !(1u64 << (signum - 1));
            match signum {
                SIGINT => self.int_sender = 0,
                SIGUSR1 => self.usr1_sender = 0,
                SIGUSR2 => self.usr2_sender = 0,
                SIGPIPE => self.pipe_sender = 0,
                SIGTERM => self.term_sender = 0,
                SIGRT_32 => self.rt32_len = 0,
                SIGRT_33 => self.rt33_len = 0,
                _ => {}
            }
        }
    }

    fn pending_sender(&self, signal: u8) -> u32 {
        match signal {
            SIGINT => self.int_sender,
            SIGUSR1 => self.usr1_sender,
            SIGUSR2 => self.usr2_sender,
            SIGPIPE => self.pipe_sender,
            SIGTERM => self.term_sender,
            SIGRT_32 => self.rt32_senders[0],
            SIGRT_33 => self.rt33_senders[0],
            _ => 0,
        }
    }

    // Consume one delivered instance. Disposition changes use discard_pending
    // instead, since they flush the full queue for that signal.
    fn consume_pending(&mut self, signal: u8) {
        if signal == SIGRT_32 && self.rt32_len > 1 {
            self.rt32_senders.copy_within(1..self.rt32_len, 0);
            self.rt32_len -= 1;
        } else if signal == SIGRT_33 && self.rt33_len > 1 {
            self.rt33_senders.copy_within(1..self.rt33_len, 0);
            self.rt33_len -= 1;
        } else {
            self.discard_pending(signal);
        }
    }

    pub fn rt_sigprocmask(
        &mut self,
        memory: &mut impl SignalMemory,
        how: i32,
        set: usize,
        oldset: usize,
        sigsetsize: usize,
    ) -> i64 {
        if sigsetsize != SIGSET_BYTES {
            return -22;
        }
        if set != 0 && !matches!(how, SIG_BLOCK | SIG_UNBLOCK | SIG_SETMASK) {
            return -22;
        }
        if oldset != 0 && !memory.check_writable(oldset, SIGSET_BYTES) {
            return -14;
        }
        let next_mask = if set != 0 {
            let mut bytes = [0u8; SIGSET_BYTES];
            if !memory.read_slice(set, &mut bytes) {
                return -14;
            }
            let incoming = u64::from_le_bytes(bytes) & !UNMASKABLE_MASK;
            Some(match how {
                SIG_BLOCK => self.mask | incoming,
                SIG_UNBLOCK => self.mask & !incoming,
                SIG_SETMASK => incoming,
                _ => unreachable!(),
            })
        } else {
            None
        };
        if oldset != 0 && !memory.write_slice(oldset, &self.mask.to_le_bytes()) {
            return -14;
        }
        if let Some(updated) = next_mask {
            self.mask = updated;
        }
        0
    }
}

#[derive(Debug, Default)]
pub struct SignalState {
    mask: u64,
    pending: u64,
    int_sender: u32,
    usr1_sender: u32,
    usr2_sender: u32,
    pipe_sender: u32,
    term_sender: u32,
    child_exit: Option<ChildExit>,
    actions: Option<Box<[SigAction; MAX_SIGNALS]>>,
}

impl SignalState {
    pub const fn new() -> Self {
        Self {
            mask: 0,
            pending: 0,
            int_sender: 0,
            usr1_sender: 0,
            usr2_sender: 0,
            pipe_sender: 0,
            term_sender: 0,
            child_exit: None,
            actions: None,
        }
    }

    pub fn fork_copy(&self) -> Result<Self, i64> {
        let actions = match &self.actions {
            Some(table) => {
                let mut cloned = alloc_table()?;
                *cloned = **table;
                Some(cloned)
            }
            None => None,
        };
        Ok(Self {
            mask: self.mask,
            // POSIX fork inherits dispositions/mask, never pending signals.
            pending: 0,
            int_sender: 0,
            usr1_sender: 0,
            usr2_sender: 0,
            pipe_sender: 0,
            term_sender: 0,
            child_exit: None,
            actions,
        })
    }

    /// Exec preserves mask/pending and ignored dispositions, resets caught ones.
    /// No allocation or user memory access in the image commit path.
    pub fn exec_reset(&mut self) {
        if let Some(actions) = self.actions.as_mut() {
            for action in actions.iter_mut() {
                if action.handler != SIG_IGN {
                    *action = SigAction::default();
                }
            }
        }
    }

    pub fn clear(&mut self) {
        self.mask = 0;
        self.pending = 0;
        self.int_sender = 0;
        self.usr1_sender = 0;
        self.usr2_sender = 0;
        self.pipe_sender = 0;
        self.term_sender = 0;
        self.child_exit = None;
        self.actions = None;
    }

    pub fn mask(&self) -> u64 {
        self.mask
    }

    pub fn pending_mask(&self) -> u64 {
        self.pending
    }

    #[inline(always)]
    pub fn pending_ptr(&self) -> *const u64 {
        &self.pending as *const u64
    }

    #[inline(always)]
    pub fn actions_ptr(&mut self) -> *mut SigAction {
        self.actions
            .as_deref_mut()
            .map_or(core::ptr::null_mut(), |table| table.as_mut_ptr())
    }

    /// Queue a synchronous pipe signal unless ignored. Returns true when an
    /// unblocked user handler will execute on return to user space.
    pub fn raise_pipe(&mut self) -> bool {
        if self.is_ignored(SIGPIPE) {
            return false;
        }
        let bit = 1u64 << (SIGPIPE - 1);
        if self.pending & bit == 0 {
            self.pipe_sender = 0;
        }
        self.pending |= bit;
        !self.is_blocked(SIGPIPE) && self.action(SIGPIPE).handler != SIG_DFL
    }

    /// Deliver the default termination at an inactive-root boundary.
    pub fn take_default_pipe(&mut self) -> Option<u8> {
        self.take_default(SIGPIPE)
    }

    pub fn raise_alarm(&mut self) {
        if !self.is_ignored(SIGALRM) {
            self.pending |= 1u64 << (SIGALRM - 1);
        }
    }

    /// Accept an external SIGINT, SIGPIPE, or default/ignored SIGTERM.
    /// Standard signals coalesce in the existing bitset. Linux keeps a
    /// blocked signal pending even when its action is currently SIG_IGN,
    /// because the action may change before unmasking (v6.12 kernel/signal.c).
    pub fn queue_termination(&mut self, signal: u8, sender: u32) -> Result<(), i64> {
        self.queue_termination_with_blocked(signal, sender, self.is_blocked(signal))
    }

    pub fn queue_termination_with_blocked(
        &mut self,
        signal: u8,
        sender: u32,
        blocked: bool,
    ) -> Result<(), i64> {
        if !(1..=MAX_SIGNALS as u8).contains(&signal) {
            return Err(-22);
        }
        let action = self.action(signal).handler;
        let ignored = signal != SIGKILL
            && signal != SIGSTOP
            && (action == SIG_IGN || (action == SIG_DFL && is_default_ignored(signal)));
        if !ignored || blocked {
            let bit = 1u64 << (signal - 1);
            if self.pending & bit == 0 {
                match signal {
                    SIGINT => self.int_sender = sender,
                    SIGUSR1 => self.usr1_sender = sender,
                    SIGUSR2 => self.usr2_sender = sender,
                    SIGPIPE => self.pipe_sender = sender,
                    _ => self.term_sender = sender,
                }
            }
            self.pending |= bit;
        }
        Ok(())
    }

    /// Snapshot an unmasked caught signal before frame construction. For a
    /// coalesced standard signal, keep the original sender.
    pub fn caught(&self) -> Option<(u8, SigAction, u32)> {
        let check = |signal: u8| {
            let bit = 1u64 << (signal - 1);
            if self.pending & bit == 0 || self.is_blocked(signal) {
                return None;
            }
            let action = self.action(signal);
            if matches!(action.handler, SIG_DFL | SIG_IGN) {
                return None;
            }
            let sender = match signal {
                SIGINT => self.int_sender,
                SIGUSR1 => self.usr1_sender,
                SIGUSR2 => self.usr2_sender,
                SIGPIPE => self.pipe_sender,
                _ => self.term_sender,
            };
            Some((signal, action, sender))
        };
        if let Some(found) = CAUGHT_SIGNALS.into_iter().find_map(check) {
            return Some(found);
        }
        let unblocked = self.pending & !self.mask;
        if unblocked == 0 {
            return None;
        }
        (1u8..=64)
            .filter(|&sig| unblocked & (1u64 << (sig - 1)) != 0)
            .find_map(check)
    }

    /// Commit the saved action only after writing the complete user frame.
    pub fn enter_handler(&mut self, signal: u8, action: SigAction) {
        let bit = 1u64 << (signal - 1);
        self.pending &= !bit;
        match signal {
            SIGINT => self.int_sender = 0,
            SIGUSR1 => self.usr1_sender = 0,
            SIGUSR2 => self.usr2_sender = 0,
            SIGPIPE => self.pipe_sender = 0,
            _ => {}
        }
        self.mask |= action.mask & !UNMASKABLE_MASK;
        if action.flags & SA_NODEFER == 0 {
            self.mask |= bit;
        }
        if action.flags & SA_RESETHAND != 0 {
            if let Some(table) = self.actions.as_mut() {
                table[usize::from(signal - 1)] = SigAction::default();
            }
        }
    }

    pub fn restore_mask(&mut self, mask: u64) {
        self.mask = mask & !UNMASKABLE_MASK;
    }

    /// Consume a pending default fatal disposition at the family boundary.
    /// Caught signals retained by a timer or pipe still need signal frames.
    pub fn take_default_fatal(&mut self) -> Option<u8> {
        DEFAULT_FATAL
            .into_iter()
            .find_map(|signal| self.take_default(signal))
    }

    pub fn alarm_terminates(&self) -> bool {
        !self.is_blocked(SIGALRM) && self.action(SIGALRM).handler == SIG_DFL
    }

    fn take_default(&mut self, signal: u8) -> Option<u8> {
        let bit = 1u64 << (signal - 1);
        if (self.pending & bit == 0) || self.is_blocked(signal) {
            return None;
        }
        let action = self.action(signal).handler;
        if matches!(action, SIG_DFL | SIG_IGN) {
            self.pending &= !bit;
        }
        (action == SIG_DFL).then_some(signal)
    }

    pub fn action(&self, signum: u8) -> SigAction {
        if (1..=MAX_SIGNALS as u8).contains(&signum) {
            self.actions
                .as_ref()
                .map_or_else(SigAction::default, |table| table[usize::from(signum - 1)])
        } else {
            SigAction::default()
        }
    }

    pub fn is_ignored(&self, signum: u8) -> bool {
        (1..=MAX_SIGNALS as u8).contains(&signum) && self.action(signum).handler == SIG_IGN
    }

    pub fn is_blocked(&self, signum: u8) -> bool {
        (1..=MAX_SIGNALS as u8).contains(&signum) && (self.mask & (1u64 << (signum - 1))) != 0
    }

    pub fn rt_sigprocmask(
        &mut self,
        memory: &mut impl SignalMemory,
        how: i32,
        set: usize,
        oldset: usize,
        sigsetsize: usize,
    ) -> i64 {
        if sigsetsize != SIGSET_BYTES {
            return -22;
        }
        if set != 0 && !matches!(how, SIG_BLOCK | SIG_UNBLOCK | SIG_SETMASK) {
            return -22;
        }
        if oldset != 0 && !memory.check_writable(oldset, SIGSET_BYTES) {
            return -14;
        }
        let next_mask = if set != 0 {
            let mut bytes = [0u8; SIGSET_BYTES];
            if !memory.read_slice(set, &mut bytes) {
                return -14;
            }
            let incoming = u64::from_le_bytes(bytes) & !UNMASKABLE_MASK;
            Some(match how {
                SIG_BLOCK => self.mask | incoming,
                SIG_UNBLOCK => self.mask & !incoming,
                SIG_SETMASK => incoming,
                _ => unreachable!(),
            })
        } else {
            None
        };
        if oldset != 0 && !memory.write_slice(oldset, &self.mask.to_le_bytes()) {
            return -14;
        }
        if let Some(updated) = next_mask {
            self.mask = updated;
        }
        0
    }

    pub fn rt_sigaction(
        &mut self,
        memory: &mut impl SignalMemory,
        signum: i32,
        act: usize,
        oldact: usize,
        sigsetsize: usize,
    ) -> i64 {
        if sigsetsize != SIGSET_BYTES || !(1..=MAX_SIGNALS as i32).contains(&signum) {
            return -22;
        }
        let sig = signum as u8;
        let parsed = if act != 0 {
            let mut bytes = [0u8; SIGACTION_BYTES];
            if !memory.read_slice(act, &mut bytes) {
                return -14;
            }
            Some(SigAction::from_bytes(&bytes))
        } else {
            None
        };
        if oldact != 0 && !memory.check_writable(oldact, SIGACTION_BYTES) {
            return -14;
        }
        if parsed.is_some() && matches!(sig, SIGKILL | SIGSTOP) {
            return -22;
        }
        let mut prepared = None;
        if let Some(action) = parsed {
            if !action.is_default() && self.actions.is_none() {
                let Ok(table) = alloc_table() else {
                    return -12;
                };
                prepared = Some(table);
            }
        }
        let previous = self.action(sig);
        if oldact != 0 && !memory.write_slice(oldact, &previous.to_bytes()) {
            return -14;
        }
        if let Some(action) = parsed {
            if let Some(table) = prepared {
                self.actions = Some(table);
            }
            if let Some(table) = self.actions.as_mut() {
                table[usize::from(sig - 1)] = action;
            }
            if sig == SIGCHLD && matches!(action.handler, SIG_DFL | SIG_IGN) {
                self.discard_child_exit();
            }
            if action.handler == SIG_IGN {
                self.pending &= !(1u64 << (sig - 1));
                if sig == SIGINT {
                    self.int_sender = 0;
                } else if sig == SIGPIPE {
                    self.pipe_sender = 0;
                }
            }
        }
        0
    }

    /// Apply a pre-validated `rt_sigaction` update without going through
    /// `SignalMemory`, returning the previous `SigAction`.
    #[inline]
    pub fn apply_sigaction_raw(
        &mut self,
        signum: i32,
        incoming: Option<SigAction>,
    ) -> Result<SigAction, i64> {
        if !(1..=MAX_SIGNALS as i32).contains(&signum) {
            return Err(-22);
        }
        let sig = signum as u8;
        if incoming.is_some() && matches!(sig, SIGKILL | SIGSTOP) {
            return Err(-22);
        }
        if let Some(action) = incoming {
            if !action.is_default() && self.actions.is_none() {
                let Ok(table) = alloc_table() else {
                    return Err(-12);
                };
                self.actions = Some(table);
            }
        }
        let previous = self.action(sig);
        if let Some(action) = incoming {
            if let Some(table) = self.actions.as_mut() {
                table[usize::from(sig - 1)] = action;
            }
            if sig == SIGCHLD && matches!(action.handler, SIG_DFL | SIG_IGN) {
                self.discard_child_exit();
            }
            if action.handler == SIG_IGN {
                self.pending &= !(1u64 << (sig - 1));
                if sig == SIGINT {
                    self.int_sender = 0;
                } else if sig == SIGPIPE {
                    self.pipe_sender = 0;
                }
            }
        }
        Ok(previous)
    }

    pub fn fork_copy_with_mask(&self, mask: u64) -> Result<Self, i64> {
        let actions = match &self.actions {
            Some(table) => {
                let mut cloned = alloc_table()?;
                *cloned = **table;
                Some(cloned)
            }
            None => None,
        };
        Ok(Self {
            mask,
            pending: 0,
            int_sender: 0,
            usr1_sender: 0,
            usr2_sender: 0,
            pipe_sender: 0,
            term_sender: 0,
            child_exit: None,
            actions,
        })
    }

    pub fn raise_pipe_for(&self, thread: &mut ThreadSignals) -> bool {
        if self.is_ignored(SIGPIPE) {
            return false;
        }
        let bit = 1u64 << (SIGPIPE - 1);
        if thread.pending & bit == 0 {
            thread.pipe_sender = 0;
        }
        thread.pending |= bit;
        !thread.is_blocked(SIGPIPE) && self.action(SIGPIPE).handler != SIG_DFL
    }

    pub fn take_default_pipe_for(&mut self, thread: &mut ThreadSignals) -> Option<u8> {
        self.take_default_for(thread, SIGPIPE)
    }

    /// Queue `sig` (e.g. SIGXFSZ) on `thread` and return `Some(sig)` if its
    /// unblocked default disposition terminates the process immediately.
    pub fn raise_and_take_default(&mut self, thread: &mut ThreadSignals, sig: u8) -> Option<u8> {
        let _ = self.queue_thread_signal(thread, sig, 0);
        self.take_default_for(thread, sig)
    }

    pub fn queue_thread_signal(
        &self,
        thread: &mut ThreadSignals,
        signal: u8,
        sender: u32,
    ) -> Result<(), i64> {
        if !(1..=MAX_SIGNALS as u8).contains(&signal) {
            return Err(-22);
        }
        let action = self.action(signal).handler;
        let ignored = signal != SIGKILL
            && signal != SIGSTOP
            && (action == SIG_IGN || (action == SIG_DFL && is_default_ignored(signal)));
        if !ignored || thread.is_blocked(signal) {
            let bit = 1u64 << (signal - 1);
            if signal == SIGRT_32 {
                let slot = thread.rt32_senders.get_mut(thread.rt32_len).ok_or(-11i64)?;
                *slot = sender;
                thread.rt32_len += 1;
            } else if signal == SIGRT_33 {
                let slot = thread.rt33_senders.get_mut(thread.rt33_len).ok_or(-11i64)?;
                *slot = sender;
                thread.rt33_len += 1;
            } else if thread.pending & bit == 0 {
                match signal {
                    SIGINT => thread.int_sender = sender,
                    SIGUSR1 => thread.usr1_sender = sender,
                    SIGUSR2 => thread.usr2_sender = sender,
                    SIGPIPE => thread.pipe_sender = sender,
                    _ => thread.term_sender = sender,
                }
            }
            thread.pending |= bit;
        }
        Ok(())
    }

    /// A blocked parent can observe this standard signal even with its
    /// default disposition. Preserve the first payload while it coalesces.
    pub fn queue_child_exit(&mut self, child: ChildExit) {
        if !self.is_ignored(SIGCHLD) && self.child_exit.is_none() {
            self.child_exit = Some(child);
        }
    }

    pub fn discard_child_exit(&mut self) {
        self.child_exit = None;
    }

    /// Select thread-directed pending signals before shared ones, as in the
    /// Linux dequeue path. SIGKILL and SIGSTOP cannot be accepted by the wait.
    /// Consuming SIGCHLD never releases the child's identity or exit status.
    pub fn take_waited(&mut self, thread: &mut ThreadSignals, set: u64) -> Option<SignalInfo> {
        let set = set & !UNMASKABLE_MASK;
        let direct = thread.pending & set;
        let shared = self.pending
            | if self.child_exit.is_some() {
                SIGCHLD_MASK
            } else {
                0
            };
        let candidates = if direct != 0 { direct } else { shared & set };
        if candidates == 0 {
            return None;
        }
        let number = candidates.trailing_zeros() as u8 + 1;
        if number == SIGCHLD {
            let child = self.child_exit.take().expect("pending child exit payload");
            let code = if child.wait_status & 0x7f == 0 { 1 } else { 2 }; // CLD_EXITED / CLD_KILLED.
            return Some(SignalInfo {
                number,
                code,
                sender: 0,
                addr: None,
                child: Some(child),
            });
        }
        let info = self.sender_info(thread, number, direct != 0);
        if direct != 0 {
            thread.consume_pending(number);
        } else {
            self.pending &= !(1u64 << (number - 1));
        }
        Some(info)
    }

    fn sender_info(&self, thread: &ThreadSignals, signal: u8, directed: bool) -> SignalInfo {
        let sender = if directed {
            thread.pending_sender(signal)
        } else {
            match signal {
                SIGINT => self.int_sender,
                SIGUSR1 => self.usr1_sender,
                SIGUSR2 => self.usr2_sender,
                SIGPIPE => self.pipe_sender,
                SIGTERM => self.term_sender,
                _ => 0,
            }
        };
        SignalInfo::from_sender(signal, sender, directed)
    }

    pub fn caught_for(&self, thread: &ThreadSignals) -> Option<(SigAction, SignalInfo)> {
        let check = |signal: u8| {
            if thread.is_blocked(signal) {
                return None;
            }
            let bit = 1u64 << (signal - 1);
            let directed = thread.pending & bit != 0;
            if !directed && self.pending & bit == 0 {
                return None;
            }
            let action = self.action(signal);
            if matches!(action.handler, SIG_DFL | SIG_IGN) {
                return None;
            }
            Some((action, self.sender_info(thread, signal, directed)))
        };
        if let Some(found) = CAUGHT_SIGNALS.into_iter().find_map(check) {
            return Some(found);
        }
        let unblocked = (self.pending | thread.pending) & !thread.mask;
        if unblocked == 0 {
            return None;
        }
        (1u8..=64)
            .filter(|&sig| unblocked & (1u64 << (sig - 1)) != 0)
            .find_map(check)
    }

    /// Inline handler-entry mask/oneshot update when the caller has already
    /// verified `self.pending == 0 && thread.pending == 0` (hot in-trap self-signal).
    #[inline(always)]
    pub fn enter_handler_no_pending(
        &mut self,
        thread: &mut ThreadSignals,
        signal: u8,
        action: SigAction,
    ) {
        let bit = 1u64 << (signal - 1);
        thread.mask |= action.mask & !UNMASKABLE_MASK;
        if action.flags & SA_NODEFER == 0 {
            thread.mask |= bit;
        }
        if action.flags & SA_RESETHAND != 0 {
            if let Some(table) = self.actions.as_mut() {
                table[usize::from(signal - 1)] = SigAction::default();
            }
        }
    }

    pub fn enter_handler_for(&mut self, thread: &mut ThreadSignals, signal: u8, action: SigAction) {
        let bit = 1u64 << (signal - 1);
        if thread.pending & bit != 0 {
            thread.consume_pending(signal);
        } else {
            self.pending &= !bit;
            match signal {
                SIGINT => self.int_sender = 0,
                SIGUSR1 => self.usr1_sender = 0,
                SIGUSR2 => self.usr2_sender = 0,
                SIGPIPE => self.pipe_sender = 0,
                _ => {}
            }
        }
        thread.mask |= action.mask & !UNMASKABLE_MASK;
        if action.flags & SA_NODEFER == 0 {
            thread.mask |= bit;
        }
        if action.flags & SA_RESETHAND != 0 {
            if let Some(table) = self.actions.as_mut() {
                table[usize::from(signal - 1)] = SigAction::default();
            }
        }
    }

    pub fn take_default_fatal_for(&mut self, thread: &mut ThreadSignals) -> Option<u8> {
        let pending = self.pending | thread.pending;
        if pending == 0 {
            return None;
        }
        if let Some(sig) = DEFAULT_FATAL
            .into_iter()
            .find_map(|signal| self.take_default_for(thread, signal))
        {
            return Some(sig);
        }
        (1u8..=64)
            .filter(|&sig| is_default_fatal(sig) && (pending & (1u64 << (sig - 1))) != 0)
            .find_map(|sig| self.take_default_for(thread, sig))
    }

    pub fn take_default_stop_for(&mut self, thread: &mut ThreadSignals) -> Option<u8> {
        const STOP_MASK: u64 = (1u64 << (SIGSTOP - 1))
            | (1u64 << (SIGTSTP - 1))
            | (1u64 << (SIGTTIN - 1))
            | (1u64 << (SIGTTOU - 1));
        let pending = (self.pending | thread.pending) & STOP_MASK;
        if pending == 0 {
            return None;
        }
        [SIGSTOP, SIGTSTP, SIGTTIN, SIGTTOU]
            .into_iter()
            .find_map(|sig| self.take_default_for(thread, sig))
    }

    pub fn discard_stop_signals(&mut self) {
        const STOP_MASK: u64 = (1u64 << (SIGSTOP - 1))
            | (1u64 << (SIGTSTP - 1))
            | (1u64 << (SIGTTIN - 1))
            | (1u64 << (SIGTTOU - 1));
        self.pending &= !STOP_MASK;
    }

    pub fn discard_cont_signal(&mut self) {
        self.pending &= !(1u64 << (SIGCONT - 1));
    }

    pub fn alarm_terminates_for(&self, thread: &ThreadSignals) -> bool {
        !thread.is_blocked(SIGALRM) && self.action(SIGALRM).handler == SIG_DFL
    }

    /// Dequeue one pending signal matching `mask` for `signalfd(2)` read.
    pub fn take_signalfd_for(
        &mut self,
        thread: &mut ThreadSignals,
        mask: u64,
    ) -> Option<(u8, u32)> {
        let matched = (self.pending | thread.pending) & mask;
        if matched == 0 {
            return None;
        }
        let sig = (matched.trailing_zeros() + 1) as u8;
        let bit = 1u64 << (sig - 1);
        let sender = if thread.pending & bit != 0 {
            thread.consume_pending(sig);
            match sig {
                SIGINT => thread.int_sender,
                SIGUSR1 => thread.usr1_sender,
                SIGUSR2 => thread.usr2_sender,
                SIGPIPE => thread.pipe_sender,
                _ => thread.term_sender,
            }
        } else {
            self.pending &= !bit;
            match sig {
                SIGINT => self.int_sender,
                SIGUSR1 => self.usr1_sender,
                SIGUSR2 => self.usr2_sender,
                SIGPIPE => self.pipe_sender,
                _ => self.term_sender,
            }
        };
        Some((sig, sender))
    }

    pub fn rt_sigprocmask_for(
        &self,
        thread: &mut ThreadSignals,
        memory: &mut impl SignalMemory,
        how: i32,
        set: usize,
        oldset: usize,
        sigsetsize: usize,
    ) -> i64 {
        if sigsetsize != SIGSET_BYTES {
            return -22;
        }
        if set != 0 && !matches!(how, SIG_BLOCK | SIG_UNBLOCK | SIG_SETMASK) {
            return -22;
        }
        if oldset != 0 && !memory.check_writable(oldset, SIGSET_BYTES) {
            return -14;
        }
        let next_mask = if set != 0 {
            let mut bytes = [0u8; SIGSET_BYTES];
            if !memory.read_slice(set, &mut bytes) {
                return -14;
            }
            let incoming = u64::from_le_bytes(bytes) & !UNMASKABLE_MASK;
            Some(match how {
                SIG_BLOCK => thread.mask | incoming,
                SIG_UNBLOCK => thread.mask & !incoming,
                SIG_SETMASK => incoming,
                _ => unreachable!(),
            })
        } else {
            None
        };
        if oldset != 0 && !memory.write_slice(oldset, &thread.mask.to_le_bytes()) {
            return -14;
        }
        if let Some(updated) = next_mask {
            thread.mask = updated;
        }
        0
    }

    /// Apply a pre-validated `rt_sigprocmask` mask update directly to `thread`
    /// without going through `SignalMemory`, returning the previous mask.
    #[inline]
    pub fn apply_sigprocmask_raw(
        thread: &mut ThreadSignals,
        how: i32,
        incoming: Option<u64>,
    ) -> Result<u64, i64> {
        let old = thread.mask;
        if let Some(raw) = incoming {
            let masked = raw & !UNMASKABLE_MASK;
            let updated = match how {
                SIG_BLOCK => old | masked,
                SIG_UNBLOCK => old & !masked,
                SIG_SETMASK => masked,
                _ => return Err(-22),
            };
            thread.mask = updated;
        }
        Ok(old)
    }

    fn take_default_for(&mut self, thread: &mut ThreadSignals, signal: u8) -> Option<u8> {
        let bit = 1u64 << (signal - 1);
        if thread.is_blocked(signal) || ((thread.pending & bit == 0) && (self.pending & bit == 0)) {
            return None;
        }
        let action = self.action(signal).handler;
        if matches!(action, SIG_DFL | SIG_IGN) {
            if thread.pending & bit != 0 {
                thread.consume_pending(signal);
            } else {
                self.pending &= !bit;
            }
        }
        (action == SIG_DFL).then_some(signal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn realtime_32_and_33_preserve_sender_fifo_mask_and_capacity() {
        for sig in [SIGRT_32, SIGRT_33] {
            let mut proc_sig = SignalState::new();
            let mut target = ThreadSignals::new();
            let other = ThreadSignals::new();
            let mut memory = VecMemory::new(128);
            let action = SigAction {
                handler: 0x1234,
                flags: 4,
                mask: 0,
            };
            memory.data[16..40].copy_from_slice(&action.to_bytes());
            assert_eq!(proc_sig.rt_sigaction(&mut memory, sig.into(), 16, 0, 8), 0);
            let bit = 1u64 << (sig - 1);
            target.restore_mask(bit);
            for sender in 1..=RT_QUEUE_CAPACITY as u32 {
                assert_eq!(
                    proc_sig.queue_thread_signal(&mut target, sig, sender),
                    Ok(())
                );
            }
            assert_eq!(proc_sig.queue_thread_signal(&mut target, sig, 90), Err(-11));
            assert!(proc_sig.caught_for(&target).is_none());
            assert!(proc_sig.caught_for(&other).is_none());
            let first = proc_sig.take_waited(&mut target, bit).unwrap();
            assert_eq!((first.number, first.sender, first.code), (sig, 1, -6));

            target.restore_mask(0);
            let (caught, info) = proc_sig.caught_for(&target).unwrap();
            assert_eq!((caught, info.sender), (action, 2));
            proc_sig.enter_handler_for(&mut target, info.number, caught);
            assert!(target.is_blocked(sig));
            for sender in 3..=RT_QUEUE_CAPACITY as u32 {
                assert_eq!(
                    proc_sig.take_waited(&mut target, bit).unwrap().sender,
                    sender
                );
            }
            assert!(proc_sig.take_waited(&mut target, bit).is_none());
            assert_eq!(proc_sig.queue_thread_signal(&mut target, sig, 91), Ok(()));
            target.discard_pending(sig);
            assert!(proc_sig.take_waited(&mut target, bit).is_none());
        }
    }

    #[test]
    fn synchronous_wait_consumes_direct_then_coalesced_child_without_fork_inheritance() {
        let mut process = SignalState::new();
        let mut thread = ThreadSignals::new();
        let child = ChildExit {
            pid: 42,
            wait_status: 23 << 8,
            user_time: 123,
            system_time: 4,
        };
        process.queue_child_exit(child);
        process.queue_child_exit(ChildExit { pid: 43, ..child });
        let mut forked = process.fork_copy().unwrap();
        assert!(forked.take_waited(&mut thread, SIGCHLD_MASK).is_none());

        process
            .queue_thread_signal(&mut thread, SIGTERM, 5)
            .unwrap();
        let selection = SIGCHLD_MASK | (1 << (SIGTERM - 1));
        let directed = process.take_waited(&mut thread, selection).unwrap();
        assert_eq!(directed.number, SIGTERM);
        assert_eq!(directed.code, -6);
        assert_eq!(directed.sender, 5);

        let waited = process.take_waited(&mut thread, selection).unwrap();
        assert_eq!(waited.child, Some(child));
        let bytes = waited.to_bytes();
        assert_eq!(i32::from_le_bytes(bytes[24..28].try_into().unwrap()), 23);
        assert_eq!(i64::from_le_bytes(bytes[32..40].try_into().unwrap()), 123);
        assert!(bytes[48..].iter().all(|&byte| byte == 0));
        assert!(process.take_waited(&mut thread, selection).is_none());
    }

    #[test]
    fn blocked_ignored_term_becomes_fatal_if_defaulted_before_unmasking() {
        let mut mem = VecMemory::new(256);
        let bit = 1u64 << (SIGTERM - 1);
        mem.data[16..24].copy_from_slice(&bit.to_le_bytes());
        mem.data[32..56].copy_from_slice(
            &SigAction {
                handler: SIG_IGN,
                ..SigAction::default()
            }
            .to_bytes(),
        );
        let mut task = SignalState::new();
        assert_eq!(task.rt_sigaction(&mut mem, i32::from(SIGTERM), 32, 0, 8), 0);
        assert_eq!(task.queue_termination(SIGTERM, 1), Ok(()));
        assert_eq!(task.pending, 0);

        assert_eq!(task.rt_sigprocmask(&mut mem, SIG_BLOCK, 16, 0, 8), 0);
        assert_eq!(task.queue_termination(SIGTERM, 1), Ok(()));
        assert_eq!(task.queue_termination(SIGTERM, 2), Ok(()));
        assert_eq!(task.take_default_fatal(), None);
        assert_eq!(task.pending, bit);

        mem.data[32..56].copy_from_slice(&SigAction::default().to_bytes());
        assert_eq!(task.rt_sigaction(&mut mem, i32::from(SIGTERM), 32, 0, 8), 0);
        let mut child = task.fork_copy().unwrap();
        assert_eq!(child.rt_sigprocmask(&mut mem, SIG_UNBLOCK, 16, 0, 8), 0);
        assert_eq!(child.take_default_fatal(), None);
        assert_eq!(task.rt_sigprocmask(&mut mem, SIG_UNBLOCK, 16, 0, 8), 0);
        assert_eq!(task.take_default_fatal(), Some(SIGTERM));
        assert_eq!(task.take_default_fatal(), None);
    }

    #[test]
    fn exec_resets_caught_but_preserves_ignored_mask_and_pending() {
        let mut s = SignalState::new();
        s.mask = 1 << (SIGPIPE - 1);
        s.pending = s.mask;
        let mut table = alloc_table().unwrap();
        table[9] = SigAction {
            handler: 0x1234,
            flags: 4,
            mask: 8,
        };
        table[11] = SigAction {
            handler: SIG_IGN,
            flags: 0,
            mask: 0,
        };
        s.actions = Some(table);
        s.exec_reset();
        assert_eq!(s.mask, 1 << (SIGPIPE - 1));
        assert_eq!(s.pending, s.mask);
        let t = s.actions.unwrap();
        assert_eq!(t[9], SigAction::default());
        assert_eq!(t[11].handler, SIG_IGN);
    }
    #[test]
    fn blocked_pipe_survives_until_unmask_but_not_fork_or_ignore() {
        let mut mem = VecMemory::new(256);
        let mut state = SignalState::new();
        mem.data[16..24].copy_from_slice(&(1u64 << (SIGPIPE - 1)).to_le_bytes());
        assert_eq!(state.rt_sigprocmask(&mut mem, SIG_BLOCK, 16, 0, 8), 0);
        assert!(!state.raise_pipe());
        assert_eq!(state.take_default_pipe(), None);
        let mut child = state.fork_copy().unwrap();
        assert_eq!(child.rt_sigprocmask(&mut mem, SIG_UNBLOCK, 16, 0, 8), 0);
        assert_eq!(child.take_default_pipe(), None);
        assert_eq!(state.rt_sigprocmask(&mut mem, SIG_UNBLOCK, 16, 1, 8), -14);
        assert_eq!(state.take_default_pipe(), None);
        assert_eq!(state.rt_sigprocmask(&mut mem, SIG_UNBLOCK, 16, 0, 8), 0);
        assert_eq!(state.take_default_pipe(), Some(SIGPIPE));
        assert_eq!(state.take_default_pipe(), None);
        assert_eq!(state.rt_sigprocmask(&mut mem, SIG_BLOCK, 16, 0, 8), 0);
        state.raise_pipe();
        mem.data[32..56].copy_from_slice(
            &SigAction {
                handler: SIG_IGN,
                ..SigAction::default()
            }
            .to_bytes(),
        );
        assert_eq!(state.rt_sigaction(&mut mem, 13, 32, 0, 8), 0);
        assert!(!state.raise_pipe());
        mem.data[32..56].copy_from_slice(&SigAction::default().to_bytes());
        state.rt_sigaction(&mut mem, 13, 32, 0, 8);
        state.rt_sigprocmask(&mut mem, SIG_UNBLOCK, 16, 0, 8);
        assert_eq!(state.take_default_pipe(), None);
    }

    struct VecMemory {
        data: Vec<u8>,
        read_only_from: usize,
    }

    impl VecMemory {
        fn new(size: usize) -> Self {
            Self {
                data: vec![0; size],
                read_only_from: size,
            }
        }
        fn check_range(&self, address: usize, length: usize) -> bool {
            address
                .checked_add(length)
                .is_some_and(|end| address >= 8 && end <= self.data.len())
        }
    }

    impl SignalMemory for VecMemory {
        fn check_writable(&self, address: usize, length: usize) -> bool {
            self.check_range(address, length) && address + length <= self.read_only_from
        }
        fn read_slice(&self, address: usize, out: &mut [u8]) -> bool {
            if !self.check_range(address, out.len()) {
                return false;
            }
            out.copy_from_slice(&self.data[address..address + out.len()]);
            true
        }
        fn write_slice(&mut self, address: usize, data: &[u8]) -> bool {
            if !self.check_writable(address, data.len()) {
                return false;
            }
            self.data[address..address + data.len()].copy_from_slice(data);
            true
        }
    }

    #[test]
    fn sigprocmask_updates_retrieves_strips_unmaskables_and_rolls_back_errors() {
        let mut mem = VecMemory::new(256);
        mem.read_only_from = 200;
        let mut state = SignalState::new();

        assert_eq!(state.rt_sigprocmask(&mut mem, SIG_BLOCK, 16, 32, 4), -22);
        assert_eq!(state.rt_sigprocmask(&mut mem, 99, 16, 32, 8), -22);
        assert_eq!(state.rt_sigprocmask(&mut mem, SIG_BLOCK, 1, 32, 8), -14);
        assert_eq!(state.rt_sigprocmask(&mut mem, SIG_BLOCK, 16, 200, 8), -14);

        let want = (1u64 << (SIGPIPE - 1)) | UNMASKABLE_MASK | (1u64 << 63);
        mem.data[16..24].copy_from_slice(&want.to_le_bytes());
        assert_eq!(state.rt_sigprocmask(&mut mem, SIG_BLOCK, 16, 32, 8), 0);
        assert_eq!(u64::from_le_bytes(mem.data[32..40].try_into().unwrap()), 0);
        assert_eq!(state.mask(), (1u64 << (SIGPIPE - 1)) | (1u64 << 63));
        assert!(state.is_blocked(SIGPIPE));
        assert!(!state.is_blocked(SIGKILL));
        assert!(!state.is_blocked(SIGSTOP));

        // When set == 0, `how` is ignored and current mask is returned in oldset.
        assert_eq!(state.rt_sigprocmask(&mut mem, 999, 0, 48, 8), 0);
        assert_eq!(
            u64::from_le_bytes(mem.data[48..56].try_into().unwrap()),
            state.mask()
        );

        let unblock = 1u64 << (SIGPIPE - 1);
        mem.data[64..72].copy_from_slice(&unblock.to_le_bytes());
        assert_eq!(state.rt_sigprocmask(&mut mem, SIG_UNBLOCK, 64, 80, 8), 0);
        assert_eq!(state.mask(), 1u64 << 63);
        assert!(!state.is_blocked(SIGPIPE));

        mem.data[96..104].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(state.rt_sigprocmask(&mut mem, SIG_SETMASK, 96, 0, 8), 0);
        assert_eq!(state.mask(), u64::MAX & !UNMASKABLE_MASK);
    }

    #[test]
    fn sigaction_enforces_abi_unmaskables_and_fork_isolation() {
        let mut mem = VecMemory::new(256);
        mem.read_only_from = 200;
        let mut parent = SignalState::new();

        assert_eq!(parent.rt_sigaction(&mut mem, 0, 16, 48, 8), -22);
        assert_eq!(parent.rt_sigaction(&mut mem, 65, 16, 48, 8), -22);
        assert_eq!(parent.rt_sigaction(&mut mem, 15, 16, 48, 16), -22);
        assert_eq!(parent.rt_sigaction(&mut mem, 15, 16, 200, 8), -14);
        assert_eq!(parent.rt_sigaction(&mut mem, 15, 1, 48, 8), -14);

        // Querying SIGKILL/SIGSTOP with act == 0 succeeds; setting act != 0 fails EINVAL.
        assert_eq!(
            parent.rt_sigaction(&mut mem, i32::from(SIGKILL), 0, 48, 8),
            0
        );
        assert_eq!(
            parent.rt_sigaction(&mut mem, i32::from(SIGKILL), 16, 48, 8),
            -22
        );
        assert_eq!(
            parent.rt_sigaction(&mut mem, i32::from(SIGSTOP), 16, 0, 8),
            -22
        );

        let act = SigAction {
            handler: SIG_IGN,
            flags: 0x1000_0000,
            mask: (1u64 << 1) | UNMASKABLE_MASK,
        };
        mem.data[16..40].copy_from_slice(&act.to_bytes());
        assert_eq!(
            parent.rt_sigaction(&mut mem, i32::from(SIGPIPE), 16, 48, 8),
            0
        );
        assert_eq!(&mem.data[48..72], &SigAction::default().to_bytes());
        assert!(parent.is_ignored(SIGPIPE));
        assert_eq!(
            parent.action(SIGPIPE),
            SigAction {
                handler: SIG_IGN,
                flags: 0x1000_0000,
                mask: 1u64 << 1,
            }
        );

        let mut child = parent.fork_copy().unwrap();
        assert!(child.is_ignored(SIGPIPE));
        mem.data[16..40].copy_from_slice(&SigAction::default().to_bytes());
        assert_eq!(
            child.rt_sigaction(&mut mem, i32::from(SIGPIPE), 16, 80, 8),
            0
        );
        assert!(!child.is_ignored(SIGPIPE));
        assert!(parent.is_ignored(SIGPIPE));

        parent.clear();
        assert!(!parent.is_ignored(SIGPIPE));
        assert_eq!(parent.mask(), 0);
    }

    #[test]
    fn caught_sigpipe_delivers_after_raise_or_unmask_and_resets_across_fork() {
        let mut mem = VecMemory::new(256);
        let handler_act = SigAction {
            handler: 0x2000,
            flags: SA_RESETHAND,
            mask: 1 << (SIGINT - 1),
        };
        mem.data[16..40].copy_from_slice(&handler_act.to_bytes());
        let pipe_bit = 1u64 << (SIGPIPE - 1);
        mem.data[48..56].copy_from_slice(&pipe_bit.to_le_bytes());

        let mut state = SignalState::new();
        assert_eq!(
            state.rt_sigaction(&mut mem, i32::from(SIGPIPE), 16, 0, 8),
            0
        );
        assert_eq!(state.rt_sigprocmask(&mut mem, SIG_BLOCK, 48, 0, 8), 0);
        assert!(!state.raise_pipe());
        assert_eq!(state.take_default_pipe(), None);
        assert_eq!(state.caught(), None);

        let fork_child = state.fork_copy().unwrap();
        assert_eq!(fork_child.caught(), None);

        // Unblocking a pending caught SIGPIPE succeeds and surfaces caught().
        assert_eq!(state.rt_sigprocmask(&mut mem, SIG_UNBLOCK, 48, 0, 8), 0);
        let (sig, action, sender) = state.caught().expect("caught pending sigpipe");
        assert_eq!((sig, action.handler, sender), (SIGPIPE, 0x2000, 0));

        state.enter_handler(sig, action);
        assert_eq!(state.caught(), None);
        assert_eq!(state.mask(), pipe_bit | (1 << (SIGINT - 1)));
        assert_eq!(state.action(SIGPIPE), SigAction::default());
        assert_eq!(state.take_default_pipe(), None);
    }

    #[test]
    fn threads_share_actions_with_independent_masks_and_pending() {
        let mut mem = VecMemory::new(256);
        let pipe_bit = 1u64 << (SIGPIPE - 1);
        mem.data[16..24].copy_from_slice(&pipe_bit.to_le_bytes());
        mem.data[32..56].copy_from_slice(
            &SigAction {
                handler: 0x4000,
                ..SigAction::default()
            }
            .to_bytes(),
        );
        let mut proc_sig = SignalState::new();
        let mut t1 = ThreadSignals::new();
        let mut t2 = ThreadSignals::new();
        assert_eq!(
            proc_sig.rt_sigaction(&mut mem, i32::from(SIGPIPE), 32, 0, 8),
            0
        );
        assert_eq!(
            proc_sig.rt_sigprocmask_for(&mut t1, &mut mem, SIG_BLOCK, 16, 0, 8),
            0
        );
        assert!(!proc_sig.raise_pipe_for(&mut t1));
        assert!(proc_sig.raise_pipe_for(&mut t2));
        assert!(proc_sig.caught_for(&t1).is_none());
        let (action, info) = proc_sig.caught_for(&t2).expect("t2 caught");
        let sig = info.number;
        assert_eq!((sig, action.handler), (SIGPIPE, 0x4000));
        assert_eq!(info.to_bytes()[8..12], 0i32.to_le_bytes());
        proc_sig.enter_handler_for(&mut t2, sig, action);
        assert!(proc_sig.caught_for(&t2).is_none());
        assert_eq!(
            proc_sig.rt_sigprocmask_for(&mut t1, &mut mem, SIG_UNBLOCK, 16, 0, 8),
            0
        );
        assert!(proc_sig.caught_for(&t1).is_some());
    }

    #[test]
    fn discard_pending_and_blocked_ignore_preserve_linux_semantics() {
        let mut mem = VecMemory::new(256);
        let pipe_bit = 1u64 << (SIGPIPE - 1);
        mem.data[16..24].copy_from_slice(&pipe_bit.to_le_bytes());
        mem.data[32..56].copy_from_slice(
            &SigAction {
                handler: SIG_IGN,
                ..SigAction::default()
            }
            .to_bytes(),
        );
        let mut proc_sig = SignalState::new();
        let mut thread = ThreadSignals::new();
        assert_eq!(
            proc_sig.rt_sigprocmask_for(&mut thread, &mut mem, SIG_BLOCK, 16, 0, 8),
            0
        );
        assert!(!proc_sig.raise_pipe_for(&mut thread));
        assert_eq!(
            proc_sig.rt_sigaction(&mut mem, i32::from(SIGPIPE), 32, 0, 8),
            0
        );
        thread.discard_pending(SIGPIPE);
        assert_eq!(
            proc_sig.rt_sigaction(&mut mem, i32::from(SIGPIPE), 64, 0, 8),
            0
        );
        assert_eq!(
            proc_sig.rt_sigprocmask_for(&mut thread, &mut mem, SIG_UNBLOCK, 16, 0, 8),
            0
        );
        assert_eq!(proc_sig.take_default_pipe_for(&mut thread), None);

        assert_eq!(
            proc_sig.rt_sigaction(&mut mem, i32::from(SIGPIPE), 32, 0, 8),
            0
        );
        assert_eq!(
            proc_sig.queue_termination_with_blocked(SIGPIPE, 42, false),
            Ok(())
        );
        assert_eq!(proc_sig.take_default_pipe_for(&mut thread), None);
        assert_eq!(
            proc_sig.queue_termination_with_blocked(SIGPIPE, 42, true),
            Ok(())
        );
        assert_eq!(
            proc_sig.rt_sigaction(&mut mem, i32::from(SIGPIPE), 64, 0, 8),
            0
        );
        assert_eq!(proc_sig.take_default_pipe_for(&mut thread), Some(SIGPIPE));
    }

    #[test]
    fn caught_sigalrm_is_delivered_with_si_kernel() {
        let mut proc_sig = SignalState::new();
        let thread = ThreadSignals::new();
        let mut mem = VecMemory::new(128);
        mem.data[32..56].copy_from_slice(
            &SigAction {
                handler: 0x4000,
                ..SigAction::default()
            }
            .to_bytes(),
        );
        assert_eq!(
            proc_sig.rt_sigaction(&mut mem, i32::from(SIGALRM), 32, 0, 8),
            0
        );
        proc_sig.raise_alarm();
        assert!(!proc_sig.alarm_terminates_for(&thread));
        let (action, info) = proc_sig.caught_for(&thread).expect("caught SIGALRM");
        assert_eq!(info.number, SIGALRM);
        assert_eq!(action.handler, 0x4000);
        assert_eq!(info.to_bytes()[8..12], 0x80i32.to_le_bytes());
    }
}
