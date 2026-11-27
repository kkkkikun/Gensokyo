//! Read-only QEMU virt RTC device and boot wall-clock sample.
use core::sync::atomic::{AtomicBool, Ordering};

// High, canonical on Sv39 and LA64, outside the direct RAM and PCI windows.
pub(crate) const RTC_VA: usize = 0xffff_ffc0_0100_0000;
// QEMU v10.0.2 hw/riscv/virt.c VIRT_RTC and include/hw/pci-host/ls7a.h
// VIRT_RTC_REG_BASE. LS7A registers begin 0x100 bytes inside their page.
#[cfg(all(feature = "disk-elf", target_arch = "riscv64"))]
pub(crate) const RTC_PA: usize = 0x101000;
#[cfg(all(feature = "disk-elf", target_arch = "loongarch64"))]
pub(crate) const RTC_PA: usize = 0x100d0000;
static READY: AtomicBool = AtomicBool::new(false);

// Linux UAPI <linux/rtc.h>: _IOR('p', 0x09, struct rtc_time), nine i32s.
pub const RTC_RD_TIME: u32 = 0x8024_7009;

pub fn available() -> bool {
    READY.load(Ordering::Relaxed)
}

#[cfg(feature = "disk-elf")]
pub fn initialize(
    kernel: &mut crate::paging::KernelPaging<'_, '_>,
    boot: &gensokyo::boot::BootInfo,
) {
    #[cfg(target_arch = "riscv64")]
    let present = boot.goldfish_rtc;
    #[cfg(target_arch = "loongarch64")]
    let present = boot.pci_host.is_some(); // supported QEMU virt EFI/PCI board
    let region = gensokyo::boot::Region {
        start: RTC_PA,
        end: RTC_PA + gensokyo::mm::FRAME_SIZE,
    };
    if !present || boot.overlaps_memory_or_reserved(region) || kernel.map_rtc().is_err() {
        return;
    }
    #[cfg(target_arch = "loongarch64")]
    {
        // LS7A RTCCTRL (0x40). Linux rtc-loongson enables TOY and its
        // oscillator before sampling. Retain all other control bits.
        const CTRL: usize = 0x140;
        const ENABLE: u32 = (1 << 11) | (1 << 8);
        // SAFETY: this exact aligned u32 is inside the mapped, uncached
        // LS7A MMIO window. Only the boot hart configures the RTC.
        unsafe {
            let reg = (RTC_VA + CTRL) as *mut u32;
            reg.write_volatile(reg.read_volatile() | ENABLE);
        }
    }
    READY.store(true, Ordering::Relaxed);
    crate::println!("Gensokyo: RTC device ready");
    let before = crate::arch::time::ticks();
    if let Some(timestamp) = read_clock() {
        let after = crate::arch::time::ticks();
        crate::wall_clock::initialize(before + after.saturating_sub(before) / 2, timestamp);
        crate::println!("Gensokyo: realtime clock anchored to RTC");
    }
}

fn leap(year: u32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}
fn month_length(year: u32, month: u32) -> u32 {
    const DAYS: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    DAYS[(month - 1) as usize] + u32::from(month == 2 && leap(year))
}
#[cfg(target_arch = "loongarch64")]
fn unix_second(year: u32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> Option<i64> {
    fn leap_years_before(year: u32) -> u32 {
        let y = year - 1;
        y / 4 - y / 100 + y / 400
    }

    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=month_length(year, month)).contains(&day)
        || hour > 23
        || min > 59
        || sec > 59
    {
        return None;
    }
    let yday: u32 = (1..month).map(|m| month_length(year, m)).sum::<u32>() + day - 1;
    let days = (year - 1970) * 365 + leap_years_before(year) - leap_years_before(1970) + yday;
    Some(i64::from(days) * 86_400 + i64::from(hour * 3600 + min * 60 + sec))
}

fn calendar(seconds: i64) -> [u8; 36] {
    let total_days = (seconds / 86_400) as u32;
    let mut days = total_days;
    let mut year = 1970;
    while days >= 365 + u32::from(leap(year)) {
        days -= 365 + u32::from(leap(year));
        year += 1;
    }
    let yday = days;
    let mut month = 1;
    while days >= month_length(year, month) {
        days -= month_length(year, month);
        month += 1;
    }
    let mut out = [0; 36];
    for (dst, value) in out.chunks_exact_mut(4).zip([
        (seconds % 60) as u32,
        (seconds / 60 % 60) as u32,
        (seconds / 3600 % 24) as u32,
        days + 1,
        month - 1,
        year - 1900,
        (total_days + 4) % 7,
        yday,
        0,
    ]) {
        dst.copy_from_slice(&value.to_le_bytes());
    }
    out
}

#[cfg(target_arch = "riscv64")]
fn read_clock() -> Option<gensokyo::time::Timespec> {
    // Goldfish TIME_LOW (0x00) latches TIME_HIGH (0x04) in QEMU.
    // SAFETY: ready implies the mapped RTC page, these are aligned u32
    // registers, and the fence preserves this device's latch/read sequence.
    let ns = unsafe {
        let low = (RTC_VA as *const u32).read_volatile();
        core::arch::asm!("fence iorw, iorw", options(nostack));
        (u64::from(((RTC_VA + 4) as *const u32).read_volatile()) << 32) | u64::from(low)
    };
    gensokyo::time::Timespec::new((ns / 1_000_000_000) as i64, (ns % 1_000_000_000) as i64).ok()
}

#[cfg(target_arch = "loongarch64")]
fn read_clock() -> Option<gensokyo::time::Timespec> {
    // LS7A TOYREAD0 (0x2c) holds month/day/time; TOYREAD1 (0x30)
    // holds tm_year. Match both year samples across a possible rollover.
    for _ in 0..3 {
        // SAFETY: ready implies this page is mapped as strongly ordered
        // device memory. The aligned 32-bit registers are in the RTC window.
        let (year, time, after) = unsafe {
            let year = (RTC_VA + 0x130) as *const u32;
            (
                year.read_volatile(),
                ((RTC_VA + 0x12c) as *const u32).read_volatile(),
                year.read_volatile(),
            )
        };
        if year == after {
            let seconds = unix_second(
                year.checked_add(1900)?,
                time >> 26,
                (time >> 21) & 31,
                (time >> 16) & 31,
                (time >> 10) & 63,
                (time >> 4) & 63,
            )?;
            return gensokyo::time::Timespec::new(seconds, 0).ok();
        }
    }
    None
}

pub fn read() -> Result<[u8; 36], i64> {
    if !available() {
        return Err(-19);
    }
    read_clock()
        .map(|timestamp| calendar(timestamp.seconds()))
        .ok_or(-5)
}
