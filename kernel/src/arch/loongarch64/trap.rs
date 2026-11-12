use core::{
    arch::{asm, global_asm},
    mem::{offset_of, size_of},
};

#[repr(C, align(16))]
struct TrapFrame {
    registers: [usize; 32],
    era: usize,
    estat: usize,
    badv: usize,
    prmd: usize,
    crmd: usize,
    ecfg: usize,
}

const _: () = assert!(offset_of!(TrapFrame, registers) == 0);

global_asm!(
    include_str!("trap.S"),
    frame_size = const size_of::<TrapFrame>(),
    era = const offset_of!(TrapFrame, era),
    estat = const offset_of!(TrapFrame, estat),
    badv = const offset_of!(TrapFrame, badv),
    prmd = const offset_of!(TrapFrame, prmd),
    crmd = const offset_of!(TrapFrame, crmd),
    ecfg = const offset_of!(TrapFrame, ecfg),
);

unsafe extern "C" {
    fn loongarch64_trap_entry();
    #[cfg(feature = "trap-illegal")]
    fn loongarch64_probe_illegal() -> !;
    #[cfg(feature = "trap-breakpoint")]
    fn loongarch64_probe_breakpoint() -> !;
}

pub fn initialize() {
    let entry = loongarch64_trap_entry as *const () as usize;
    assert_eq!(entry & 63, 0, "EENTRY must be aligned");
    // SAFETY: EENTRY points to the integer-register save stub. Zero ECFG selects
    // VS=0 (one entry) and masks local interrupts. CRMD.IE remains disabled.
    // csrwr overwrites its source register with the old CSR, hence inout.
    unsafe {
        asm!(
            "csrwr {entry}, 0xc",
            "csrwr $zero, 0x4",
            entry = inout(reg) entry => _,
            options(nostack),
        );
    }
}

#[cfg(feature = "trap-illegal")]
pub fn trigger_illegal() -> ! {
    // SAFETY: a deliberate kernel exception after installing the fatal handler.
    unsafe { loongarch64_probe_illegal() }
}

#[cfg(feature = "trap-breakpoint")]
pub fn trigger_breakpoint() -> ! {
    // SAFETY: as above; this never returns to its caller.
    unsafe { loongarch64_probe_breakpoint() }
}

#[no_mangle]
extern "C" fn loongarch64_trap_handler(frame: &TrapFrame) -> ! {
    let code = (frame.estat >> 16) & 0x3f;
    let subcode = (frame.estat >> 22) & 0x1ff;
    let reason = match code {
        0 => "interrupt",
        1 => "load-page-invalid",
        2 => "store-page-invalid",
        3 => "instruction-page-invalid",
        4 => "page-modification-fault",
        5 => "page-not-readable",
        6 => "page-not-executable",
        7 => "page-privilege-fault",
        8 => "address-error",
        9 => "address-misaligned",
        10 => "bound-check-fault",
        11 => "syscall",
        12 => "breakpoint",
        13 => "illegal-instruction",
        14 => "instruction-privilege-fault",
        15 => "floating-point-disabled",
        _ => "unknown-exception",
    };
    crate::trap::begin_report(reason, frame.era);
    crate::println!(
        "  estat={:#x} era={:#x} badv={:#x} ecode={} esubcode={}",
        frame.estat,
        frame.era,
        frame.badv,
        code,
        subcode
    );
    crate::println!(
        "  prmd={:#x} crmd={:#x} ecfg={:#x}",
        frame.prmd,
        frame.crmd,
        frame.ecfg
    );
    if matches!(code, 1..=9) {
        crate::println!("  fault-address={:#x}", frame.badv);
    } else {
        crate::println!("  fault-address=not-applicable");
    }
    crate::trap::dump_registers("r", &frame.registers);
    crate::trap::finish_report()
}
