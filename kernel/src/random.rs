//! ChaCha20 byte stream seeded exclusively from trusted boot entropy.
//!
//! Core arithmetic follows RFC8439 section2.3, tested against its public
//! block vector. No clock/address/fixed fallback, statistical-quality claim,
//! periodic reseed or full Linux entropy-pool API is provided here. Each boot
//! must supply a secret independent 256-bit seed; nonce0 is safe only because
//! that key is not reused for another boot stream. Counter exhaustion fails.

pub struct Seed([u8; 32]);
impl Seed {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}
impl core::fmt::Debug for Seed {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Seed(<redacted>)")
    }
}
impl Drop for Seed {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            // SAFETY: exclusively borrowed initialized seed bytes. Volatile
            // stores keep this local erasure from being optimized into nothing.
            unsafe {
                core::ptr::write_volatile(byte, 0);
            }
        }
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
    }
}

fn quarter(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}
fn block(key: &[u32; 8], counter: u32, nonce: [u32; 3]) -> [u8; 64] {
    let mut initial = [0u32; 16];
    initial[..4].copy_from_slice(&[0x61707865, 0x3320646e, 0x79622d32, 0x6b206574]);
    initial[4..12].copy_from_slice(key);
    initial[12] = counter;
    initial[13..].copy_from_slice(&nonce);
    let mut s = initial;
    for _ in 0..10 {
        quarter(&mut s, 0, 4, 8, 12);
        quarter(&mut s, 1, 5, 9, 13);
        quarter(&mut s, 2, 6, 10, 14);
        quarter(&mut s, 3, 7, 11, 15);
        quarter(&mut s, 0, 5, 10, 15);
        quarter(&mut s, 1, 6, 11, 12);
        quarter(&mut s, 2, 7, 8, 13);
        quarter(&mut s, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        out[i * 4..i * 4 + 4].copy_from_slice(&s[i].wrapping_add(initial[i]).to_le_bytes());
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RandomError {
    Exhausted,
}
pub struct ChaCha20 {
    key: [u32; 8],
    counter: u32,
    buffer: [u8; 64],
    used: usize,
    exhausted: bool,
}
impl ChaCha20 {
    pub fn new(seed: Seed) -> Self {
        let mut key = [0u32; 8];
        for (i, slot) in key.iter_mut().enumerate() {
            *slot = u32::from_le_bytes(seed.0[i * 4..i * 4 + 4].try_into().expect("seed word"));
        }
        Self {
            key,
            counter: 0,
            buffer: [0; 64],
            used: 64,
            exhausted: false,
        }
    }
    /// Fill atomically with respect to counter exhaustion: a refused request
    /// changes neither the caller's buffer nor stream state. Startup16 and
    /// arbitrary syscall sizes can share this stream without alignment assumptions.
    pub fn fill(&mut self, out: &mut [u8]) -> Result<(), RandomError> {
        let future = if self.exhausted {
            0
        } else {
            (u64::from(u32::MAX) - u64::from(self.counter) + 1) * 64
        };
        let remaining = future + (64 - self.used) as u64;
        if out.len() as u64 > remaining {
            return Err(RandomError::Exhausted);
        }
        let mut done = 0;
        while done < out.len() {
            if self.used == 64 {
                if self.exhausted {
                    return Err(RandomError::Exhausted);
                }
                self.buffer = block(&self.key, self.counter, [0; 3]);
                self.used = 0;
                if self.counter == u32::MAX {
                    self.exhausted = true;
                } else {
                    self.counter += 1;
                }
            }
            let count = (64 - self.used).min(out.len() - done);
            out[done..done + count].copy_from_slice(&self.buffer[self.used..self.used + count]);
            self.buffer[self.used..self.used + count].fill(0);
            self.used += count;
            done += count;
        }
        Ok(())
    }
}
impl Drop for ChaCha20 {
    fn drop(&mut self) {
        for word in &mut self.key {
            // SAFETY: exclusively owned key state; no references escape.
            unsafe {
                core::ptr::write_volatile(word, 0);
            }
        }
        for byte in &mut self.buffer {
            // SAFETY: exclusively owned output cache, same erasure contract.
            unsafe {
                core::ptr::write_volatile(byte, 0);
            }
        }
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_sizes_and_exhaustion_never_expose_a_partial_startup_buffer() {
        let mut rng = ChaCha20::new(Seed::from_bytes([11; 32]));
        rng.counter = u32::MAX;
        rng.used = 64;
        rng.fill(&mut [0; 49]).unwrap();
        let mut refused = [0xa5; 16];
        assert_eq!(rng.fill(&mut refused), Err(RandomError::Exhausted));
        assert_eq!(refused, [0xa5; 16]);
        assert_eq!(rng.used, 49);
        let mut tail = [0; 15];
        rng.fill(&mut tail).unwrap();
        assert_eq!(rng.used, 64);
        assert_eq!(rng.fill(&mut [0; 1]), Err(RandomError::Exhausted));
        assert_eq!(rng.fill(&mut []), Ok(()));
    }

    #[test]
    fn rfc8439_block_vector() {
        let key = core::array::from_fn(|i| {
            u32::from_le_bytes(core::array::from_fn(|j| (i * 4 + j) as u8))
        });
        assert_eq!(
            block(&key, 1, [0x09000000, 0x4a000000, 0]),
            [
                0x10, 0xf1, 0xe7, 0xe4, 0xd1, 0x3b, 0x59, 0x15, 0x50, 0x0f, 0xdd, 0x1f, 0xa3, 0x20,
                0x71, 0xc4, 0xc7, 0xd1, 0xf4, 0xc7, 0x33, 0xc0, 0x68, 0x03, 0x04, 0x22, 0xaa, 0x9a,
                0xc3, 0xd4, 0x6c, 0x4e, 0xd2, 0x82, 0x64, 0x46, 0x07, 0x9f, 0xaa, 0x09, 0x14, 0xc2,
                0xd7, 0x05, 0xd9, 0x8b, 0x02, 0xa2, 0xb5, 0x12, 0x9c, 0xd1, 0xde, 0x16, 0x4e, 0xb9,
                0xcb, 0xd0, 0x83, 0xe8, 0xa2, 0x50, 0x3c, 0x4e
            ]
        );
    }
    #[test]
    fn streamed_chunks_preserve_order_and_never_wrap_counter() {
        let mut a = ChaCha20::new(Seed::from_bytes([7; 32]));
        let mut b = ChaCha20::new(Seed::from_bytes([7; 32]));
        let mut whole = [0u8; 128];
        a.fill(&mut whole).unwrap();
        let mut chunks = [0u8; 128];
        for chunk in chunks.chunks_mut(16) {
            b.fill(chunk).unwrap();
        }
        assert_eq!(whole, chunks);
        assert_ne!(whole[..64], whole[64..]);
        b.counter = u32::MAX;
        b.used = 64;
        b.exhausted = false;
        let mut last = [0; 64];
        b.fill(&mut last).unwrap();
        assert_eq!(b.fill(&mut [0; 16]), Err(RandomError::Exhausted));
        assert!(!alloc::format!("{:?}", Seed::from_bytes([7; 32])).contains("7,"));
    }
}
