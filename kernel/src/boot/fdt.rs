//! A deliberately bounded DTB v17 memory-map reader, not a general device API.

use super::{BootError, BootInfo, Region, Regions, MAX_DTB_SIZE};

const MAX_DEPTH: usize = 32;

#[derive(Clone, Copy)]
struct Node<'a> {
    depth: usize,
    child_address_cells: usize,
    child_size_cells: usize,
    reg_address_cells: usize,
    reg_size_cells: usize,
    enabled: bool,
    memory: bool,
    reserved_root: bool,
    in_reserved: bool,
    chosen: bool,
    seen_child: bool,
    dynamic_reservation: bool,
    reg: Option<&'a [u8]>,
    initrd_start: Option<usize>,
    initrd_end: Option<usize>,
}

impl Node<'_> {
    const EMPTY: Self = Self {
        depth: 0,
        child_address_cells: 2,
        child_size_cells: 1,
        reg_address_cells: 2,
        reg_size_cells: 1,
        enabled: true,
        memory: false,
        reserved_root: false,
        in_reserved: false,
        chosen: false,
        seen_child: false,
        dynamic_reservation: false,
        reg: None,
        initrd_start: None,
        initrd_end: None,
    };
}

pub fn parse(bytes: &[u8], address: usize) -> Result<BootInfo, BootError> {
    if bytes.len() < 40 || word(bytes, 0)? != 0xd00d_feed {
        return Err(BootError::Malformed("DTB header"));
    }
    let total = word(bytes, 4)? as usize;
    if !(40..=MAX_DTB_SIZE).contains(&total) || total > bytes.len() {
        return Err(BootError::Malformed("DTB total size"));
    }
    let bytes = &bytes[..total];
    if word(bytes, 20)? < 17 || word(bytes, 24)? > 17 {
        return Err(BootError::Unsupported("DTB version"));
    }
    let structure_offset = word(bytes, 8)? as usize;
    let strings_offset = word(bytes, 12)? as usize;
    let mut reserve_offset = word(bytes, 16)? as usize;
    let structure = block(bytes, structure_offset, word(bytes, 36)? as usize)?;
    let strings = block(bytes, strings_offset, word(bytes, 32)? as usize)?;
    let structure_range = Region::from_size(structure_offset, structure.len())?;
    let strings_range = Region::from_size(strings_offset, strings.len())?;
    if structure_offset < 40
        || strings_offset < 40
        || structure_offset & 3 != 0
        || reserve_offset < 40
        || reserve_offset & 7 != 0
        || structure_range.overlaps(strings_range)
    {
        return Err(BootError::Malformed("DTB block layout"));
    }
    let mut info = BootInfo {
        ram: Regions::default(),
        reserved: Regions::default(),
        dtb: Region::from_size(address, total)?,
        initrd: None,
    };
    loop {
        let start = double_word(bytes, reserve_offset)?;
        let size = double_word(
            bytes,
            reserve_offset.checked_add(8).ok_or(BootError::Overflow)?,
        )?;
        let entry = Region::from_size(reserve_offset, 16)?;
        if entry.overlaps(structure_range) || entry.overlaps(strings_range) {
            return Err(BootError::Malformed("DTB reservation block overlap"));
        }
        reserve_offset = entry.end;
        if start == 0 && size == 0 {
            break;
        }
        info.reserved.push(Region::from_size(start, size)?)?;
    }

    let mut stack = [Node::EMPTY; MAX_DEPTH];
    let mut depth = 0;
    let mut cursor = 0;
    let mut root_seen = false;
    let mut initrd = None;
    loop {
        let token = word(structure, cursor)?;
        cursor = cursor.checked_add(4).ok_or(BootError::Overflow)?;
        match token {
            1 => {
                if depth == MAX_DEPTH {
                    return Err(BootError::Capacity);
                }
                let (name, consumed) = string_at(structure, cursor)?;
                cursor = align4(cursor.checked_add(consumed).ok_or(BootError::Overflow)?)?;
                if cursor > structure.len() {
                    return Err(BootError::Malformed("node name"));
                }
                if depth == 0 && (root_seen || !name.is_empty()) {
                    return Err(BootError::Malformed("DTB root"));
                }
                let mut node = Node {
                    depth,
                    ..Node::EMPTY
                };
                if depth != 0 {
                    let parent = &mut stack[depth - 1];
                    parent.seen_child = true;
                    node.reg_address_cells = parent.child_address_cells;
                    node.reg_size_cells = parent.child_size_cells;
                    node.enabled = parent.enabled;
                    node.in_reserved = parent.reserved_root || parent.in_reserved;
                }
                node.memory = depth == 1 && (name == b"memory" || name.starts_with(b"memory@"));
                node.reserved_root = depth == 1 && name == b"reserved-memory";
                node.chosen = depth == 1 && name == b"chosen";
                stack[depth] = node;
                depth += 1;
                root_seen = true;
            }
            2 => {
                if depth == 0 {
                    return Err(BootError::Malformed("unmatched END_NODE"));
                }
                depth -= 1;
                let node = stack[depth];
                if !node.enabled {
                    continue;
                }
                if node.memory && node.depth != 1 {
                    return Err(BootError::Unsupported("translated memory node"));
                }
                if node.in_reserved && node.depth > 2 && node.reg.is_some() {
                    return Err(BootError::Unsupported("nested reserved memory"));
                }
                if node.in_reserved && node.dynamic_reservation && node.reg.is_none() {
                    return Err(BootError::Unsupported("dynamic reserved memory"));
                }
                if node.memory || node.in_reserved {
                    if let Some(reg) = node.reg {
                        for_each_reg(reg, node.reg_address_cells, node.reg_size_cells, |region| {
                            if node.memory {
                                info.ram.push(region)
                            } else {
                                info.reserved.push(region)
                            }
                        })?;
                    } else if node.memory {
                        return Err(BootError::Malformed("memory node without reg"));
                    }
                }
                if node.chosen {
                    match (node.initrd_start, node.initrd_end) {
                        (Some(start), Some(end)) if start < end && initrd.is_none() => {
                            initrd = Some(Region { start, end });
                        }
                        (None, None) => (),
                        _ => return Err(BootError::Malformed("initrd range")),
                    }
                }
            }
            3 => {
                if depth == 0 {
                    return Err(BootError::Malformed("property outside node"));
                }
                let len = word(structure, cursor)? as usize;
                let name_offset =
                    word(structure, cursor.checked_add(4).ok_or(BootError::Overflow)?)? as usize;
                cursor = cursor.checked_add(8).ok_or(BootError::Overflow)?;
                let value = block(structure, cursor, len)?;
                cursor = align4(cursor.checked_add(len).ok_or(BootError::Overflow)?)?;
                let (name, _) = string_at(strings, name_offset)?;
                let node = &mut stack[depth - 1];
                if node.seen_child {
                    return Err(BootError::Malformed("property after child"));
                }
                match name {
                    b"#address-cells" => node.child_address_cells = one_word(value)? as usize,
                    b"#size-cells" => node.child_size_cells = one_word(value)? as usize,
                    b"device_type" if c_string(value) == b"memory" => node.memory = true,
                    b"status" => node.enabled &= matches!(c_string(value), b"ok" | b"okay"),
                    b"reg" => node.reg = Some(value),
                    b"ranges" if (node.reserved_root || node.in_reserved) && !value.is_empty() => {
                        return Err(BootError::Unsupported("translated reserved memory"));
                    }
                    b"size" if node.in_reserved => node.dynamic_reservation = true,
                    b"linux,initrd-start" if node.chosen => node.initrd_start = Some(cells(value)?),
                    b"linux,initrd-end" if node.chosen => node.initrd_end = Some(cells(value)?),
                    b"linux,usable-memory-range" if node.chosen => {
                        return Err(BootError::Unsupported("restricted usable memory"));
                    }
                    _ => (),
                }
            }
            4 => (),
            9 if depth == 0 && root_seen => break,
            _ => return Err(BootError::Malformed("DTB structure token")),
        }
    }
    if let Some(region) = initrd {
        info.reserved.push(region)?;
    }
    info.initrd = initrd;
    info.reserved.push(info.dtb)?;
    info.finish()?;
    Ok(info)
}

