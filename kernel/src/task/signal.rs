//! Per-task Linux signal mask, pending bits, and action registration.
//!
//! Each single-threaded process owns its `sigmask` and lazy-allocated
//! `[SigAction; 64]` table, inherited across `fork()` and released on stop.
//! SIGINT and SIGPIPE can enter user handlers; other caught actions are recorded,
//! and default fatal SIGINT/SIGTERM, SIGPIPE and SIGALRM terminate as `Signaled`.

use alloc::{boxed::Box, vec::Vec};

pub const MAX_SIGNALS: usize = 64;
pub const SIGSET_BYTES: usize = 8;
pub const SIGACTION_BYTES: usize = 24;

pub const SIG_DFL: u64 = 0;
pub const SIG_IGN: u64 = 1;
pub const SIGINT: u8 = 2;
pub const SIGKILL: u8 = 9;
pub const SIGSEGV: u8 = 11;
pub const SIGPIPE: u8 = 13;
pub const SIGALRM: u8 = 14;
pub const SIGTERM: u8 = 15;
pub const SIGSTOP: u8 = 19;

pub const SIG_BLOCK: i32 = 0;
pub const SIG_UNBLOCK: i32 = 1;
pub const SIG_SETMASK: i32 = 2;

const UNMASKABLE_MASK: u64 = (1u64 << (SIGKILL - 1)) | (1u64 << (SIGSTOP - 1));
const DEFAULT_FATAL: [u8; 4] = [SIGINT, SIGPIPE, SIGALRM, SIGTERM];
const CAUGHT_SIGNALS: [u8; 2] = [SIGINT, SIGPIPE];
// Linux asm-generic signal flags, common to RV64 and LA64.
const SA_NODEFER: u64 = 0x4000_0000;
const SA_RESETHAND: u64 = 0x8000_0000;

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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SigAction {
    pub handler: u64,
    pub flags: u64,
    pub mask: u64,
}

impl SigAction {
    fn from_bytes(bytes: &[u8; SIGACTION_BYTES]) -> Self {
        Self {
            handler: u64::from_le_bytes(bytes[0..8].try_into().expect("handler")),
            flags: u64::from_le_bytes(bytes[8..16].try_into().expect("flags")),
            mask: u64::from_le_bytes(bytes[16..24].try_into().expect("mask")) & !UNMASKABLE_MASK,
        }
    }

    fn to_bytes(self) -> [u8; SIGACTION_BYTES] {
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
    pipe_sender: u32,
}

impl ThreadSignals {
    pub const fn new() -> Self {
        Self {
            mask: 0,
            pending: 0,
            int_sender: 0,
            pipe_sender: 0,
        }
    }

    pub const fn forked(mask: u64) -> Self {
        Self {
            mask,
            pending: 0,
            int_sender: 0,
            pipe_sender: 0,
        }
    }

    pub fn mask(&self) -> u64 {
        self.mask
    }

    pub fn restore_mask(&mut self, mask: u64) {
        self.mask = mask & !UNMASKABLE_MASK;
    }

    pub fn is_blocked(&self, signum: u8) -> bool {
        (1..=MAX_SIGNALS as u8).contains(&signum) && (self.mask & (1u64 << (signum - 1))) != 0
    }

    pub fn clear(&mut self) {
        self.mask = 0;
        self.pending = 0;
        self.int_sender = 0;
        self.pipe_sender = 0;
    }

