//! Per-CPU interval sampling. SIE stays off, no nested supervisor
//! handler touches this state, and all functions finish before U reentry.
//! Atomics avoid references/unsafe; they do not make this an SMP accountant.
//! U/S boundaries are sampled at Rust entry/return, including small assembly
//! prologue/epilogue attribution error. Firmware/host scheduling is not split.
use core::sync::atomic::{AtomicU64, AtomicU8, Ordering::Relaxed};
use gensokyo::task::accounting::Cpu;
use gensokyo::task::accounting::{Phase, Session};
static PHASE: gensokyo::boot::CpuLocal<AtomicU8> = gensokyo::cpu_local!(AtomicU8::new(0));
static STAMP: gensokyo::boot::CpuLocal<AtomicU64> = gensokyo::cpu_local!(AtomicU64::new(0));
static USER: gensokyo::boot::CpuLocal<AtomicU64> = gensokyo::cpu_local!(AtomicU64::new(0));
static SYSTEM: gensokyo::boot::CpuLocal<AtomicU64> = gensokyo::cpu_local!(AtomicU64::new(0));
fn load() -> Session {
    Session {
        phase: match PHASE.load(Relaxed) {
            0 => Phase::Off,
            1 => Phase::User,
            _ => Phase::Kernel,
        },
        stamp: STAMP.load(Relaxed),
        used: Cpu {
            user: USER.load(Relaxed),
            system: SYSTEM.load(Relaxed),
        },
    }
}
fn store(s: Session) {
    STAMP.store(s.stamp, Relaxed);
    USER.store(s.used.user, Relaxed);
    SYSTEM.store(s.used.system, Relaxed);
    PHASE.store(
        match s.phase {
            Phase::Off => 0,
            Phase::User => 1,
            Phase::Kernel => 2,
        },
        Relaxed,
    );
}
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn begin() {
    assert_eq!(PHASE.load(Relaxed), 0);
    store(Session {
        phase: Phase::Kernel,
        stamp: crate::arch::time::ticks(),
        used: Cpu::default(),
    });
}
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn begin_user_at(now: u64) {
    assert_eq!(PHASE.load(Relaxed), 0);
    store(Session {
        phase: Phase::User,
        stamp: now,
        used: Cpu::default(),
    });
}
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
#[inline]
pub fn last_stamp() -> u64 {
    STAMP.load(Relaxed)
}
pub fn user() {
    switch(Phase::User);
}
pub fn kernel() {
    switch(Phase::Kernel);
}
fn switch(to: Phase) {
    let mut s = load();
    if s.phase != Phase::Off && s.phase != to {
        s.transition(to, crate::arch::time::ticks());
        store(s);
    }
}
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn snapshot() -> Cpu {
    let mut s = load();
    s.transition(s.phase, crate::arch::time::ticks());
    s.used
}
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn finish() -> Cpu {
    finish_at(crate::arch::time::ticks())
}
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn finish_at(now: u64) -> Cpu {
    let mut s = load();
    s.transition(Phase::Off, now);
    store(s);
    s.used
}
