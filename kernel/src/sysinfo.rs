//! Linux LP64 `sysinfo`, shared by RV64 and LA64.
//!
//! Field offsets follow Linux v6.12 include/uapi/linux/sysinfo.h. Memory
//! counters use bytes (mem_unit = 1); padding is always zero. The current
//! kernel has no swap, shmem, block buffer cache, highmem or load averages.
use crate::mm::FRAME_SIZE;

pub const SIZE: usize = 112;

/// Encode one inactive-root snapshot; the frame counters describe the same
/// pool and the process count includes reserved user zombies until reap.
pub fn encode(
    uptime: i64,
    total_frames: usize,
    free_frames: usize,
    processes: usize,
) -> Option<[u8; SIZE]> {
    let to_bytes = |frames: usize| u64::try_from(frames).ok()?.checked_mul(FRAME_SIZE as u64);
    let mut raw = [0; SIZE];
    raw[..8].copy_from_slice(&uptime.to_le_bytes());
    raw[32..40].copy_from_slice(&to_bytes(total_frames)?.to_le_bytes());
    raw[40..48].copy_from_slice(&to_bytes(free_frames)?.to_le_bytes());
    raw[80..82].copy_from_slice(&u16::try_from(processes).ok()?.to_le_bytes());
    raw[104..108].copy_from_slice(&1u32.to_le_bytes());
    Some(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lp64_offsets_units_and_zero_padding() {
        let bytes = encode(7, 1 << 21, 129, 3).unwrap();
        let word =
            |offset: usize| u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap());
        assert_eq!((word(0), word(32), word(40)), (7, 1 << 33, 129 * 4096));
        assert_eq!((word(80), word(104)), (3, 1));
        for span in [8..32, 48..80, 82..104, 108..112] {
            assert!(bytes[span].iter().all(|&b| b == 0));
        }
        assert!(encode(0, usize::MAX, 0, 1).is_none());
        assert!(encode(0, 1, 0, 65_536).is_none());
    }
}
