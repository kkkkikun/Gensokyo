//! Before paging, exchange one numbered request at a time. The sequence
//! publishes the data; the physical interrupt proves that a sleeping CPU
//! can receive a notification. Neither side holds a lock across a wait.
use super::{machine, time};
use crate::arch::local::{header, Header};
use core::{
    arch::global_asm,
    mem::offset_of,
    ptr::addr_of,
    sync::atomic::{
        AtomicUsize,
        Ordering::{Acquire, Relaxed, Release},
    },
};

#[cfg(target_arch = "riscv64")]
global_asm!(include_str!("../arch/riscv64/boot_irq.S"),frame=const offset_of!(Header,frame),ticks=const offset_of!(Header,ticks),ipis=const offset_of!(Header,ipis));
#[cfg(target_arch = "loongarch64")]
global_asm!(include_str!("../arch/loongarch64/boot_irq.S"),frame=const offset_of!(Header,frame),ticks=const offset_of!(Header,ticks),ipis=const offset_of!(Header,ipis));
unsafe extern "C" {
    fn cpu_irq_vector();
}

const ROUNDS: usize = if cfg!(feature = "smp-irq-probe") {
    100_000
} else {
    4
};
const TICKS: usize = 3;
static BOOT: AtomicUsize = AtomicUsize::new(0);
static TIMEOUT: AtomicUsize = AtomicUsize::new(0);

pub(super) struct Mail {
    request: AtomicUsize,
    ack: AtomicUsize,
    top: AtomicUsize,
}
impl Mail {
    pub const fn new() -> Self {
        Self {
            request: AtomicUsize::new(0),
            ack: AtomicUsize::new(0),
            top: AtomicUsize::new(0),
        }
    }
}

fn counters() -> (usize, usize, usize) {
    // SAFETY: aligned words in this CPU's permanent header. Only the
    // assembly vector writes them, synchronously within poll_irq().
    unsafe {
        let p = header();
        (
            addr_of!((*p).ticks).read_volatile(),
            addr_of!((*p).ipis).read_volatile(),
            addr_of!((*p).frame).read_volatile(),
        )
    }
}

fn wait(mut arrived: impl FnMut() -> bool) -> bool {
    let start = time::ticks();
    while !arrived() {
        if time::ticks().wrapping_sub(start) > TIMEOUT.load(Relaxed) as u64 {
            return false;
        }
        machine::poll_irq();
    }
    true
}

// The stress build keeps the primary's identity published while the
// peer publishes and clears a distinct one. No process table is involved.
#[cfg(feature = "smp-irq-probe")]
fn probe_identity(index: usize) -> Option<gensokyo::task::ProcessIdentity> {
    use gensokyo::task::{ProcessId, ProcessIdentity};
    Some(ProcessIdentity::new(
        ProcessId::try_from(1 + index as u32).ok()?,
        None,
    ))
}

fn install(index: usize) -> bool {
    if gensokyo::boot::topology::current() != index {
        return false;
    }
    #[cfg(feature = "smp-irq-probe")]
    {
        let Some(identity) = probe_identity(index) else {
            return false;
        };
        if gensokyo::task::current::identity().is_some() {
            return false;
        }
        gensokyo::task::current::publish(identity);
    }
    machine::install(cpu_irq_vector as *const () as usize);
    for tick in 1..=TICKS {
        let deadline = time::ticks().wrapping_add(TIMEOUT.load(Relaxed) as u64 / 2000);
        if !machine::timer(deadline) || !wait(|| counters().0 == tick) {
            return false;
        }
    }
    machine::timer(u64::MAX) && counters().2 + 32 == header() as usize
}

pub(super) fn begin(boot: usize, timeout: u64) {
    // Published by the slot START release before the first remote load.
    BOOT.store(boot, Relaxed);
    TIMEOUT.store(timeout as usize, Relaxed);
    assert!(install(0), "boot timer or anchor");
    crate::println!("IRQ local cpu=0 top={:#x} ticks={TICKS}", header() as usize);
}

pub(super) fn peer(index: usize, mail: &Mail) -> bool {
    if !install(index) {
        return false;
    }
    mail.top.store(header() as usize, Release);
    for seq in 1..=ROUNDS {
        // SIE/IE stays off during the check-to-idle transition. A pending
        // locally enabled IPI wakes WFI/idle before we open the IRQ window.
        if seq <= 32 {
            machine::park();
        }
        if !wait(|| counters().1 == seq && mail.request.load(Acquire) == seq) {
            return false;
        }
        #[cfg(feature = "smp-irq-probe")]
        if gensokyo::task::current::identity() != probe_identity(index) {
            return false;
        }
        mail.ack.store(seq, Release);
        if machine::wake(BOOT.load(Relaxed)) != 0 {
            return false;
        }
    }
    #[cfg(feature = "smp-irq-probe")]
    gensokyo::task::current::clear();
    machine::mask();
    true
}

pub(super) fn exchange(index: usize, id: usize, mail: &Mail) {
    assert!(
        wait(|| mail.top.load(Acquire) != 0),
        "secondary timer timeout cpu={index}"
    );
    let top = mail.top.load(Acquire);
    assert_eq!(top, header() as usize + index * crate::arch::local::STRIDE);
    let base = counters().1;
    for seq in 1..=ROUNDS {
        mail.request.store(seq, Release);
        assert_eq!(machine::wake(id), 0, "IPI send cpu={index}");
        assert!(
            wait(|| counters().1 == base + seq && mail.ack.load(Acquire) == seq),
            "IPI timeout cpu={index} seq={seq}"
        );
        #[cfg(feature = "smp-irq-probe")]
        assert_eq!(gensokyo::task::current::identity(), probe_identity(0));
    }
    crate::println!("IRQ local cpu={index} top={top:#x} ticks={TICKS} roundtrips={ROUNDS}");
}

pub(super) fn finish() {
    #[cfg(feature = "smp-irq-probe")]
    {
        assert_eq!(gensokyo::task::current::identity(), probe_identity(0));
        gensokyo::task::current::clear();
    }
    machine::mask();
    crate::arch::trap::initialize();
}
