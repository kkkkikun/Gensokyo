//! One-shot secondary bring-up. Only the boot CPU may allocate, print,
//! install the user vector, touch page tables, or run the scheduler. Secondaries
//! stay physical and never release their stacks, even after acknowledging stop.
mod irq;
use crate::arch::{secondary as machine, time};
use core::arch::{asm, global_asm};
use core::sync::atomic::{
    AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};
use gensokyo::boot::{topology::LIMIT, BootInfo};

const SHIFT: usize = 14;
const SIZE: usize = 1 << SHIFT;

global_asm!(".pushsection .bss.secondary,\"aw\",@nobits",".balign 4096",
    ".globl SECONDARY_STACKS","SECONDARY_STACKS:",".skip {bytes}",".popsection",
    bytes=const (LIMIT-1)*SIZE);
#[cfg(target_arch = "riscv64")]
global_asm!(include_str!("arch/riscv64/secondary.S"),limit=const LIMIT,shift=const SHIFT,stack=const crate::arch::local::STACK,stride=const crate::arch::local::STRIDE);
#[cfg(target_arch = "loongarch64")]
global_asm!(include_str!("arch/loongarch64/secondary.S"),limit=const LIMIT,shift=const SHIFT,stack=const crate::arch::local::STACK,stride=const crate::arch::local::STRIDE);

unsafe extern "C" {
    static SECONDARY_STACKS: u8;
    fn secondary_entry();
}

const START: usize = 1;
const PARKED: usize = 2;
const STOP: usize = 3;
const QUIESCENT: usize = 4;

#[repr(align(64))]
struct Slot {
    state: AtomicUsize,
    hardware: AtomicUsize,
    sp: AtomicUsize,
    mail: irq::Mail,
}
static SLOTS: [Slot; LIMIT] = [const {
    Slot {
        state: AtomicUsize::new(0),
        hardware: AtomicUsize::new(0),
        sp: AtomicUsize::new(0),
        mail: irq::Mail::new(),
    }
}; LIMIT];

fn bounds(index: usize) -> (usize, usize) {
    let top = core::ptr::addr_of!(SECONDARY_STACKS) as usize + index * SIZE;
    (top - SIZE, top)
}

/// Assembly checked index and installed a private stack. The boot IRQ vector uses no
/// logging, allocator or shared scheduler state. Return only to masked park.
#[no_mangle]
extern "C" fn secondary_main(hardware: usize, index: usize) -> ! {
    let Some(slot) = SLOTS.get(index) else {
        machine::halt()
    };
    if slot.state.load(Acquire) != START || slot.hardware.load(Relaxed) != hardware {
        machine::halt()
    }
    let sp: usize;
    // SAFETY: sample this CPU's live stack pointer without accessing memory.
    unsafe {
        #[cfg(target_arch = "riscv64")]
        asm!("mv {}, sp",out(reg) sp,options(nostack,nomem));
        #[cfg(target_arch = "loongarch64")]
        asm!("move {}, $sp",out(reg) sp,options(nostack,nomem));
    }
    let (base, top) = bounds(index);
    if sp <= base || sp > top || sp & 15 != 0 {
        machine::halt()
    }
    slot.sp.store(sp, Relaxed);
    if !irq::peer(index, &slot.mail) {
        machine::halt()
    }
    slot.state.store(PARKED, Release);
    while slot.state.load(Acquire) != STOP {
        machine::park()
    }
    machine::mask();
    slot.state.store(QUIESCENT, Release);
    machine::halt()
}

/// Held exclusively by rust_main. No slot reuse or hotplug in this phase.
pub struct Session {
    count: usize,
    timeout: u64,
}

impl Session {
    fn wait(&self, index: usize, state: usize) {
        let start = time::ticks();
        while SLOTS[index].state.load(Acquire) != state {
            assert!(
                time::ticks().wrapping_sub(start) < self.timeout,
                "secondary timeout cpu={index} state={state}"
            );
            core::hint::spin_loop();
        }
    }

    /// Called once in physical mode after clearing BSS and discovering RAM.
    /// Any firmware failure aborts boot. A late CPU can only park on its
    /// permanently reserved stack and cannot enter the primary boot path.
    pub fn start(info: &mut BootInfo, arg: usize) -> Self {
        #[cfg(target_arch = "loongarch64")]
        // SAFETY: the trusted entry set this CPU’s header and BSS is clear.
        unsafe {
            (*crate::arch::local::header())
                .prmd
                .store(crate::arch::user::USER_PRMD, Relaxed);
        }
        let timeout = time::frequency(info)
            .filter(|n| *n > 0)
            .expect("SMP timebase")
            .saturating_mul(2);
        let ids = info
            .cpus
            .order(machine::boot_id(arg))
            .expect("SMP topology");
        let session = Self {
            count: ids.len(),
            timeout,
        };
        crate::println!("SMP boot hw={} count={} epoch=1", ids[0], ids.len());
        irq::begin(ids[0], timeout);
        for (index, &id) in ids.iter().enumerate().skip(1) {
            let slot = &SLOTS[index];
            slot.hardware.store(id, Relaxed);
            slot.state.store(START, Release);
            let rc = machine::start(id, secondary_entry as *const () as usize, index);
            assert_eq!(rc, 0, "secondary start hw={id}");
            irq::exchange(index, id, &slot.mail);
            session.wait(index, PARKED);
            let (base, top) = bounds(index);
            crate::println!(
                "SMP parked cpu={} hw={} stack={:#x}..{:#x} sp={:#x} epoch=1",
                index,
                id,
                base,
                top,
                slot.sp.load(Relaxed)
            );
        }
        irq::finish();
        session
    }

    /// Run before normal system reset. An IPI complements the release store
    /// so a sleeping CPU observes STOP even if it checked just before sleep.
    pub fn stop(self) {
        for (index, slot) in SLOTS.iter().enumerate().take(self.count).skip(1) {
            let id = slot.hardware.load(Relaxed);
            slot.state.store(STOP, Release);
            assert_eq!(machine::wake(id), 0, "secondary wake hw={id}");
            self.wait(index, QUIESCENT);
            crate::println!("SMP stopped cpu={} hw={} epoch=1", index, id);
        }
    }
}
