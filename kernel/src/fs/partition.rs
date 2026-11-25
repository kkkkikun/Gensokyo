//! Primary MBR entries for the first VirtIO disk. LBAs are 512-byte sectors.
//! Layout follows the UEFI specification, "Legacy Master Boot Record".

use super::ext4_ro::FsError;

pub const SECTOR_BYTES: usize = 512;
pub type Sector = [u8; SECTOR_BYTES];

#[derive(Clone, Copy)]
pub struct Partition {
    pub start: u64,
    pub len: u64,
    pub kind: u8,
}

/// Read-only access to the original disk, independent of the ext4 root window.
pub trait PartitionDisk {
    fn partition(&self, index: usize) -> Option<Partition>;
    fn read_sector(&mut self, lba: u64, out: &mut Sector) -> Result<(), FsError>;
}

pub fn parse_mbr(sector: &Sector, capacity: u64) -> Result<[Option<Partition>; 4], FsError> {
    if sector[510..] != [0x55, 0xaa] {
        return Err(FsError::Corrupt("MBR signature"));
    }
    let mut partitions: [Option<Partition>; 4] = [None; 4];
    for (index, entry) in sector[446..510].chunks_exact(16).enumerate() {
        let kind = entry[4];
        let start = u64::from(u32::from_le_bytes(entry[8..12].try_into().unwrap()));
        let len = u64::from(u32::from_le_bytes(entry[12..16].try_into().unwrap()));
        if kind == 0 && start == 0 && len == 0 {
            continue;
        }
        if !matches!(entry[0], 0 | 0x80) || kind == 0 || start == 0 || len == 0 {
            return Err(FsError::Corrupt("MBR partition entry"));
        }
        if matches!(kind, 0x05 | 0x0f | 0x85 | 0xee) {
            return Err(FsError::Unsupported("extended partitions and GPT"));
        }
        // Both operands were decoded from u32, so the LBA end fits u64.
        let end = start + len;
        if end > capacity {
            return Err(FsError::OutsideDevice);
        }
        if partitions
            .iter()
            .flatten()
            .any(|p| start < p.start + p.len && p.start < end)
        {
            return Err(FsError::Corrupt("overlapping MBR partitions"));
        }
        partitions[index] = Some(Partition { start, len, kind });
    }
    Ok(partitions)
}