    pub fn discard_pending(&mut self, signum: u8) {
        if (1..=MAX_SIGNALS as u8).contains(&signum) {
            self.pending &= !(1u64 << (signum - 1));
            if signum == SIGINT {
                self.int_sender = 0;
            } else if signum == SIGPIPE {
                self.pipe_sender = 0;
            }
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
    pipe_sender: u32,
    actions: Option<Box<[SigAction; MAX_SIGNALS]>>,
}

impl SignalState {
    pub const fn new() -> Self {
        Self {
            mask: 0,
            pending: 0,
            int_sender: 0,
            pipe_sender: 0,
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
            pipe_sender: 0,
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
        self.pipe_sender = 0;
        self.actions = None;
    }

    pub fn mask(&self) -> u64 {
        self.mask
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
        if !matches!(signal, SIGINT | SIGTERM | SIGPIPE) {
            return Err(-95);
        }
        let action = self.action(signal).handler;
        if !matches!(signal, SIGINT | SIGPIPE) && action != SIG_DFL && action != SIG_IGN {
            return Err(-95); // Delivering a caught signal needs a user frame.
        }
        if action != SIG_IGN || blocked {
            let bit = 1u64 << (signal - 1);
            if self.pending & bit == 0 {
                if signal == SIGINT {
                    self.int_sender = sender;
                } else if signal == SIGPIPE {
                    self.pipe_sender = sender;
                }
            }
            self.pending |= bit;
        }
        Ok(())
    }

    /// Snapshot an unmasked caught signal before frame construction. For a
    /// coalesced standard signal, keep the original sender.
    pub fn caught(&self) -> Option<(u8, SigAction, u32)> {
        CAUGHT_SIGNALS.into_iter().find_map(|signal| {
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
                SIGPIPE => self.pipe_sender,
                _ => 0,
            };
            Some((signal, action, sender))
        })
    }

    /// Commit the saved action only after writing the complete user frame.
    pub fn enter_handler(&mut self, signal: u8, action: SigAction) {
        let bit = 1u64 << (signal - 1);
        self.pending &= !bit;
        if signal == SIGINT {
            self.int_sender = 0;
        } else if signal == SIGPIPE {
            self.pipe_sender = 0;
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
        if let Some(mask) = next_mask {
            for signal in [SIGALRM, SIGTERM] {
                let bit = 1u64 << (signal - 1);
                let handler = self.action(signal).handler;
                if self.pending & bit != 0
                    && mask & bit == 0
                    && handler != SIG_DFL
                    && handler != SIG_IGN
                {
                    // Would require a real user signal frame.
                    return -95;
                }
            }
        }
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
            pipe_sender: 0,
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

    pub fn queue_thread_signal(
        &self,
        thread: &mut ThreadSignals,
        signal: u8,
        sender: u32,
    ) -> Result<(), i64> {
        if !matches!(signal, SIGINT | SIGTERM | SIGPIPE) {
            return Err(-95);
        }
        let action = self.action(signal).handler;
        if !matches!(signal, SIGINT | SIGPIPE) && action != SIG_DFL && action != SIG_IGN {
            return Err(-95);
        }
        if action != SIG_IGN || thread.is_blocked(signal) {
            let bit = 1u64 << (signal - 1);
            if thread.pending & bit == 0 {
                if signal == SIGINT {
                    thread.int_sender = sender;
                } else if signal == SIGPIPE {
                    thread.pipe_sender = sender;
                }
            }
            thread.pending |= bit;
        }
        Ok(())
    }

    pub fn caught_for(&self, thread: &ThreadSignals) -> Option<(u8, SigAction, u32)> {
        CAUGHT_SIGNALS.into_iter().find_map(|signal| {
            if thread.is_blocked(signal) {
                return None;
            }
            let bit = 1u64 << (signal - 1);
            let thread_has = thread.pending & bit != 0;
            let proc_has = self.pending & bit != 0;
            if !thread_has && !proc_has {
                return None;
            }
            let action = self.action(signal);
            if matches!(action.handler, SIG_DFL | SIG_IGN) {
                return None;
            }
            let sender = if thread_has {
                match signal {
                    SIGINT => thread.int_sender,
                    SIGPIPE => thread.pipe_sender,
                    _ => 0,
                }
            } else {
                match signal {
                    SIGINT => self.int_sender,
                    SIGPIPE => self.pipe_sender,
                    _ => 0,
                }
            };
            Some((signal, action, sender))
        })
    }

    pub fn enter_handler_for(&mut self, thread: &mut ThreadSignals, signal: u8, action: SigAction) {
        let bit = 1u64 << (signal - 1);
        if thread.pending & bit != 0 {
            thread.pending &= !bit;
            if signal == SIGINT {
                thread.int_sender = 0;
            } else if signal == SIGPIPE {
                thread.pipe_sender = 0;
            }
        } else {
            self.pending &= !bit;
            if signal == SIGINT {
                self.int_sender = 0;
            } else if signal == SIGPIPE {
                self.pipe_sender = 0;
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
        DEFAULT_FATAL
            .into_iter()
            .find_map(|signal| self.take_default_for(thread, signal))
    }

    pub fn alarm_terminates_for(&self, thread: &ThreadSignals) -> bool {
        !thread.is_blocked(SIGALRM) && self.action(SIGALRM).handler == SIG_DFL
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
        if let Some(mask) = next_mask {
            for signal in [SIGALRM, SIGTERM] {
                let bit = 1u64 << (signal - 1);
                let handler = self.action(signal).handler;
                if (self.pending & bit != 0 || thread.pending & bit != 0)
                    && mask & bit == 0
                    && handler != SIG_DFL
                    && handler != SIG_IGN
                {
                    return -95;
                }
            }
        }
        if oldset != 0 && !memory.write_slice(oldset, &thread.mask.to_le_bytes()) {
            return -14;
        }
        if let Some(updated) = next_mask {
            thread.mask = updated;
        }
        0
    }

    fn take_default_for(&mut self, thread: &mut ThreadSignals, signal: u8) -> Option<u8> {
        let bit = 1u64 << (signal - 1);
        if thread.is_blocked(signal) || ((thread.pending & bit == 0) && (self.pending & bit == 0)) {
            return None;
        }
        let action = self.action(signal).handler;
        if matches!(action, SIG_DFL | SIG_IGN) {
            if thread.pending & bit != 0 {
                thread.pending &= !bit;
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
        assert_eq!(proc_sig.caught_for(&t1), None);
        let (sig, action, _) = proc_sig.caught_for(&t2).expect("t2 caught");
        assert_eq!((sig, action.handler), (SIGPIPE, 0x4000));
        proc_sig.enter_handler_for(&mut t2, sig, action);
        assert_eq!(proc_sig.caught_for(&t2), None);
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
}
