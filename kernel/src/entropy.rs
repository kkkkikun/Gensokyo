//! Per-boot stream for ELF startup and getrandom. Firmware seed/key are never
//! logged or exposed. One source shared across forks, without a weak fallback.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};
use gensokyo::random::{ChaCha20, Seed};
struct Source {
    locked: AtomicBool,
    state: UnsafeCell<Option<ChaCha20>>,
}
// SAFETY: the only access to state follows successful Acquire compare-exchange
// and ends before Release unlock. No state reference escapes; failed/reentrant
// acquisition returns unavailable rather than aliasing or spinning in an IRQ.
unsafe impl Sync for Source {}
static SOURCE: Source = Source {
    locked: AtomicBool::new(false),
    state: UnsafeCell::new(None),
};
struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        SOURCE.locked.store(false, Ordering::Release);
    }
}
fn lock() -> Option<Guard> {
    SOURCE
        .locked
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .ok()
        .map(|_| Guard)
}
pub fn initialize(seed: Option<Seed>) -> bool {
    let Some(seed) = seed else {
        return false;
    };
    let Some(_guard) = lock() else {
        return false;
    };
    // SAFETY: exclusive guard covers this access and no reference escapes.
    let state = unsafe { &mut *SOURCE.state.get() };
    if state.is_some() {
        return false;
    }
    *state = Some(ChaCha20::new(seed));
    true
}
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub struct Stream;
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
impl gensokyo::random_io::Source for Stream {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), gensokyo::random_io::SourceError> {
        use gensokyo::random_io::SourceError;
        let _guard = lock().ok_or(SourceError::Busy)?;
        // SAFETY: exclusive guard, no reference escapes into a user slice.
        let state = unsafe { &mut *SOURCE.state.get() };
        state
            .as_mut()
            .ok_or(SourceError::Unseeded)?
            .fill(out)
            .map_err(|_| SourceError::Exhausted)
    }
}
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn startup_bytes() -> Option<[u8; 16]> {
    use gensokyo::random_io::Source;
    let mut bytes = [0; 16];
    Stream.fill(&mut bytes).ok()?;
    Some(bytes)
}
