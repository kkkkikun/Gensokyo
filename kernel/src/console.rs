//! Lockless polling UART console and in-memory kernel log ring (`syslog`/`dmesg`).
//!
//! Separates protocol markers (`protocol!`, emitted directly to the UART for
//! test harnesses) from kernel diagnostic output (`printk!`, prefixed with
//! `kernel: ` and mirrored into a bounded 16 KiB ring buffer readable via
//! `SYS_SYSLOG`). User-space stdout/stderr writes bypass this ring and write
//! straight to `arch::put_byte`.
//!
//! # Preconditions
//! Single-hart execution with kernel interrupts disabled; never re-enter from
//! an asynchronous interrupt handler while formatting.

use core::{
    cell::UnsafeCell,
    fmt::{self, Write},
};

// printk keeps only kernel output. User writes go directly to arch::put_byte.
const LOG_BYTES: usize = 16 * 1024;
struct Log {
    bytes: [u8; LOG_BYTES],
    next: usize,
    used: usize,
    line_start: bool,
}
impl Log {
    fn push(&mut self, byte: u8) {
        self.bytes[self.next] = byte;
        self.next = (self.next + 1) % LOG_BYTES;
        self.used = (self.used + 1).min(LOG_BYTES);
    }
    fn append(&mut self, data: &[u8]) {
        for &byte in data {
            if self.line_start {
                // Distinguish logs emitted later by dmesg from direct UART
                // diagnostics, including frame ownership and exit records.
                for &tag in b"kernel: " {
                    self.push(tag);
                }
            }
            self.push(byte);
            self.line_start = byte == b'\n';
        }
    }
}
struct LogCell(UnsafeCell<Log>);
// SAFETY: only the boot hart enters console/syslog and IRQs are masked in
// these routines. No borrow survives an operation or resumes user mode.
unsafe impl Sync for LogCell {}
static LOG: LogCell = LogCell(UnsafeCell::new(Log {
    bytes: [0; LOG_BYTES],
    next: 0,
    used: 0,
    line_start: true,
}));

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub(crate) fn syslog(
    action: i32,
    addr: usize,
    len: i32,
    space: &mut gensokyo::mm::user::UserAddressSpace<'_, '_>,
) -> Result<usize, i64> {
    // Linux include/linux/syslog.h. The current kernel admits root users only.
    const READ_ALL: i32 = 3;
    const SIZE_BUFFER: i32 = 10;
    match action {
        SIZE_BUFFER => Ok(LOG_BYTES),
        READ_ALL if len >= 0 => {
            // SAFETY: copy_to_user does not log or run another task on success
            // or failure. This immutable borrow cannot overlap a printk writer.
            let log = unsafe { &*LOG.0.get() };
            let mut n = log.used.min(len as usize);
            let mut start = (log.next + LOG_BYTES - n) % LOG_BYTES;
            if n == LOG_BYTES {
                // A full ring can start inside a record. Send only tagged
                // lines so a replay cannot impersonate a UART diagnostic.
                while n != 0 {
                    let byte = log.bytes[start];
                    start = (start + 1) % LOG_BYTES;
                    n -= 1;
                    if byte == b'\n' {
                        break;
                    }
                }
            }
            if n == 0 {
                return Ok(0);
            }
            space.check_writable(addr, n).map_err(|_| -14)?;
            let first = n.min(LOG_BYTES - start);
            space
                .copy_to_user(addr, &log.bytes[start..start + first])
                .map_err(|_| -14)?;
            if first < n {
                space
                    .copy_to_user(addr + first, &log.bytes[..n - first])
                    .map_err(|_| -14)?;
            }
            Ok(n)
        }
        _ => Err(-22),
    }
}

struct Console {
    record: bool,
}

impl Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        // SAFETY: no other writer or reader runs on the sole boot hart.
        // Release the mutable borrow before invoking the platform UART.
        if self.record {
            unsafe { &mut *LOG.0.get() }.append(text.as_bytes());
        }
        for byte in text.bytes() {
            if byte == b'\n' {
                crate::arch::put_byte(b'\r');
            }
            crate::arch::put_byte(byte);
        }
        Ok(())
    }
}

// One CPU with interrupts masked. Format arguments must obey the same console contract.
pub fn print(args: fmt::Arguments<'_>) {
    Console { record: true }.write_fmt(args).unwrap();
}

/// Group and case markers are a serial protocol. They must not replay from
/// the kernel log when a later userspace command calls dmesg.
#[cfg(feature = "disk-suite")]
pub fn protocol(args: fmt::Arguments<'_>) {
    Console { record: false }.write_fmt(args).unwrap();
}

#[macro_export]
macro_rules! println {
    ($($arg:tt)*) => {
        $crate::console::print(format_args!("{}\n", format_args!($($arg)*)))
    };
}
