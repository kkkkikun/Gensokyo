//! Bounded read-only FAT32 over a validated primary partition.
//! On-disk fields follow Microsoft's FAT32 specification (fatgen103).
//! Exposes ASCII short names, including the short aliases of long names.

use super::{
    ext4_file::{take_volume_identity, MAX_READ},
    ext4_ro::FsError,
    metadata::{anonymous_device, Metadata},
    partition::{Partition, PartitionDisk, Sector, SECTOR_BYTES},
    vfs::Entry,
};
use alloc::{rc::Rc, vec::Vec};

const MIN_CLUSTERS: u64 = 65_525;
const FIRST_RESERVED_CLUSTER: u64 = 0x0fff_fff0;
const MAX_FILE_CHAIN: u32 = 4096;
const MAX_DIR_SECTORS: u32 = 128;
const MAX_ENTRIES: usize = 512;

fn word(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(data[at..at + 2].try_into().unwrap())
}

fn dword(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

#[derive(Clone, Copy)]
struct Record {
    inode: u64,
    cluster: u32,
    size: u32,
    directory: bool,
}

/// Capability retained by an open description or cwd. An unmount can drop
/// the mount's reference only after all nodes from this generation are gone.
#[derive(Clone)]
pub struct Node {
    volume: Rc<Volume>,
    record: Record,
}

impl Node {
    pub fn is_directory(&self) -> bool {
        self.record.directory
    }

    pub fn mode(&self) -> u16 {
        if self.is_directory() {
            0o040555
        } else {
            0o100444
        }
    }
}

pub(super) struct Volume {
    partition: Partition,
    total_sectors: u64,
    fat_start: u64,
    data_start: u64,
    sectors_per_cluster: u64,
    cluster_limit: u32,
    root: u32,
    device: u64,
}

impl Volume {
    pub(super) fn open(
        disk: &mut dyn PartitionDisk,
        partition: Partition,
    ) -> Result<Rc<Self>, FsError> {
        let mut sector = [0; SECTOR_BYTES];
        disk.read_sector(partition.start, &mut sector)?;
        let sectors_per_cluster = u64::from(sector[13]);
        let reserved = u64::from(word(&sector, 14));
        let fats = u64::from(sector[16]);
        let total_sectors = u64::from(dword(&sector, 32));
        let fat_sectors = u64::from(dword(&sector, 36));
        let flags = word(&sector, 40);
        if sector[510..] != [0x55, 0xaa]
            || word(&sector, 11) != SECTOR_BYTES as u16
            || !sectors_per_cluster.is_power_of_two()
            || sectors_per_cluster > 128
            || reserved == 0
            || !matches!(fats, 1 | 2)
            || word(&sector, 17) != 0
            || word(&sector, 19) != 0
            || word(&sector, 22) != 0
            || word(&sector, 42) != 0
            || fat_sectors == 0
            || total_sectors > partition.len
        {
            return Err(FsError::Corrupt("FAT32 boot sector"));
        }
        let active_fat = if flags & 0x80 == 0 {
            0
        } else {
            u64::from(flags & 0x0f)
        };
        if active_fat >= fats {
            return Err(FsError::Corrupt("FAT32 active FAT"));
        }
        let data_start = reserved + fats * fat_sectors;
        let clusters = total_sectors
            .checked_sub(data_start)
            .ok_or(FsError::Corrupt("FAT32 data area"))?
            / sectors_per_cluster;
        if clusters < MIN_CLUSTERS
            || clusters + 2 > FIRST_RESERVED_CLUSTER
            || clusters + 2 > fat_sectors * (SECTOR_BYTES as u64 / 4)
        {
            return Err(FsError::Corrupt("FAT32 cluster count"));
        }
        let mut volume = Self {
            partition,
            total_sectors,
            fat_start: reserved + active_fat * fat_sectors,
            data_start,
            sectors_per_cluster,
            cluster_limit: (clusters + 2) as u32,
            root: dword(&sector, 44),
            device: 0,
        };
        let first = volume.cluster_sector(volume.root)?;
        // Reject a free/bad root chain entry and verify root data is readable.
        volume.next(disk, volume.root)?;
        volume.read_sector(disk, first, &mut sector)?;
        volume.device = anonymous_device(take_volume_identity()?).ok_or(FsError::Overflow)?;
        Rc::try_new(volume).map_err(|_| FsError::NoMemory)
    }

    fn read_sector(
        &self,
        disk: &mut dyn PartitionDisk,
        sector: u64,
        out: &mut Sector,
    ) -> Result<(), FsError> {
        if sector >= self.total_sectors {
            return Err(FsError::OutsideDevice);
        }
        disk.read_sector(
            self.partition
                .start
                .checked_add(sector)
                .ok_or(FsError::Overflow)?,
            out,
        )
    }

    fn cluster_sector(&self, cluster: u32) -> Result<u64, FsError> {
        if !(2..self.cluster_limit).contains(&cluster) {
            return Err(FsError::Corrupt("FAT32 cluster number"));
        }
        Ok(self.data_start + u64::from(cluster - 2) * self.sectors_per_cluster)
    }

    fn next(&self, disk: &mut dyn PartitionDisk, cluster: u32) -> Result<Option<u32>, FsError> {
        self.cluster_sector(cluster)?;
        let offset = u64::from(cluster) * 4;
        let mut sector = [0; SECTOR_BYTES];
        self.read_sector(
            disk,
            self.fat_start + offset / SECTOR_BYTES as u64,
            &mut sector,
        )?;
        let next = dword(&sector, offset as usize % SECTOR_BYTES) & 0x0fff_ffff;
        if next >= 0x0fff_fff8 {
            return Ok(None);
        }
        self.cluster_sector(next)?;
        Ok(Some(next))
    }

    pub(super) fn root_node(self: &Rc<Self>) -> Node {
        Node {
            volume: self.clone(),
            record: Record {
                inode: 1,
                cluster: self.root,
                size: 0,
                directory: true,
            },
        }
    }

    pub(super) fn is_root(self: &Rc<Self>, node: &Node) -> bool {
        Rc::ptr_eq(self, &node.volume) && node.record.inode == 1
    }

    fn check_owner(self: &Rc<Self>, node: &Node) -> Result<(), FsError> {
        if !Rc::ptr_eq(self, &node.volume) {
            return Err(FsError::ForeignNode);
        }
        Ok(())
    }

    pub(super) fn metadata(self: &Rc<Self>, node: &Node) -> Result<(u64, Metadata), FsError> {
        self.check_owner(node)?;
        let size = u64::from(node.record.size);
        let sectors = size.div_ceil(self.sectors_per_cluster * SECTOR_BYTES as u64)
            * self.sectors_per_cluster;
        Ok((
            self.device,
            Metadata {
                inode: node.record.inode,
                mode: u32::from(node.mode()),
                links: 1,
                size,
                block_size: (self.sectors_per_cluster * SECTOR_BYTES as u64) as u32,
                blocks_512: sectors,
                ..Metadata::default()
            },
        ))
    }

    fn scan(
        self: &Rc<Self>,
        disk: &mut dyn PartitionDisk,
        parent: &Node,
        mut visit: impl FnMut(&[u8], Record) -> Result<bool, FsError>,
    ) -> Result<(), FsError> {
        self.check_owner(parent)?;
        if !parent.is_directory() {
            return Err(FsError::NotDirectory);
        }
        let mut chain = Chain::new(parent.record.cluster);
        let mut budget = MAX_DIR_SECTORS;
        let mut data = [0; SECTOR_BYTES];
        loop {
            let first = self.cluster_sector(chain.current)?;
            for sector in first..first + self.sectors_per_cluster {
                budget = budget.checked_sub(1).ok_or(FsError::TooLarge)?;
                self.read_sector(disk, sector, &mut data)?;
                for (index, entry) in data.chunks_exact(32).enumerate() {
                    if entry[0] == 0 {
                        return Ok(());
                    }
                    let mut name = [0; 12];
                    let Some(len) = short_name(entry, &mut name) else {
                        continue;
                    };
                    let cluster = ((u32::from(word(entry, 20)) << 16) | u32::from(word(entry, 26)))
                        & 0x0fff_ffff;
                    let size = dword(entry, 28);
                    let directory = entry[11] & 0x10 != 0;
                    if directory || size != 0 || cluster != 0 {
                        self.cluster_sector(cluster)?;
                    }
                    let record = Record {
                        inode: 2 + sector * (SECTOR_BYTES as u64 / 32) + index as u64,
                        cluster,
                        size,
                        directory,
                    };
                    if visit(&name[..len], record)? {
                        return Ok(());
                    }
                }
            }
            if !chain.advance(self, disk)? {
                return Ok(());
            }
        }
    }

    pub(super) fn child(
        self: &Rc<Self>,
        disk: &mut dyn PartitionDisk,
        parent: &Node,
        name: &[u8],
    ) -> Result<Node, FsError> {
        let mut found = None;
        self.scan(disk, parent, |short, record| {
            if short.eq_ignore_ascii_case(name) {
                found = Some(record);
            }
            Ok(found.is_some())
        })?;
        Ok(Node {
            volume: self.clone(),
            record: found.ok_or(FsError::NotFound)?,
        })
    }

    pub(super) fn read_dir(
        self: &Rc<Self>,
        disk: &mut dyn PartitionDisk,
        node: &Node,
    ) -> Result<Vec<Entry>, FsError> {
        let mut entries = Vec::new();
        self.scan(disk, node, |short, record| {
            if entries.len() == MAX_ENTRIES {
                return Err(FsError::TooLarge);
            }
            entries.try_reserve(1).map_err(|_| FsError::NoMemory)?;
            let mut name = Vec::new();
            name.try_reserve_exact(short.len())
                .map_err(|_| FsError::NoMemory)?;
            name.extend_from_slice(short);
            entries.push(Entry {
                inode: record.inode,
                file_type: if record.directory { 2 } else { 1 },
                name,
            });
            Ok(false)
        })?;
        Ok(entries)
    }

    pub(super) fn read_at(
        self: &Rc<Self>,
        disk: &mut dyn PartitionDisk,
        node: &Node,
        offset: u64,
        out: &mut [u8],
    ) -> Result<usize, FsError> {
        self.check_owner(node)?;
        if node.is_directory() {
            return Err(FsError::IsDirectory);
        }
        if out.len() > MAX_READ {
            return Err(FsError::RequestTooLarge);
        }
        let len = out
            .len()
            .min(u64::from(node.record.size).saturating_sub(offset) as usize);
        if len == 0 {
            return Ok(0);
        }
        let cluster_bytes = self.sectors_per_cluster * SECTOR_BYTES as u64;
        let mut chain = Chain::new(node.record.cluster);
        let mut offset_in_cluster = offset % cluster_bytes;
        for _ in 0..offset / cluster_bytes {
            if !chain.advance(self, disk)? {
                return Err(FsError::Corrupt("short FAT32 file chain"));
            }
        }
        let mut copied = 0;
        let mut sector = [0; SECTOR_BYTES];
        while copied < len {
            let lba = self.cluster_sector(chain.current)? + offset_in_cluster / SECTOR_BYTES as u64;
            self.read_sector(disk, lba, &mut sector)?;
            let start = (offset_in_cluster % SECTOR_BYTES as u64) as usize;
            let count = (len - copied).min(SECTOR_BYTES - start);
            out[copied..copied + count].copy_from_slice(&sector[start..start + count]);
            copied += count;
            offset_in_cluster += count as u64;
            if copied < len && offset_in_cluster == cluster_bytes {
                if !chain.advance(self, disk)? {
                    return Err(FsError::Corrupt("short FAT32 file chain"));
                }
                offset_in_cluster = 0;
            }
        }
        Ok(copied)
    }
}

fn short_name(entry: &[u8], out: &mut [u8; 12]) -> Option<usize> {
    // Skip deleted, volume/long-name slots and physical dot entries. The
    // namespace itself walks logical . and .. across the mount boundary.
    if matches!(entry[0], 0xe5 | b'.') || entry[11] & 0x08 != 0 {
        return None;
    }
    let base = entry[..8].iter().rposition(|&b| b != b' ')? + 1;
    let ext = entry[8..11]
        .iter()
        .rposition(|&b| b != b' ')
        .map_or(0, |i| i + 1);
    if !entry[..base]
        .iter()
        .chain(&entry[8..8 + ext])
        .all(|&b| b.is_ascii_graphic() && !matches!(b, b'/' | b'\\' | b'.'))
    {
        return None;
    }
    out[..base].copy_from_slice(&entry[..base]);
    if ext != 0 {
        out[base] = b'.';
        out[base + 1..base + 1 + ext].copy_from_slice(&entry[8..8 + ext]);
    }
    Some(base + if ext == 0 { 0 } else { 1 + ext })
}

struct Chain {
    current: u32,
    anchor: u32,
    span: u32,
    since_anchor: u32,
    steps: u32,
}

impl Chain {
    fn new(first: u32) -> Self {
        Self {
            current: first,
            anchor: first,
            span: 1,
            since_anchor: 0,
            steps: 0,
        }
    }

    // Brent's cycle detection keeps malformed chains bounded without reserving
    // memory in proportion to the partition or walking past a requested range.
    fn advance(&mut self, volume: &Volume, disk: &mut dyn PartitionDisk) -> Result<bool, FsError> {
        if self.steps == MAX_FILE_CHAIN {
            return Err(FsError::TooLarge);
        }
        let Some(next) = volume.next(disk, self.current)? else {
            return Ok(false);
        };
        if next == self.anchor {
            return Err(FsError::Corrupt("cyclic FAT32 chain"));
        }
        self.current = next;
        self.steps += 1;
        self.since_anchor += 1;
        if self.since_anchor == self.span {
            self.anchor = next;
            self.span *= 2;
            self.since_anchor = 0;
        }
        Ok(true)
    }
}