fn for_each_reg(
    value: &[u8],
    address_cells: usize,
    size_cells: usize,
    mut emit: impl FnMut(Region) -> Result<(), BootError>,
) -> Result<(), BootError> {
    if !(1..=2).contains(&address_cells) || !(1..=2).contains(&size_cells) {
        return Err(BootError::Unsupported("physical address cells"));
    }
    let address_bytes = address_cells * 4;
    let width = address_bytes + size_cells * 4;
    if value.is_empty() || value.len() % width != 0 {
        return Err(BootError::Malformed("memory reg tuples"));
    }
    for tuple in value.chunks_exact(width) {
        emit(Region::from_size(
            cells(&tuple[..address_bytes])?,
            cells(&tuple[address_bytes..])?,
        )?)?;
    }
    Ok(())
}

fn block(bytes: &[u8], offset: usize, len: usize) -> Result<&[u8], BootError> {
    let end = offset.checked_add(len).ok_or(BootError::Overflow)?;
    bytes
        .get(offset..end)
        .ok_or(BootError::Malformed("DTB bounds"))
}

fn word(bytes: &[u8], offset: usize) -> Result<u32, BootError> {
    Ok(u32::from_be_bytes(
        block(bytes, offset, 4)?.try_into().unwrap(),
    ))
}

