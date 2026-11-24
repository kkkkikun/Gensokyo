//! Owned, bounded RV64 exec input. No user pointer survives capture.
//! Strings and vectors are copied while the old private mm is frozen on the
//! kernel root. Bounds are project policy: 4096-byte path, 128 total entries,
//! 16KiB total argument/environment bytes including NULs. No shared-mm exec.
use alloc::vec::Vec;
pub const MAX_BYTES: usize = 16384;
pub const MAX_ENTRIES: usize = 128;
pub trait Memory {
    fn read(&self, address: usize, bytes: &mut [u8]) -> bool;
}
impl Memory for crate::mm::user::UserAddressSpace<'_, '_> {
    fn read(&self, a: usize, b: &mut [u8]) -> bool {
        self.copy_from_user(a, b).is_ok()
    }
}
pub struct Input {
    pub path: Vec<u8>,
    pub argv: Vec<Vec<u8>>,
    pub env: Vec<Vec<u8>>,
}
fn string(m: &impl Memory, a: usize, cap: usize, full: i64) -> Result<Vec<u8>, i64> {
    let mut s = Vec::new();
    for i in 0..cap {
        let mut b = [0];
        if !m.read(a.checked_add(i).ok_or(-14i64)?, &mut b) {
            return Err(-14);
        }
        if b[0] == 0 {
            return Ok(s);
        }
        s.try_reserve(1).map_err(|_| -12i64)?;
        s.push(b[0]);
    }
    Err(full)
}
fn vector(
    m: &impl Memory,
    a: usize,
    entries: &mut usize,
    bytes: &mut usize,
) -> Result<Vec<Vec<u8>>, i64> {
    let mut out = Vec::new();
    if a == 0 {
        return Ok(out);
    }
    for i in 0..=MAX_ENTRIES {
        let mut raw = [0; 8];
        if !m.read(a.checked_add(i * 8).ok_or(-14i64)?, &mut raw) {
            return Err(-14);
        }
        let address = u64::from_le_bytes(raw) as usize;
        if address == 0 {
            return Ok(out);
        }
        if *entries == MAX_ENTRIES {
            return Err(-7);
        }
        let s = string(m, address, MAX_BYTES.saturating_sub(*bytes), -7)?;
        *bytes += s.len() + 1;
        *entries += 1;
        out.try_reserve(1).map_err(|_| -12i64)?;
        out.push(s);
    }
    Err(-7)
}
impl Input {
    pub fn capture(m: &impl Memory, path: usize, argv: usize, env: usize) -> Result<Self, i64> {
        let path = string(m, path, 4096, -36)?;
        if path.is_empty() {
            return Err(-2);
        }
        let (mut count, mut bytes) = (0, 0);
        let mut argv = vector(m, argv, &mut count, &mut bytes)?;
        let env = vector(m, env, &mut count, &mut bytes)?;
        // Linux supplies one empty argv[0] for an empty argument vector.
        if argv.is_empty() {
            argv.try_reserve_exact(1).map_err(|_| -12i64)?;
            argv.push(Vec::new());
        }
        Ok(Self { path, argv, env })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Mem(Vec<u8>);
    impl Memory for Mem {
        fn read(&self, a: usize, b: &mut [u8]) -> bool {
            if a == 0 {
                return false;
            }
            let Some(s) = self.0.get(a..a.saturating_add(b.len())) else {
                return false;
            };
            b.copy_from_slice(s);
            true
        }
    }
    #[test]
    fn capture_owns_aliases_and_checks_faults() {
        let mut m = Mem(alloc::vec![0;100]);
        m.0[8..11].copy_from_slice(b"/x\0");
        m.0[32..40].copy_from_slice(&8u64.to_le_bytes());
        let input = Input::capture(&m, 8, 32, 32).unwrap();
        m.0[9] = b'y';
        assert_eq!(input.path, b"/x");
        assert_eq!(input.argv[0], b"/x");
        assert_eq!(input.env[0], b"/x");
        assert!(matches!(Input::capture(&m, 0, 0, 0), Err(-14)));
        assert!(matches!(Input::capture(&m, 8, usize::MAX, 0), Err(-14)));
        let empty = Input::capture(&m, 8, 0, 0).unwrap();
        assert_eq!(empty.argv.len(), 1);
        assert!(empty.argv[0].is_empty());
    }
    #[test]
    fn byte_and_entry_bounds_are_shared_across_vectors() {
        let mut m = Mem(alloc::vec![b'a';MAX_BYTES+8192]);
        m.0[8..11].copy_from_slice(b"/x\0");
        assert!(matches!(Input::capture(&m, 4096, 0, 0), Err(-36)));
        m.0[32..40].copy_from_slice(&8192u64.to_le_bytes());
        m.0[40..48].fill(0);
        assert!(matches!(Input::capture(&m, 8, 32, 0), Err(-7)));
        m.0[8192] = 0;
        for i in 0..MAX_ENTRIES {
            m.0[32 + i * 8..40 + i * 8].copy_from_slice(&8192u64.to_le_bytes());
        }
        m.0[32 + MAX_ENTRIES * 8..40 + MAX_ENTRIES * 8].fill(0);
        assert_eq!(
            Input::capture(&m, 8, 32, 0).unwrap().argv.len(),
            MAX_ENTRIES
        );
        assert!(matches!(Input::capture(&m, 8, 32, 32), Err(-7)));
    }
}
