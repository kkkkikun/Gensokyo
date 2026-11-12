use core::fmt::{self, Write};

struct Console;

impl Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            if byte == b'\n' {
                crate::arch::put_byte(b'\r');
            }
            crate::arch::put_byte(byte);
        }
        Ok(())
    }
}

// Boot-only console: one CPU and interrupts disabled. Add synchronization before
// allowing concurrent callers; this is not yet a general kernel logging service.
pub fn print(args: fmt::Arguments<'_>) {
    Console.write_fmt(args).unwrap();
}

#[macro_export]
macro_rules! println {
    ($($arg:tt)*) => {
        $crate::console::print(format_args!("{}\n", format_args!($($arg)*)))
    };
}