fn one_word(bytes: &[u8]) -> Result<u32, BootError> {
    if bytes.len() != 4 {
        return Err(BootError::Malformed("cell count"));
    }
    word(bytes, 0)
}

fn double_word(bytes: &[u8], offset: usize) -> Result<usize, BootError> {
    usize::try_from(u64::from_be_bytes(
        block(bytes, offset, 8)?.try_into().unwrap(),
    ))
    .map_err(|_| BootError::Overflow)
}

fn cells(bytes: &[u8]) -> Result<usize, BootError> {
    match bytes.len() {
        4 => Ok(word(bytes, 0)? as usize),
        8 => double_word(bytes, 0),
        _ => Err(BootError::Malformed("physical cells")),
    }
}

fn string_at(bytes: &[u8], offset: usize) -> Result<(&[u8], usize), BootError> {
    let tail = bytes
        .get(offset..)
        .ok_or(BootError::Malformed("string offset"))?;
    let len = tail
        .iter()
        .position(|&b| b == 0)
        .ok_or(BootError::Malformed("unterminated string"))?;
    Ok((&tail[..len], len + 1))
}

fn c_string(bytes: &[u8]) -> &[u8] {
    bytes.strip_suffix(&[0]).unwrap_or(bytes)
}

fn align4(value: usize) -> Result<usize, BootError> {
    super::align_up(value, 4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    struct Dtb {
        structure: Vec<u8>,
        strings: Vec<u8>,
    }

    impl Dtb {
        fn new(address_cells: u32, size_cells: u32) -> Self {
            let mut tree = Self {
                structure: Vec::new(),
                strings: Vec::new(),
            };
            tree.begin(b"");
            tree.property(b"#address-cells", &address_cells.to_be_bytes());
            tree.property(b"#size-cells", &size_cells.to_be_bytes());
            tree
        }

        fn token(&mut self, token: u32) {
            self.structure.extend_from_slice(&token.to_be_bytes());
        }
        fn pad(&mut self) {
            while self.structure.len() % 4 != 0 {
                self.structure.push(0);
            }
        }
        fn begin(&mut self, name: &[u8]) {
            self.token(1);
            self.structure.extend_from_slice(name);
            self.structure.push(0);
            self.pad();
        }
        fn end(&mut self) {
            self.token(2);
        }
        fn property(&mut self, name: &[u8], value: &[u8]) {
            let offset = self.strings.len() as u32;
            self.strings.extend_from_slice(name);
            self.strings.push(0);
            self.token(3);
            self.token(value.len() as u32);
            self.token(offset);
            self.structure.extend_from_slice(value);
            self.pad();
        }
        fn memory(&mut self, start: u64, size: u64, enabled: bool) {
            self.begin(b"memory@0");
            self.property(b"device_type", b"memory\0");
            let mut reg = start.to_be_bytes().to_vec();
            reg.extend_from_slice(&size.to_be_bytes());
            self.property(b"reg", &reg);
            if !enabled {
                self.property(b"status", b"disabled\0");
            }
            self.end();
        }
        fn finish(mut self, reservations: &[(u64, u64)]) -> Vec<u8> {
            self.end();
            self.token(9);
            let structure_offset = 40 + 16 * (reservations.len() + 1);
            let strings_offset = structure_offset + self.structure.len();
            let size = strings_offset + self.strings.len();
            let mut blob = Vec::new();
            for value in [
                0xd00dfeed,
                size as u32,
                structure_offset as u32,
                strings_offset as u32,
                40,
                17,
                16,
                0,
                self.strings.len() as u32,
                self.structure.len() as u32,
            ] {
                blob.extend_from_slice(&value.to_be_bytes());
            }
            for &(start, size) in reservations.iter().chain(core::iter::once(&(0, 0))) {
                blob.extend_from_slice(&start.to_be_bytes());
                blob.extend_from_slice(&size.to_be_bytes());
            }
            blob.extend_from_slice(&self.structure);
            blob.extend_from_slice(&self.strings);
            blob
        }
    }

    #[test]
    fn discovers_split_ram_and_all_supported_reservation_sources() {
        let mut tree = Dtb::new(2, 2);
        tree.memory(0, 0x10000000, true);
        tree.memory(0x80000000, 0x10000000, true);
        tree.memory(0x90000000, 0x10000000, false);
        tree.begin(b"reserved-memory");
        tree.property(b"#address-cells", &2u32.to_be_bytes());
        tree.property(b"#size-cells", &2u32.to_be_bytes());
        tree.property(b"ranges", &[]);
        tree.begin(b"firmware@0");
        let mut reg = 0u64.to_be_bytes().to_vec();
        reg.extend_from_slice(&0x100000u64.to_be_bytes());
        tree.property(b"reg", &reg);
        tree.end();
        tree.end();
        tree.begin(b"chosen");
        tree.property(b"linux,initrd-start", &0x400000u64.to_be_bytes());
        tree.property(b"linux,initrd-end", &0x410000u64.to_be_bytes());
        tree.end();
        let blob = tree.finish(&[(0x200000, 0x3000)]);
        let info = parse(&blob, 0x100000).unwrap();
        assert_eq!(info.ram.as_slice().len(), 2);
        assert_eq!(info.ram.total_bytes().unwrap(), 512 * 1024 * 1024);
        for address in [0, 0x100000, 0x200000, 0x400000] {
            assert!(info.reserved.as_slice().iter().any(|r| r.contains(address)));
        }
        assert!(!info
            .usable(4096)
            .unwrap()
            .as_slice()
            .iter()
            .any(|r| r.contains(0x10000000)));
    }

    #[test]
    fn supports_one_cell_reg_and_ignores_unrelated_pci_cells() {
        let mut tree = Dtb::new(1, 1);
        tree.begin(b"memory@80000000");
        let mut reg = 0x80000000u32.to_be_bytes().to_vec();
        reg.extend_from_slice(&0x10000000u32.to_be_bytes());
        tree.property(b"reg", &reg);
        tree.end();
        tree.begin(b"pci");
        tree.property(b"#address-cells", &3u32.to_be_bytes());
        tree.property(b"reg", &[0; 20]);
        tree.end();
        assert_eq!(
            parse(&tree.finish(&[]), 0x8f000000)
                .unwrap()
                .ram
                .total_bytes()
                .unwrap(),
            0x10000000
        );
    }

    #[test]
    fn rejects_every_truncation_and_invalid_block_offset() {
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        let blob = tree.finish(&[]);
        for end in 0..blob.len() {
            assert!(parse(&blob[..end], 0x8f000000).is_err());
        }
        for field in [4, 8, 12, 16, 32, 36] {
            let mut bad = blob.clone();
            bad[field..field + 4].copy_from_slice(&u32::MAX.to_be_bytes());
            assert!(parse(&bad, 0x8f000000).is_err());
        }
        let mut bad = blob.clone();
        let offset = word(&blob, 8).unwrap() as usize;
        bad[offset..offset + 4].copy_from_slice(&9u32.to_be_bytes());
        assert!(parse(&bad, 0x8f000000).is_err());
    }

    #[test]
    fn rejects_overlapping_ram_overflow_and_missing_initrd_end() {
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.memory(0x88000000, 0x10000000, true);
        assert!(parse(&tree.finish(&[]), 0x8f000000).is_err());
        let mut tree = Dtb::new(2, 2);
        tree.memory(u64::MAX - 4095, 8192, true);
        assert!(matches!(
            parse(&tree.finish(&[]), 0x8f000000),
            Err(BootError::Overflow)
        ));
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.begin(b"chosen");
        tree.property(b"linux,initrd-start", &0x88000000u64.to_be_bytes());
        tree.end();
        assert!(parse(&tree.finish(&[]), 0x8f000000).is_err());
    }

    #[test]
    fn rejects_unsupported_reservations_instead_of_allocating_them() {
        for translated in [false, true] {
            let mut tree = Dtb::new(2, 2);
            tree.memory(0x80000000, 0x10000000, true);
            tree.begin(b"reserved-memory");
            if translated {
                tree.property(b"ranges", &[0; 16]);
            }
            tree.begin(b"dynamic");
            tree.property(b"size", &4096u64.to_be_bytes());
            tree.end();
            tree.end();
            assert!(matches!(
                parse(&tree.finish(&[]), 0x8f000000),
                Err(BootError::Unsupported(_))
            ));
        }
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.begin(b"reserved-memory");
        tree.property(b"ranges", &[]);
        tree.begin(b"container");
        tree.begin(b"nested");
        tree.property(b"reg", &[0; 16]);
        tree.end();
        tree.end();
        tree.end();
        assert!(matches!(
            parse(&tree.finish(&[]), 0x8f000000),
            Err(BootError::Unsupported(_))
        ));
    }

    #[test]
    fn bounds_depth_and_reservation_count_and_requires_enabled_ram() {
        let mut tree = Dtb::new(2, 2);
        for _ in 0..MAX_DEPTH {
            tree.begin(b"node");
        }
        assert!(matches!(
            parse(&tree.finish(&[]), 0x8f000000),
            Err(BootError::Capacity)
        ));
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        let reservations: Vec<_> = (0..65).map(|n| (n * 4096, 4096)).collect();
        assert!(matches!(
            parse(&tree.finish(&reservations), 0x8f000000),
            Err(BootError::Capacity)
        ));
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, false);
        assert!(matches!(
            parse(&tree.finish(&[]), 0x8f000000),
            Err(BootError::NoMemory)
        ));
    }
}
