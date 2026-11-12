use core::{
    arch::{asm, global_asm},
    mem::{offset_of, size_of},
};

#[repr(C, align(16))]
struct TrapFrame {
    registers: [usize; 32],
    sstatus: usize,
    sepc: usize,
    scause: usize,
    stval: usize,
}

const _: () = assert!(offset_of!(TrapFrame, registers) == 0);

global_asm!(
    include_str!("trap.S"),
    frame_size = const size_of::<TrapFrame>(),
    sstatus = const offset_of!(TrapFrame, sstatus),
    sepc = const offset_of!(TrapFrame, sepc),
    scause = const offset_of!(TrapFrame, scause),
    stval = const offset_of!(TrapFrame, stval),
);

unsafe extern "C" {
    fn riscv64_trap_entry();
    #[cfg(feature = "trap-illegal")]
    fn riscv64_probe_illegal() -> !;
    #[cfg(feature = "trap-breakpoint")]
    fn riscv64_probe_breakpoint() -> !;
}

pub fn initialize() {
    let entry = riscv64_trap_entry as *const () as usize;
    assert_eq!(entry & 3, 0, "stvec direct entry must be aligned");
    // SAFETY: the aligned assembly entry saves all integer registers before
    // calling Rust. Interrupts remain disabled and only kernel S-mode runs.
    unsafe { asm!("csrw stvec, {entry}", entry = in(reg) entry, options(nostack)) };
}

#[cfg(feature = "trap-illegal")]
pub fn trigger_illegal() -> ! {
    // SAFETY: a deliberate kernel exception after installing the fatal handler.
    unsafe { riscv64_probe_illegal() }
}

#[cfg(feature = "trap-breakpoint")]
pub fn trigger_breakpoint() -> ! {
    // SAFETY: as above; this never returns to its caller.
    unsafe { riscv64_probe_breakpoint() }
}

#[no_mangle]
extern "C" fn riscv64_trap_handler(frame: &TrapFrame) -> ! {
    let interrupt = frame.scause >> (usize::BITS - 1) != 0;
    let code = frame.scause & !(1usize << (usize::BITS - 1));
    let reason = if interrupt {
        "interrupt"
    } else {
        match code {
            0 => "instruction-address-misaligned",
            1 => "instruction-access-fault",
            2 => "illegal-instruction",
            3 => "breakpoint",
            4 => "load-address-misaligned",
            5 => "load-access-fault",
            6 => "store-address-misaligned",
            7 => "store-access-fault",
            8 => "user-ecall",
            9 => "supervisor-ecall",
            12 => "instruction-page-fault",
            13 => "load-page-fault",
            15 => "store-page-fault",
            _ => "unknown-exception",
        }
    };
    crate::trap::begin_report(reason, frame.sepc);
    crate::println!(
        "  scause={:#x} sepc={:#x} stval={:#x} sstatus={:#x}",
        frame.scause,
        frame.sepc,
        frame.stval,
        frame.sstatus
    );
    if !interrupt && matches!(code, 0 | 1 | 4 | 5 | 6 | 7 | 12 | 13 | 15) {
        crate::println!("  fault-address={:#x}", frame.stval);
    } else {
        crate::println!("  fault-address=not-applicable");
    }
    crate::trap::dump_registers("x", &frame.registers);
    crate::trap::finish_report()
}
