//! Value-only file metadata and the RV64 asm-generic stat/dirent64 wire ABI.
//!
//! Fields follow Linux v6.12 include/uapi/asm-generic/stat.h and dirent64 in
//! fs/readdir.c. This encoder writes bytes explicitly: no host layout, unsafe
//! casts, uninitialized padding or user pointer references. Backend metadata
//! is separate from the synthetic device number assigned to its mount.

pub const STAT_SIZE: usize = 128;
pub const STATFS_SIZE: usize = 120;
pub const STATX_SIZE: usize = 256;
pub const STATX_BASIC_STATS: u32 = 0x7ff;
pub const DIRENT_NAME: usize = 19;

/// Capacity and availability of the volume owning an existing node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatFs {
    pub magic: u64,
    pub block_size: u64,
    pub blocks: u64,
    pub free_blocks: u64,
    pub available_blocks: u64,
    pub inodes: u64,
    pub free_inodes: u64,
    pub id: u64,
    pub name_max: u64,
    pub read_only: bool,
}

/// asm-generic LP64 struct statfs. The fsid combines two adjacent 32-bit
/// words in little-endian order. The four spare words remain zero.
pub fn statfs_bytes(stats: StatFs) -> [u8; STATFS_SIZE] {
    const ST_RDONLY: u64 = 1;
    const ST_VALID: u64 = 0x20;
    let flags = ST_VALID | if stats.read_only { ST_RDONLY } else { 0 };
    let words = [
        stats.magic,
        stats.block_size,
        stats.blocks,
        stats.free_blocks,
        stats.available_blocks,
        stats.inodes,
        stats.free_inodes,
        stats.id,
        stats.name_max,
        stats.block_size,
        flags,
    ];
    let mut out = [0; STATFS_SIZE];
    for (dst, word) in out.chunks_exact_mut(8).zip(words) {
        dst.copy_from_slice(&word.to_le_bytes());
    }
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timestamp {
    pub seconds: i64,
    pub nanoseconds: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    pub inode: u64,
    pub mode: u32,
    /// Linux-encoded device number for a device inode.
    pub rdev: u64,
    pub links: u32,
    pub uid: u32,
    pub gid: u32,
    pub size: u64,
    pub block_size: u32,
    /// Allocated sectors, not ceil(size/512); sparse files distinguish them.
    pub blocks_512: u64,
    pub atime: Timestamp,
    pub mtime: Timestamp,
    pub ctime: Timestamp,
}

/// Linux huge_encode_dev for the mount's anonymous major=0, 20-bit minor.
/// The caller assigns a stable real mount identity; it is not a hardware ID.
pub fn anonymous_device(minor: u64) -> Option<u64> {
    (minor < (1 << 20)).then_some((minor & 0xff) | ((minor & !0xff) << 12))
}

pub fn stat_bytes(metadata: &Metadata, device: u64) -> Option<[u8; STAT_SIZE]> {
    if metadata.size > i64::MAX as u64
        || metadata.blocks_512 > i64::MAX as u64
        || metadata.block_size > i32::MAX as u32
        || [metadata.atime, metadata.mtime, metadata.ctime]
            .iter()
            .any(|time| time.nanoseconds >= 1_000_000_000)
    {
        return None;
    }
    let mut out = [0u8; STAT_SIZE];
    for (offset, value) in [
        (0, device),
        (8, metadata.inode),
        (32, metadata.rdev),
        (48, metadata.size),
        (64, metadata.blocks_512),
    ] {
        out[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
    for (offset, value) in [
        (16, metadata.mode),
        (20, metadata.links),
        (24, metadata.uid),
        (28, metadata.gid),
        (56, metadata.block_size),
    ] {
        out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    for (offset, time) in [
        (72, metadata.atime),
        (88, metadata.mtime),
        (104, metadata.ctime),
    ] {
        out[offset..offset + 8].copy_from_slice(&time.seconds.to_le_bytes());
        out[offset + 8..offset + 16].copy_from_slice(&u64::from(time.nanoseconds).to_le_bytes());
    }
    Some(out)
}

const fn decode_device(device: u64) -> (u32, u32) {
    let major = (((device >> 8) & 0xfff) | ((device >> 32) & !0xfff)) as u32;
    let minor = ((device & 0xff) | ((device >> 12) & !0xff)) as u32;
    (major, minor)
}

/// Encode `Metadata` directly into a validated 128-byte Linux `struct stat`
/// destination pointer with zero stack buffer or intermediate `memcpy`.
///
/// # Safety
/// `dst` must be valid for writes of `STAT_SIZE` (128) bytes.
#[inline(always)]
pub unsafe fn write_stat_to_ptr(metadata: &Metadata, device: u64, dst: *mut u8) -> bool {
    if metadata.size > i64::MAX as u64
        || metadata.blocks_512 > i64::MAX as u64
        || metadata.block_size > i32::MAX as u32
        || metadata.atime.nanoseconds >= 1_000_000_000
        || metadata.mtime.nanoseconds >= 1_000_000_000
        || metadata.ctime.nanoseconds >= 1_000_000_000
    {
        return false;
    }
    let mode_links = u64::from(metadata.mode) | (u64::from(metadata.links) << 32);
    let uid_gid = u64::from(metadata.uid) | (u64::from(metadata.gid) << 32);
    let blksize_pad = u64::from(metadata.block_size);
    if (dst as usize).is_multiple_of(8) {
        // SAFETY: `dst` is 8-byte aligned and valid for 128 bytes (16 u64 words).
        // Direct field-by-field `ptr::write` avoids materializing a stack array
        // and prevents LLVM from lowering a loop into a `memcpy` stub call.
        unsafe {
            let p = dst as *mut u64;
            core::ptr::write(p.add(0), device.to_le());
            core::ptr::write(p.add(1), metadata.inode.to_le());
            core::ptr::write(p.add(2), mode_links.to_le());
            core::ptr::write(p.add(3), uid_gid.to_le());
            core::ptr::write(p.add(4), metadata.rdev.to_le());
            core::ptr::write(p.add(5), 0u64);
            core::ptr::write(p.add(6), metadata.size.to_le());
            core::ptr::write(p.add(7), blksize_pad.to_le());
            core::ptr::write(p.add(8), metadata.blocks_512.to_le());
            core::ptr::write(p.add(9), (metadata.atime.seconds as u64).to_le());
            core::ptr::write(p.add(10), u64::from(metadata.atime.nanoseconds).to_le());
            core::ptr::write(p.add(11), (metadata.mtime.seconds as u64).to_le());
            core::ptr::write(p.add(12), u64::from(metadata.mtime.nanoseconds).to_le());
            core::ptr::write(p.add(13), (metadata.ctime.seconds as u64).to_le());
            core::ptr::write(p.add(14), u64::from(metadata.ctime.nanoseconds).to_le());
            core::ptr::write(p.add(15), 0u64);
        }
    } else {
        let words: [u64; 16] = [
            device.to_le(),
            metadata.inode.to_le(),
            mode_links.to_le(),
            uid_gid.to_le(),
            metadata.rdev.to_le(),
            0u64,
            metadata.size.to_le(),
            blksize_pad.to_le(),
            metadata.blocks_512.to_le(),
            (metadata.atime.seconds as u64).to_le(),
            u64::from(metadata.atime.nanoseconds).to_le(),
            (metadata.mtime.seconds as u64).to_le(),
            u64::from(metadata.mtime.nanoseconds).to_le(),
            (metadata.ctime.seconds as u64).to_le(),
            u64::from(metadata.ctime.nanoseconds).to_le(),
            0u64,
        ];
        // SAFETY: `dst` is valid for writes of 128 bytes.
        unsafe { write_words_unaligned(dst, &words) };
    }
    true
}

#[cold]
#[inline(never)]
unsafe fn write_words_unaligned(dst: *mut u8, words: &[u64]) {
    for (i, &w) in words.iter().enumerate() {
        // SAFETY: caller guarantees `dst` is valid for `words.len() * 8` bytes.
        unsafe { core::ptr::write_unaligned(dst.add(i * 8) as *mut u64, w) };
    }
}

/// Encode `Metadata` directly into a validated 256-byte Linux `struct statx`
/// destination pointer with zero stack buffer or intermediate `memcpy`.
///
/// # Safety
/// `dst` must be valid for writes of `STATX_SIZE` (256) bytes.
#[inline(always)]
pub unsafe fn write_statx_to_ptr(metadata: &Metadata, device: u64, dst: *mut u8) -> bool {
    if metadata.mode > u16::MAX as u32
        || metadata.size > i64::MAX as u64
        || metadata.blocks_512 > i64::MAX as u64
        || metadata.block_size > i32::MAX as u32
        || metadata.atime.nanoseconds >= 1_000_000_000
        || metadata.mtime.nanoseconds >= 1_000_000_000
        || metadata.ctime.nanoseconds >= 1_000_000_000
    {
        return false;
    }
    let (dev_major, dev_minor) = decode_device(device);
    let (rdev_major, rdev_minor) = decode_device(metadata.rdev);
    let mask_blk = u64::from(STATX_BASIC_STATS) | (u64::from(metadata.block_size) << 32);
    let nlink_uid = u64::from(metadata.links) | (u64::from(metadata.uid) << 32);
    let gid_mode = u64::from(metadata.gid) | (u64::from(metadata.mode as u16) << 32);
    let rdev_pair = u64::from(rdev_major) | (u64::from(rdev_minor) << 32);
    let dev_pair = u64::from(dev_major) | (u64::from(dev_minor) << 32);
    if (dst as usize).is_multiple_of(8) {
        // SAFETY: `dst` is 8-byte aligned and valid for 256 bytes (32 u64 words).
        // Direct field stores avoid stack materialization and `memcpy`/`memset` calls.
        unsafe {
            let p = dst as *mut u64;
            core::ptr::write(p.add(0), mask_blk.to_le());
            core::ptr::write(p.add(1), 0u64);
            core::ptr::write(p.add(2), nlink_uid.to_le());
            core::ptr::write(p.add(3), gid_mode.to_le());
            core::ptr::write(p.add(4), metadata.inode.to_le());
            core::ptr::write(p.add(5), metadata.size.to_le());
            core::ptr::write(p.add(6), metadata.blocks_512.to_le());
            core::ptr::write(p.add(7), 0u64);
            core::ptr::write(p.add(8), (metadata.atime.seconds as u64).to_le());
            core::ptr::write(p.add(9), u64::from(metadata.atime.nanoseconds).to_le());
            core::ptr::write(p.add(10), 0u64);
            core::ptr::write(p.add(11), 0u64);
            core::ptr::write(p.add(12), (metadata.ctime.seconds as u64).to_le());
            core::ptr::write(p.add(13), u64::from(metadata.ctime.nanoseconds).to_le());
            core::ptr::write(p.add(14), (metadata.mtime.seconds as u64).to_le());
            core::ptr::write(p.add(15), u64::from(metadata.mtime.nanoseconds).to_le());
            core::ptr::write(p.add(16), rdev_pair.to_le());
            core::ptr::write(p.add(17), dev_pair.to_le());
            core::ptr::write(p.add(18), 0u64);
            core::ptr::write(p.add(19), 0u64);
            core::ptr::write(p.add(20), 0u64);
            core::ptr::write(p.add(21), 0u64);
            core::ptr::write(p.add(22), 0u64);
            core::ptr::write(p.add(23), 0u64);
            core::ptr::write(p.add(24), 0u64);
            core::ptr::write(p.add(25), 0u64);
            core::ptr::write(p.add(26), 0u64);
            core::ptr::write(p.add(27), 0u64);
            core::ptr::write(p.add(28), 0u64);
            core::ptr::write(p.add(29), 0u64);
            core::ptr::write(p.add(30), 0u64);
            core::ptr::write(p.add(31), 0u64);
        }
    } else {
        let head: [u64; 18] = [
            mask_blk.to_le(),
            0u64,
            nlink_uid.to_le(),
            gid_mode.to_le(),
            metadata.inode.to_le(),
            metadata.size.to_le(),
            metadata.blocks_512.to_le(),
            0u64,
            (metadata.atime.seconds as u64).to_le(),
            u64::from(metadata.atime.nanoseconds).to_le(),
            0u64,
            0u64,
            (metadata.ctime.seconds as u64).to_le(),
            u64::from(metadata.ctime.nanoseconds).to_le(),
            (metadata.mtime.seconds as u64).to_le(),
            u64::from(metadata.mtime.nanoseconds).to_le(),
            rdev_pair.to_le(),
            dev_pair.to_le(),
        ];
        // SAFETY: `dst` is valid for writes of 256 bytes.
        unsafe {
            write_words_unaligned(dst, &head);
            core::ptr::write_bytes(dst.add(0x90), 0, STATX_SIZE - 0x90);
        }
    }
    true
}

/// Encode `Metadata` as a 256-byte Linux `struct statx` (`__NR_statx = 291`).
/// Follows `include/uapi/linux/stat.h`; reserved/padding bytes stay zeroed.
pub fn statx_bytes(metadata: &Metadata, device: u64) -> Option<[u8; STATX_SIZE]> {
    if metadata.mode > u16::MAX as u32
        || metadata.size > i64::MAX as u64
        || metadata.blocks_512 > i64::MAX as u64
        || metadata.block_size > i32::MAX as u32
        || [metadata.atime, metadata.mtime, metadata.ctime]
            .iter()
            .any(|time| time.nanoseconds >= 1_000_000_000)
    {
        return None;
    }
    let (dev_major, dev_minor) = decode_device(device);
    let (rdev_major, rdev_minor) = decode_device(metadata.rdev);
    let mut out = [0u8; STATX_SIZE];
    for (offset, value) in [
        (0x00, STATX_BASIC_STATS),
        (0x04, metadata.block_size),
        (0x10, metadata.links),
        (0x14, metadata.uid),
        (0x18, metadata.gid),
        (0x80, rdev_major),
        (0x84, rdev_minor),
        (0x88, dev_major),
        (0x8c, dev_minor),
    ] {
        out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    out[0x1c..0x1e].copy_from_slice(&(metadata.mode as u16).to_le_bytes());
    for (offset, value) in [
        (0x20, metadata.inode),
        (0x28, metadata.size),
        (0x30, metadata.blocks_512),
    ] {
        out[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
    for (offset, time) in [
        (0x40, metadata.atime),
        (0x60, metadata.ctime),
        (0x70, metadata.mtime),
    ] {
        out[offset..offset + 8].copy_from_slice(&time.seconds.to_le_bytes());
        out[offset + 8..offset + 12].copy_from_slice(&time.nanoseconds.to_le_bytes());
    }
    Some(out)
}

/// One native dirent64, 8-byte aligned. Cookie is the next backend position,
/// not a claimed byte offset. No output is changed when the record cannot fit.
pub fn dirent_bytes(
    out: &mut [u8],
    inode: u64,
    cookie: i64,
    kind: u8,
    name: &[u8],
) -> Option<usize> {
    if name.is_empty() || name.len() > 255 || name.iter().any(|&byte| byte == 0 || byte == b'/') {
        return None;
    }
    let size = (DIRENT_NAME + name.len() + 1 + 7) & !7;
    let record = out.get_mut(..size)?;
    record.fill(0);
    record[..8].copy_from_slice(&inode.to_le_bytes());
    record[8..16].copy_from_slice(&cookie.to_le_bytes());
    record[16..18].copy_from_slice(&(size as u16).to_le_bytes());
    record[18] = kind;
    record[DIRENT_NAME..DIRENT_NAME + name.len()].copy_from_slice(name);
    Some(size)
}

/// ext4 directory file_type and Linux DT_* have different numeric values.
pub fn dirent_type(ext4_kind: u8) -> Option<u8> {
    [0, 8, 4, 2, 6, 1, 12, 10].get(ext4_kind as usize).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_has_signed_times_64bit_sizes_ids_and_zero_padding() {
        let data = Metadata {
            inode: 0x123456789,
            mode: 0o100640,
            rdev: 0x456,
            links: 7,
            uid: 65537,
            gid: 131074,
            size: 1 << 40,
            block_size: 4096,
            blocks_512: 24,
            atime: Timestamp {
                seconds: -1,
                nanoseconds: 123,
            },
            mtime: Timestamp {
                seconds: 1 << 33,
                nanoseconds: 999_999_999,
            },
            ctime: Timestamp {
                seconds: i32::MIN as i64,
                nanoseconds: 42,
            },
        };
        let out = stat_bytes(&data, anonymous_device(0xabcde).unwrap()).unwrap();
        let word = |i| u64::from_le_bytes(out[i..i + 8].try_into().unwrap());
        let int = |i| u32::from_le_bytes(out[i..i + 4].try_into().unwrap());
        assert_eq!(
            (word(0), word(8), word(32)),
            (0xabc000de, 0x123456789, 0x456)
        );
        assert_eq!(
            (int(16), int(20), int(24), int(28)),
            (0o100640, 7, 65537, 131074)
        );
        assert_eq!((word(48), int(56), word(64)), (1 << 40, 4096, 24));
        assert_eq!(
            (word(72) as i64, word(80), word(88), word(96)),
            (-1, 123, 1 << 33, 999_999_999)
        );
        assert_eq!((word(104) as i64, word(112)), (i32::MIN as i64, 42));
        assert!(out[40..48]
            .iter()
            .chain(&out[60..64])
            .chain(&out[120..128])
            .all(|&b| b == 0));
        assert!(stat_bytes(
            &Metadata {
                size: 1 << 63,
                ..data
            },
            0
        )
        .is_none());
        assert!(anonymous_device(1 << 20).is_none());
    }

    #[test]
    fn statx_encodes_layout_timestamps_and_decoded_devices() {
        let data = Metadata {
            inode: 0x123456789,
            mode: 0o100640,
            rdev: 0x456,
            links: 7,
            uid: 65537,
            gid: 131074,
            size: 1 << 40,
            block_size: 4096,
            blocks_512: 24,
            atime: Timestamp {
                seconds: -1,
                nanoseconds: 123,
            },
            mtime: Timestamp {
                seconds: 1 << 33,
                nanoseconds: 999_999_999,
            },
            ctime: Timestamp {
                seconds: i32::MIN as i64,
                nanoseconds: 42,
            },
        };
        let out = statx_bytes(&data, anonymous_device(0xabcde).unwrap()).unwrap();
        let word = |i| u64::from_le_bytes(out[i..i + 8].try_into().unwrap());
        let int = |i| u32::from_le_bytes(out[i..i + 4].try_into().unwrap());
        let half = |i| u16::from_le_bytes(out[i..i + 2].try_into().unwrap());
        assert_eq!((int(0x00), int(0x04)), (STATX_BASIC_STATS, 4096));
        assert_eq!(
            (int(0x10), int(0x14), int(0x18), half(0x1c), half(0x1e)),
            (7, 65537, 131074, 0o100640, 0)
        );
        assert_eq!(
            (word(0x20), word(0x28), word(0x30)),
            (0x123456789, 1 << 40, 24)
        );
        assert_eq!((word(0x40) as i64, int(0x48), int(0x4c)), (-1, 123, 0));
        assert_eq!(
            (word(0x60) as i64, int(0x68), int(0x6c)),
            (i32::MIN as i64, 42, 0)
        );
        assert_eq!(
            (word(0x70) as i64, int(0x78), int(0x7c)),
            (1 << 33, 999_999_999, 0)
        );
        assert_eq!(
            (int(0x80), int(0x84), int(0x88), int(0x8c)),
            (4, 0x56, 0, 0xabcde)
        );
        assert!(out[0x08..0x10]
            .iter()
            .chain(&out[0x38..0x40])
            .chain(&out[0x50..0x60])
            .chain(&out[0x90..0x100])
            .all(|&b| b == 0));
        assert!(statx_bytes(
            &Metadata {
                mode: u32::from(u16::MAX) + 1,
                ..data
            },
            0
        )
        .is_none());
        let dev = anonymous_device(0xabcde).unwrap();
        let expected_stat = stat_bytes(&data, dev).unwrap();
        let expected_statx = statx_bytes(&data, dev).unwrap();
        #[repr(align(8))]
        struct AlignedBuf([u8; STATX_SIZE + 16]);
        let mut buf = AlignedBuf([0xA5u8; STATX_SIZE + 16]);
        for offset in [0usize, 1, 2, 4, 7, 8] {
            buf.0.fill(0xA5);
            // SAFETY: `offset + STAT_SIZE <= STATX_SIZE + 16` inside `buf.0`.
            assert!(unsafe { write_stat_to_ptr(&data, dev, buf.0.as_mut_ptr().add(offset)) });
            assert_eq!(&buf.0[offset..offset + STAT_SIZE], &expected_stat);
            assert!(buf.0[..offset].iter().all(|&b| b == 0xA5));
            assert!(buf.0[offset + STAT_SIZE..].iter().all(|&b| b == 0xA5));

            buf.0.fill(0xA5);
            // SAFETY: `offset + STATX_SIZE <= STATX_SIZE + 16` inside `buf.0`.
            assert!(unsafe { write_statx_to_ptr(&data, dev, buf.0.as_mut_ptr().add(offset)) });
            assert_eq!(&buf.0[offset..offset + STATX_SIZE], &expected_statx);
            assert!(buf.0[..offset].iter().all(|&b| b == 0xA5));
            assert!(buf.0[offset + STATX_SIZE..].iter().all(|&b| b == 0xA5));
        }
        buf.0.fill(0x5A);
        let bad_ns = Metadata {
            mtime: Timestamp {
                seconds: 0,
                nanoseconds: 1_000_000_000,
            },
            ..data
        };
        // SAFETY: `buf.0` is at least `STATX_SIZE` bytes; failure must leave it untouched.
        assert!(!unsafe { write_stat_to_ptr(&bad_ns, dev, buf.0.as_mut_ptr()) });
        assert!(!unsafe { write_statx_to_ptr(&bad_ns, dev, buf.0.as_mut_ptr()) });
        assert!(buf.0.iter().all(|&b| b == 0x5A));
    }

    #[test]
    fn dirent_wire_alignment_cookie_and_refusals() {
        let mut out = [0xaa; 300];
        assert_eq!(dirent_bytes(&mut out[..23], 3, 4, 8, b"a"), None);
        assert!(out.iter().all(|&b| b == 0xaa));
        assert_eq!(dirent_bytes(&mut out, 0x123456789, 9, 8, b"file"), Some(24));
        assert_eq!(&out[..8], &0x123456789u64.to_le_bytes());
        assert_eq!(&out[8..16], &9i64.to_le_bytes());
        assert_eq!(
            &out[16..],
            [&[24, 0, 8][..], &b"file\0"[..], &[0xaa; 276][..]].concat()
        );
        assert_eq!(dirent_type(1), Some(8));
        assert_eq!(dirent_type(2), Some(4));
        assert_eq!(dirent_type(7), Some(10));
        assert_eq!(dirent_type(8), None);
        assert!(dirent_bytes(&mut out, 1, 0, 0, b"bad/name").is_none());
    }
}
