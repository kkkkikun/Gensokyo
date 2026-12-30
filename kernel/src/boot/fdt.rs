//! A deliberately bounded DTB v17 memory-map reader, not a general device API.

use super::{
    BootError, BootInfo, PciHostBridge, PciWindow, Region, Regions, VirtioMmioSlot,
    VirtioMmioSlots, MAX_DTB_SIZE, MAX_VIRTIO_MMIO_SLOTS,
};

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
    pci_device_type: bool,
    pci_device_type_seen: bool,
    reserved_root: bool,
    in_reserved: bool,
    chosen: bool,
    cpus: bool,
    #[cfg(feature = "smp-boot")]
    cpu: bool,
    cpu_child: bool,
    seen_child: bool,
    dynamic_reservation: bool,
    reg: Option<&'a [u8]>,
    initrd_start: Option<usize>,
    initrd_end: Option<usize>,
    /// The compatible strings of the node.
    compatible: Option<&'a [u8]>,
    /// The ranges property of the node: absent when the node does not have
    /// one, empty when the node states that its children keep their address.
    ranges: Option<bool>,
    /// Raw bytes of the `ranges` property, used for PCI host bridge parsing.
    ranges_raw: Option<&'a [u8]>,
    /// Raw bytes of `bus-range` property.
    bus_range: Option<&'a [u8]>,
    bus_range_seen: bool,
    dma_coherent: bool,
    /// Whether a property of the node appeared twice, which leaves the node
    /// ambiguous.
    ambiguous: bool,
    /// Whether the node already declared the number of cells of its
    /// addresses.
    address_cells_seen: bool,
    /// Whether the node already declared the number of cells of its sizes.
    size_cells_seen: bool,
    /// Whether the node is the bus of the platform, the direct child of the
    /// root that is named "soc".
    soc_bus: bool,
    /// Whether the parent of the node is the bus of the platform.
    soc_child: bool,
    /// Whether the node translates the addresses of its children.
    translated: bool,
    /// Whether a bus above the node translates the addresses of its
    /// children.
    ancestor_translated: bool,
    /// Whether this CPU node advertised any ISA description (`riscv,isa` or
    /// `riscv,isa-extensions`).
    cpu_isa_seen: bool,
    /// Whether this CPU node advertised the `Zbb` extension.
    cpu_has_zbb: bool,
    /// Whether this CPU node advertised the `Sstc` extension (`stimecmp`).
    cpu_has_sstc: bool,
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
        pci_device_type: false,
        pci_device_type_seen: false,
        reserved_root: false,
        in_reserved: false,
        chosen: false,
        cpus: false,
        #[cfg(feature = "smp-boot")]
        cpu: false,
        cpu_child: false,
        seen_child: false,
        dynamic_reservation: false,
        reg: None,
        initrd_start: None,
        initrd_end: None,
        compatible: None,
        ranges: None,
        ranges_raw: None,
        bus_range: None,
        bus_range_seen: false,
        dma_coherent: false,
        ambiguous: false,
        address_cells_seen: false,
        size_cells_seen: false,
        soc_bus: false,
        soc_child: false,
        translated: false,
        ancestor_translated: false,
        cpu_isa_seen: false,
        cpu_has_zbb: false,
        cpu_has_sstc: false,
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
        entropy: None,
        ram: Regions::default(),
        reserved: Regions::default(),
        #[cfg(feature = "smp-boot")]
        cpus: super::topology::Cpus::default(),
        dtb: Region::from_size(address, total)?,
        initrd: None,
        timebase: None,
        virtio_mmio: VirtioMmioSlots::default(),
        pci_host: None,
        goldfish_rtc: false,
        cboz_block_size: None,
        has_zbb: false,
        has_sstc: false,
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
    let mut timebase = None;
    let mut cboz_block_size: Option<u32> = None;
    let mut cboz_conflict = false;
    let mut isa_cpus_seen = 0usize;
    let mut zbb_all = true;
    let mut sstc_all = true;
    let mut pci_host = None;
    let mut pci_host_count = 0usize;
    let mut rtc_nodes = 0usize;
    // The boot has no heap yet, so the candidates live in a fixed array.
    let mut candidates = [None; MAX_VIRTIO_MMIO_SLOTS];
    let mut candidate_count = 0usize;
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
                    // The addresses of the children of a bus are translated
                    // when the bus has ranges. This kernel does not implement
                    // that translation, so it has to know that it is there.
                    node.ancestor_translated = parent.translated || parent.ancestor_translated;
                    // The bus of the platform is the direct child of the root
                    // that is named "soc", and only the devices below it are
                    // looked at.
                    node.soc_bus = depth == 1 && name == b"soc";
                    node.soc_child = parent.soc_bus;
                    node.enabled = parent.enabled;
                    node.in_reserved = parent.reserved_root || parent.in_reserved;
                }
                node.memory = depth == 1 && (name == b"memory" || name.starts_with(b"memory@"));
                node.reserved_root = depth == 1 && name == b"reserved-memory";
                node.chosen = depth == 1 && name == b"chosen";
                node.cpus = depth == 1 && name == b"cpus";
                node.cpu_child = depth == 2 && stack[depth - 1].cpus;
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
                #[cfg(feature = "smp-boot")]
                if node.cpu_child && node.cpu {
                    // CPU reg encodes one hardware ID without a size.
                    // Reject the entire launch map without breaking memory discovery.
                    let cells = node.reg_address_cells;
                    let id = node
                        .reg
                        .filter(|reg| {
                            !node.ambiguous
                                && node.reg_size_cells == 0
                                && (1..=2).contains(&cells)
                                && reg.len() == cells * 4
                        })
                        .and_then(|reg| read_cells(reg, 0, cells));
                    if id.is_none_or(|id| info.cpus.insert(id).is_err()) {
                        info.cpus.invalid = true;
                    }
                }
                if node.cpu_child && node.cpu_isa_seen {
                    isa_cpus_seen += 1;
                    zbb_all &= node.cpu_has_zbb;
                    sstc_all &= node.cpu_has_sstc;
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
                if let Some(compatible) = node.compatible {
                    if compatible_contains(compatible, b"pci-host-ecam-generic")
                        && node.pci_device_type
                        && node.depth == 1
                    {
                        pci_host_count += 1;
                        if pci_host_count == 1 {
                            pci_host = parse_pci_host_bridge(&node);
                        } else {
                            // Fail closed if the DTB declares more than one
                            // root-level ECAM PCIe host bridge.
                            pci_host = None;
                        }
                    }
                    if compatible_contains(compatible, b"google,goldfish-rtc") {
                        rtc_nodes += 1;
                        // QEMU v10.0.2 hw/riscv/virt.c advertises one page
                        // at 0x101000 on the untranslated platform bus.
                        if node.soc_child && !node.ancestor_translated && !node.ambiguous {
                            if let Some(reg) = node.reg {
                                let mut entries = 0;
                                let decoded = for_each_reg(
                                    reg,
                                    node.reg_address_cells,
                                    node.reg_size_cells,
                                    |region| {
                                        entries += 1;
                                        info.goldfish_rtc =
                                            region.start == 0x101000 && region.end == 0x102000;
                                        Ok(())
                                    },
                                );
                                info.goldfish_rtc &= decoded.is_ok() && entries == 1;
                            }
                        }
                    }
                    if compatible_contains(compatible, b"virtio,mmio") {
                        // A slot is a candidate only when it sits directly
                        // below the bus of the platform, when that bus
                        // states with an empty ranges property that the
                        // addresses of its children are the addresses of the
                        // machine, and when the bus declares both the number
                        // of cells of its addresses and the number of cells
                        // of its sizes. A bus that declares only one of the
                        // two leaves the shape of the other one at the
                        // mercy of the default of the reader, so the reader
                        // does not use it. A slot below another bus, a slot
                        // below a bus that translates its children and a slot
                        // below a bus that says nothing about the
                        // translation are all left out: the kernel does not
                        // compute an address that it cannot read from the
                        // tree, and it does not treat a device as memory.
                        let bus = if depth > 0 {
                            Some(&stack[depth - 1])
                        } else {
                            None
                        };
                        let bus_usable = match bus {
                            Some(bus) => {
                                bus.soc_bus
                                    && !bus.ambiguous
                                    && bus.ranges == Some(false)
                                    && bus.address_cells_seen
                                    && bus.size_cells_seen
                                    && (1..=2).contains(&bus.child_address_cells)
                                    && (1..=2).contains(&bus.child_size_cells)
                                    && !bus.translated
                                    && !bus.ancestor_translated
                            }
                            None => false,
                        };
                        if node.soc_child
                            && bus_usable
                            && !node.ambiguous
                            && !node.ancestor_translated
                            && (1..=2).contains(&node.reg_address_cells)
                            && (1..=2).contains(&node.reg_size_cells)
                        {
                            if let Some(reg) = node.reg {
                                // The property has to describe exactly one
                                // region. A property with more regions is
                                // left out, because the kernel does not know
                                // which region of it is the device.
                                let width = (node.reg_address_cells + node.reg_size_cells) * 4;
                                if reg.len() == width {
                                    let address = match read_cells(reg, 0, node.reg_address_cells) {
                                        Some(address) => address,
                                        None => continue,
                                    };
                                    let size = match read_cells(
                                        reg,
                                        node.reg_address_cells * 4,
                                        node.reg_size_cells,
                                    ) {
                                        Some(size) => size,
                                        None => continue,
                                    };
                                    if size != 0 && address.checked_add(size).is_some() {
                                        if candidate_count == MAX_VIRTIO_MMIO_SLOTS {
                                            // The platform has eight slots. A
                                            // device tree with more is not a
                                            // device tree of that platform.
                                            return Err(BootError::Capacity);
                                        }
                                        candidates[candidate_count] =
                                            Some(VirtioMmioSlot { address, size });
                                        candidate_count += 1;
                                    }
                                }
                            }
                        }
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
                    b"#address-cells" => {
                        node.child_address_cells = one_word(value)? as usize;
                        if node.address_cells_seen {
                            node.ambiguous = true;
                        }
                        node.address_cells_seen = true;
                    }
                    b"#size-cells" => {
                        node.child_size_cells = one_word(value)? as usize;
                        if node.size_cells_seen {
                            node.ambiguous = true;
                        }
                        node.size_cells_seen = true;
                    }
                    b"device_type" => match c_string(value) {
                        #[cfg(feature = "smp-boot")]
                        b"cpu" => node.cpu = true,
                        b"memory" => node.memory = true,
                        b"pci" => {
                            if node.pci_device_type_seen {
                                node.ambiguous = true;
                            }
                            node.pci_device_type = true;
                            node.pci_device_type_seen = true;
                        }
                        _ => (),
                    },
                    b"status" => node.enabled &= matches!(c_string(value), b"ok" | b"okay"),
                    b"reg" => {
                        if node.reg.is_some() {
                            // A second region property leaves the node
                            // ambiguous, and the reader does not guess which
                            // of the two regions is the device.
                            node.ambiguous = true;
                        } else {
                            node.reg = Some(value);
                        }
                    }
                    b"compatible" => {
                        if node.compatible.is_some() {
                            node.ambiguous = true;
                        } else {
                            node.compatible = Some(value);
                        }
                    }
                    b"ranges" if (node.reserved_root || node.in_reserved) && !value.is_empty() => {
                        return Err(BootError::Unsupported("translated reserved memory"));
                    }
                    b"ranges" => {
                        // A bus that translates the addresses of its children
                        // describes the translation in this property. The
                        // kernel does not implement it and has to know that
                        // it is there. A bus without the property and a bus
                        // with an empty property are two different things,
                        // and the reader keeps them apart.
                        if node.ranges.is_some() {
                            node.ambiguous = true;
                        } else {
                            node.ranges = Some(!value.is_empty());
                            node.ranges_raw = Some(value);
                            node.translated = !value.is_empty();
                        }
                    }
                    b"bus-range" => {
                        if node.bus_range_seen {
                            node.ambiguous = true;
                        } else {
                            node.bus_range_seen = true;
                            node.bus_range = Some(value);
                        }
                    }
                    b"dma-coherent" => node.dma_coherent = true,
                    b"size" if node.in_reserved => node.dynamic_reservation = true,
                    b"rng-seed" if node.chosen => {
                        if info.entropy.is_some() || value.len() < 32 || value.len() > 256 {
                            return Err(BootError::Malformed("rng-seed"));
                        }
                        let mut seed = [0u8; 32];
                        seed.copy_from_slice(&value[..32]);
                        info.entropy = Some(crate::random::Seed::from_bytes(seed));
                    }
                    b"linux,initrd-start" if node.chosen => node.initrd_start = Some(cells(value)?),
                    b"linux,initrd-end" if node.chosen => node.initrd_end = Some(cells(value)?),
                    b"linux,usable-memory-range" if node.chosen => {
                        return Err(BootError::Unsupported("restricted usable memory"));
                    }
                    b"riscv,cboz-block-size" if node.cpu_child => {
                        if value.len() == 4 {
                            let sz = word(value, 0)?;
                            if sz.is_power_of_two() {
                                match cboz_block_size {
                                    None => cboz_block_size = Some(sz),
                                    Some(prev) if prev == sz => (),
                                    Some(_) => cboz_conflict = true,
                                }
                            }
                        }
                    }
                    b"riscv,isa" if node.cpu_child => {
                        node.cpu_isa_seen = true;
                        node.cpu_has_zbb |= riscv_isa_has_ext(value, b"zbb");
                        node.cpu_has_sstc |= riscv_isa_has_ext(value, b"sstc");
                    }
                    b"riscv,isa-extensions" if node.cpu_child => {
                        node.cpu_isa_seen = true;
                        node.cpu_has_zbb |= riscv_isa_extensions_has_ext(value, b"zbb");
                        node.cpu_has_sstc |= riscv_isa_extensions_has_ext(value, b"sstc");
                    }
                    b"timebase-frequency" if node.cpus => {
                        // The frequency of the time base of the machine. The
                        // device tree specification gives it as a cell, so it
                        // is four or eight bytes in big endian order. A
                        // second property of the same name would leave the
                        // frequency ambiguous, so it is refused.
                        if timebase.is_some() {
                            return Err(BootError::Malformed("repeated timebase-frequency"));
                        }
                        let frequency = match value.len() {
                            4 => u64::from(word(value, 0)?),
                            8 => u64::from_be_bytes(value.try_into().unwrap()),
                            _ => return Err(BootError::Malformed("timebase-frequency")),
                        };
                        if frequency == 0 {
                            return Err(BootError::Malformed("timebase-frequency"));
                        }
                        timebase = Some(frequency);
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
    info.timebase = timebase;
    info.cboz_block_size = if cboz_conflict { None } else { cboz_block_size };
    info.has_zbb = isa_cpus_seen > 0 && zbb_all;
    info.has_sstc = isa_cpus_seen > 0 && sstc_all;
    info.reserved.push(info.dtb)?;
    info.finish()?;
    // A slot that overlaps the memory of the machine is not a device: it is
    // left out, so that a device is never read through a mapping of the
    // random access memory. The candidates that survive are the ones that
    // the platform may support; the platform decides that, not the tree.
    let mut slots = VirtioMmioSlots::default();
    for candidate in candidates.iter().take(candidate_count).flatten() {
        // Two slots at the same address would describe one device twice, and
        // the reader does not count one device twice.
        if slots
            .as_slice()
            .iter()
            .any(|known| known.address == candidate.address)
        {
            return Err(BootError::Malformed("repeated virtio slot"));
        }
        let region = Region::from_size(candidate.address, candidate.size)?;
        if info.overlaps_memory_or_reserved(region) {
            continue;
        }
        slots.push(*candidate)?;
    }
    info.virtio_mmio = slots;
    info.goldfish_rtc &= rtc_nodes == 1
        && !info.overlaps_memory_or_reserved(Region {
            start: 0x101000,
            end: 0x102000,
        });
    if pci_host_count == 1 {
        if let Some(host) = pci_host {
            let mut valid = !info.overlaps_memory_or_reserved(host.ecam);
            let mmio32_region = host.mmio32.map(PciWindow::cpu_region).transpose()?;
            let mmio64_region = host.mmio64.map(PciWindow::cpu_region).transpose()?;
            if let Some(region) = mmio32_region {
                valid &= !info.overlaps_memory_or_reserved(region) && !region.overlaps(host.ecam);
            }
            if let Some(region) = mmio64_region {
                valid &= !info.overlaps_memory_or_reserved(region) && !region.overlaps(host.ecam);
            }
            if let (Some(r32), Some(r64)) = (mmio32_region, mmio64_region) {
                valid &= !r32.overlaps(r64);
            }
            if valid {
                info.pci_host = Some(host);
            }
        }
    }
    Ok(info)
}

/// Parse a direct root child `pci-host-ecam-generic` node into a bounded
/// [`PciHostBridge`], failing closed (`None`) on any ambiguity or malformed
/// property.
fn parse_pci_host_bridge(node: &Node<'_>) -> Option<PciHostBridge> {
    if node.ambiguous || node.ancestor_translated {
        return None;
    }
    if !node.address_cells_seen
        || node.child_address_cells != 3
        || !node.size_cells_seen
        || node.child_size_cells != 2
        || !(1..=2).contains(&node.reg_address_cells)
        || !(1..=2).contains(&node.reg_size_cells)
    {
        return None;
    }

    let reg = node.reg?;
    let reg_width = (node.reg_address_cells + node.reg_size_cells) * 4;
    if reg.len() != reg_width {
        return None;
    }
    let ecam_start = read_cells(reg, 0, node.reg_address_cells)?;
    let ecam_size = read_cells(reg, node.reg_address_cells * 4, node.reg_size_cells)?;
    if ecam_size == 0 {
        return None;
    }
    let ecam = Region::from_size(ecam_start, ecam_size).ok()?;

    let bus_range = node.bus_range?;
    if bus_range.len() != 8 {
        return None;
    }
    let bus_start_raw = word(bus_range, 0).ok()?;
    let bus_end_raw = word(bus_range, 4).ok()?;
    if bus_start_raw > bus_end_raw {
        return None;
    }
    let bus_start = u8::try_from(bus_start_raw).ok()?;
    let bus_end = u8::try_from(bus_end_raw).ok()?;
    let bus_count = usize::from(bus_end) - usize::from(bus_start) + 1;
    let ecam_needed = bus_count.checked_mul(0x10_0000)?;
    if ecam_size < ecam_needed {
        return None;
    }

    let ranges = node.ranges_raw?;
    let entry_bytes = (3 + node.reg_address_cells + 2) * 4;
    if ranges.is_empty() || ranges.len() % entry_bytes != 0 {
        return None;
    }

    let mut mmio32: Option<PciWindow> = None;
    let mut mmio64: Option<PciWindow> = None;
    for tuple in ranges.chunks_exact(entry_bytes) {
        let phys_hi = word(tuple, 0).ok()?;
        let space_code = (phys_hi >> 24) & 0x3;
        let pci_hi = u64::from(word(tuple, 4).ok()?);
        let pci_lo = u64::from(word(tuple, 8).ok()?);
        let pci_start = (pci_hi << 32) | pci_lo;
        let cpu_start = read_cells(tuple, 12, node.reg_address_cells)?;
        let size = read_cells(tuple, 12 + node.reg_address_cells * 4, 2)?;
        if size == 0
            || pci_start.checked_add(size as u64).is_none()
            || cpu_start.checked_add(size).is_none()
        {
            return None;
        }
        let window = PciWindow {
            pci_start,
            cpu_start,
            size,
        };
        match space_code {
            1 => {
                // I/O space is not used for VirtIO-PCI memory BARs.
            }
            2 => {
                if mmio32.is_some() {
                    return None;
                }
                mmio32 = Some(window);
            }
            3 => {
                if mmio64.is_some() {
                    return None;
                }
                mmio64 = Some(window);
            }
            _ => return None,
        }
    }

    if mmio32.is_none() && mmio64.is_none() {
        return None;
    }

    Some(PciHostBridge {
        ecam,
        bus_start,
        bus_end,
        mmio32,
        mmio64,
        dma_coherent: node.dma_coherent,
    })
}

/// Read one address or one size of a region, with one or two cells.
///
/// The cells are big endian, and two cells hold a 64 bit value with the high
/// cell first. A value that does not fit into an address of this machine is
/// refused instead of being cut down.
fn read_cells(value: &[u8], offset: usize, cells: usize) -> Option<usize> {
    match cells {
        1 => Some(word(value, offset).ok()? as usize),
        2 => {
            let high = word(value, offset).ok()? as u64;
            let low = word(value, offset + 4).ok()? as u64;
            usize::try_from((high << 32) | low).ok()
        }
        _ => None,
    }
}

/// Whether the list of compatible strings contains the wanted one.
fn compatible_contains(value: &[u8], wanted: &[u8]) -> bool {
    value.split(|byte| *byte == 0).any(|entry| entry == wanted)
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

    #[cfg(feature = "smp-boot")]
    #[test]
    fn cpu_map_filters_disabled_and_rejects_incomplete_ids() {
        for malformed in [false, true] {
            let mut tree = Dtb::new(2, 2);
            tree.memory(0x8000_0000, 0x1000_0000, true);
            tree.begin(b"cpus");
            tree.property(b"#address-cells", &1u32.to_be_bytes());
            tree.property(b"#size-cells", &0u32.to_be_bytes());
            for id in [3u32, 2, 1, 0] {
                tree.begin(std::format!("cpu@{id}").as_bytes());
                tree.property(b"device_type", b"cpu\0");
                if id == 2 {
                    tree.property(b"status", b"disabled\0");
                }
                if id != 1 || !malformed {
                    tree.property(b"reg", &id.to_be_bytes());
                }
                tree.end();
            }
            tree.end();
            let mut info = parse(&tree.finish(&[]), 0x8f00_0000).unwrap();
            assert!(info.cpus.order(2).is_err());
            if malformed {
                assert!(info.cpus.order(3).is_err());
            } else {
                assert_eq!(info.cpus.order(3).unwrap(), &[3, 0, 1]);
            }
        }
    }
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
        /// A bus with one VirtIO slot behind it.
        fn virtio_bus(&mut self, address_cells: u32, size_cells: u32, ranges: &[u8]) {
            self.begin(b"soc");
            self.property(b"#address-cells", &address_cells.to_be_bytes());
            self.property(b"#size-cells", &size_cells.to_be_bytes());
            self.property(b"ranges", ranges);
        }
        /// A bus of the platform without a ranges property.
        fn soc_bus_without_ranges(&mut self, address_cells: u32, size_cells: u32) {
            self.begin(b"soc");
            self.property(b"#address-cells", &address_cells.to_be_bytes());
            self.property(b"#size-cells", &size_cells.to_be_bytes());
        }
        /// A bus of the platform that declares only one of the two numbers of
        /// cells.
        ///
        /// The shape of the missing one is left to the default of the reader,
        /// so the bus does not describe the regions of its children in a way
        /// that the reader can rely on.
        fn soc_bus_with_one_cells(&mut self, address_cells: Option<u32>, size_cells: Option<u32>) {
            self.begin(b"soc");
            if let Some(cells) = address_cells {
                self.property(b"#address-cells", &cells.to_be_bytes());
            }
            if let Some(cells) = size_cells {
                self.property(b"#size-cells", &cells.to_be_bytes());
            }
            self.property(b"ranges", &[]);
        }
        /// A bus below the bus of the platform, with an empty ranges property.
        fn nested_bus(&mut self) {
            self.begin(b"nested");
            self.property(b"#address-cells", &1u32.to_be_bytes());
            self.property(b"#size-cells", &1u32.to_be_bytes());
            self.property(b"ranges", &[]);
        }
        fn virtio_slot(&mut self, address: u32, size: u32, enabled: bool) {
            self.begin(b"virtio_mmio@10001000");
            self.property(b"compatible", b"virtio,mmio\0");
            let mut reg = address.to_be_bytes().to_vec();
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

    /// A device tree with one memory node and one VirtIO slot.
    fn virtio_dtb(
        address_cells: u32,
        size_cells: u32,
        ranges: &[u8],
        address: u32,
        size: u32,
        enabled: bool,
    ) -> Vec<u8> {
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.virtio_bus(address_cells, size_cells, ranges);
        tree.virtio_slot(address, size, enabled);
        tree.end();
        tree.finish(&[])
    }

    #[test]
    fn a_virtio_slot_of_the_platform_is_discovered() {
        let blob = virtio_dtb(1, 1, &[], 0x10001000, 0x1000, true);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert_eq!(info.virtio_mmio.len(), 1);
        let slot = info.virtio_mmio.as_slice()[0];
        assert_eq!(slot.address, 0x10001000);
        assert_eq!(slot.size, 0x1000);
    }

    #[test]
    fn a_virtio_slot_with_two_cells_for_the_address_is_discovered() {
        // The device tree of the machine uses two cells for the address and
        // two cells for the size of every region.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.virtio_bus(2, 2, &[]);
        tree.begin(b"virtio_mmio@10001000");
        tree.property(b"compatible", b"virtio,mmio\0");
        // Two cells for the address and two cells for the size: the high
        // cell comes first.
        let mut reg = 0u32.to_be_bytes().to_vec();
        reg.extend_from_slice(&0x10001000u32.to_be_bytes());
        reg.extend_from_slice(&0u32.to_be_bytes());
        reg.extend_from_slice(&0x1000u32.to_be_bytes());
        tree.property(b"reg", &reg);
        tree.end();
        tree.end();
        let blob = tree.finish(&[]);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert_eq!(info.virtio_mmio.len(), 1);
        assert_eq!(info.virtio_mmio.as_slice()[0].address, 0x10001000);
        assert_eq!(info.virtio_mmio.as_slice()[0].size, 0x1000);
    }

    #[test]
    fn a_disabled_virtio_slot_is_ignored() {
        let blob = virtio_dtb(1, 1, &[], 0x10001000, 0x1000, false);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert!(info.virtio_mmio.is_empty());
    }

    #[test]
    fn a_virtio_slot_on_a_translated_bus_is_ignored() {
        // The bus translates the addresses of its children. This kernel does
        // not implement that translation, so the slot is left out instead of
        // being read at an address that was never computed.
        let blob = virtio_dtb(1, 1, &[0, 0, 0, 0], 0x10001000, 0x1000, true);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert!(info.virtio_mmio.is_empty());
    }

    #[test]
    fn a_virtio_slot_with_the_wrong_cells_is_ignored() {
        let blob = virtio_dtb(2, 1, &[], 0x10001000, 0x1000, true);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert!(info.virtio_mmio.is_empty());
    }

    #[test]
    fn a_virtio_slot_with_a_short_reg_is_ignored() {
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.virtio_bus(1, 1, &[]);
        tree.begin(b"virtio_mmio@10001000");
        tree.property(b"compatible", b"virtio,mmio\0");
        tree.property(b"reg", &0x10001000u32.to_be_bytes());
        tree.end();
        tree.end();
        let blob = tree.finish(&[]);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert!(info.virtio_mmio.is_empty());
    }

    #[test]
    fn a_virtio_slot_below_a_bus_without_a_ranges_property_is_ignored() {
        // The bus does not say anything about the translation of the
        // addresses of its children, so the reader does not assume one.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.soc_bus_without_ranges(1, 1);
        tree.virtio_slot(0x10001000, 0x1000, true);
        tree.end();
        let blob = tree.finish(&[]);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert!(info.virtio_mmio.is_empty());
    }

    #[test]
    fn a_virtio_slot_below_a_nested_bus_is_ignored() {
        // The nested bus has an empty ranges property, but the bus above it
        // translates the addresses of its children, so the address of the
        // slot is not the address of the machine.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.virtio_bus(1, 1, &[]);
        tree.nested_bus();
        tree.virtio_slot(0x10001000, 0x1000, true);
        tree.end();
        tree.end();
        let blob = tree.finish(&[]);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert!(info.virtio_mmio.is_empty());
    }

    #[test]
    fn a_virtio_slot_below_a_bus_with_only_the_address_cells_is_ignored() {
        // The bus declares the number of cells of the addresses but not the
        // number of cells of the sizes, so the shape of the regions of its
        // children is not the one that the reader may assume. The region of
        // the slot below it is written for one cell of address and one cell
        // of size, so it would be readable without the rule; the reader does
        // not use a bus that says only half of the shape.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.soc_bus_with_one_cells(Some(1), None);
        tree.begin(b"virtio_mmio@10001000");
        tree.property(b"compatible", b"virtio,mmio\0");
        let mut reg = 0x10001000u32.to_be_bytes().to_vec();
        reg.extend_from_slice(&0x1000u32.to_be_bytes());
        tree.property(b"reg", &reg);
        tree.end();
        tree.end();
        let blob = tree.finish(&[]);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert!(info.virtio_mmio.is_empty());
    }

    #[test]
    fn a_virtio_slot_below_a_bus_with_only_the_size_cells_is_ignored() {
        // The bus declares the number of cells of the sizes but not the
        // number of cells of the addresses. The region of the slot below it
        // is written for two cells of address and one cell of size, so it
        // would be readable without the rule; the reader does not use a bus
        // that says only half of the shape.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.soc_bus_with_one_cells(None, Some(1));
        tree.begin(b"virtio_mmio@10001000");
        tree.property(b"compatible", b"virtio,mmio\0");
        let mut reg = 0u32.to_be_bytes().to_vec();
        reg.extend_from_slice(&0x10001000u32.to_be_bytes());
        reg.extend_from_slice(&0x1000u32.to_be_bytes());
        tree.property(b"reg", &reg);
        tree.end();
        tree.end();
        let blob = tree.finish(&[]);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert!(info.virtio_mmio.is_empty());
    }

    #[test]
    fn a_virtio_slot_outside_of_the_bus_of_the_platform_is_ignored() {
        // The slot is a direct child of the root and not of the bus of the
        // platform, so the reader does not look at it.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.virtio_slot(0x10001000, 0x1000, true);
        let blob = tree.finish(&[]);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert!(info.virtio_mmio.is_empty());
    }

    #[test]
    fn two_slots_at_the_same_address_are_refused() {
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.virtio_bus(1, 1, &[]);
        tree.virtio_slot(0x10001000, 0x1000, true);
        tree.virtio_slot(0x10001000, 0x1000, true);
        tree.end();
        let blob = tree.finish(&[]);
        assert_eq!(
            parse(&blob, 0x100000).unwrap_err(),
            BootError::Malformed("repeated virtio slot"),
            "one device must not be counted twice"
        );
    }

    #[test]
    fn a_virtio_slot_with_two_region_properties_is_ignored() {
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.virtio_bus(1, 1, &[]);
        tree.begin(b"virtio_mmio@10001000");
        tree.property(b"compatible", b"virtio,mmio\0");
        let mut reg = 0x10001000u32.to_be_bytes().to_vec();
        reg.extend_from_slice(&0x1000u32.to_be_bytes());
        tree.property(b"reg", &reg);
        tree.property(b"reg", &reg);
        tree.end();
        tree.end();
        let blob = tree.finish(&[]);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert!(info.virtio_mmio.is_empty());
    }

    #[test]
    fn a_virtio_slot_that_overlaps_a_reservation_is_ignored() {
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.virtio_bus(1, 1, &[]);
        tree.virtio_slot(0x10001000, 0x1000, true);
        tree.end();
        // The slot lies inside a reservation of the machine.
        let blob = tree.finish(&[(0x10000000, 0x2000)]);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert!(info.virtio_mmio.is_empty());
    }

    #[test]
    fn a_virtio_slot_that_overlaps_the_memory_is_ignored() {
        // A slot inside the memory of the machine is not a device.
        let blob = virtio_dtb(1, 1, &[], 0x80000000, 0x1000, true);
        let info = parse(&blob, 0x100000).expect("a device tree");
        assert!(info.virtio_mmio.is_empty());
    }

    #[test]
    fn more_virtio_slots_than_the_platform_has_are_refused() {
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.virtio_bus(1, 1, &[]);
        for index in 0..9u32 {
            tree.virtio_slot(0x10001000 + index * 0x1000, 0x1000, true);
        }
        tree.end();
        let blob = tree.finish(&[]);
        assert_eq!(
            parse(&blob, 0x100000).unwrap_err(),
            BootError::Capacity,
            "a device tree with more slots than the platform has must be refused"
        );
    }

    #[test]
    fn chosen_entropy_is_bounded_unique_and_debug_redacted() {
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.begin(b"chosen");
        tree.property(b"rng-seed", &[0x57; 32]);
        tree.end();
        let info = parse(&tree.finish(&[]), 0x81000000).unwrap();
        assert!(info.entropy.is_some());
        let display = alloc::format!("{:?}", info);
        assert!(display.contains("Seed(<redacted>)"));
        assert!(!display.contains("87, 87"));
        for length in [0, 31, 257] {
            let mut tree = Dtb::new(2, 2);
            tree.memory(0x80000000, 0x10000000, true);
            tree.begin(b"chosen");
            tree.property(b"rng-seed", &alloc::vec![1u8;length]);
            tree.end();
            assert!(matches!(
                parse(&tree.finish(&[]), 0x81000000),
                Err(BootError::Malformed("rng-seed"))
            ));
        }
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x80000000, 0x10000000, true);
        tree.begin(b"chosen");
        tree.property(b"rng-seed", &[1; 32]);
        tree.property(b"rng-seed", &[2; 32]);
        tree.end();
        assert!(matches!(
            parse(&tree.finish(&[]), 0x81000000),
            Err(BootError::Malformed("rng-seed"))
        ));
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

    fn pcie_ranges_la64() -> Vec<u8> {
        let mut ranges = Vec::new();
        // IOPORT: space_code=1 -> (0x0100_0000), pci=0x4000, cpu=0x1800_4000, size=0xc000
        for cell in [
            0x0100_0000u32,
            0,
            0x4000,
            0,
            0x1800_4000,
            0,
            0xc000,
            // MMIO32: space_code=2 -> (0x0200_0000), pci=0x4000_0000, cpu=0x4000_0000, size=0x4000_0000
            0x0200_0000,
            0,
            0x4000_0000,
            0,
            0x4000_0000,
            0,
            0x4000_0000,
        ] {
            ranges.extend_from_slice(&cell.to_be_bytes());
        }
        ranges
    }

    fn emit_pcie_host(tree: &mut Dtb, addr_cells: u32, ranges: &[u8], dma_coherent: bool) {
        tree.begin(b"pcie@20000000");
        tree.property(b"compatible", b"pci-host-ecam-generic\0");
        tree.property(b"device_type", b"pci\0");
        tree.property(b"#address-cells", &addr_cells.to_be_bytes());
        tree.property(b"#size-cells", &2u32.to_be_bytes());
        let mut bus_range = 0u32.to_be_bytes().to_vec();
        bus_range.extend_from_slice(&127u32.to_be_bytes());
        tree.property(b"bus-range", &bus_range);
        let mut reg = 0u64.to_be_bytes().to_vec();
        reg[0..8].copy_from_slice(&0x2000_0000u64.to_be_bytes());
        reg.extend_from_slice(&0x0800_0000u64.to_be_bytes());
        tree.property(b"reg", &reg);
        tree.property(b"ranges", ranges);
        if dma_coherent {
            tree.property(b"dma-coherent", &[]);
        }
        tree.end();
    }

    #[test]
    fn parses_loongarch_pcie_host_bridge_with_and_without_dma_coherent() {
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x8000_0000, 0x1000_0000, true);
        emit_pcie_host(&mut tree, 3, &pcie_ranges_la64(), true);
        let info = parse(&tree.finish(&[]), 0x10_0000).expect("valid la64 pci dtb");
        assert_eq!(
            info.pci_host,
            Some(PciHostBridge {
                ecam: Region {
                    start: 0x2000_0000,
                    end: 0x2800_0000,
                },
                bus_start: 0,
                bus_end: 127,
                mmio32: Some(PciWindow {
                    pci_start: 0x4000_0000,
                    cpu_start: 0x4000_0000,
                    size: 0x4000_0000,
                }),
                mmio64: None,
                dma_coherent: true,
            })
        );

        let mut tree = Dtb::new(2, 2);
        tree.memory(0x8000_0000, 0x1000_0000, true);
        emit_pcie_host(&mut tree, 3, &pcie_ranges_la64(), false);
        let info = parse(&tree.finish(&[]), 0x10_0000).expect("valid pci dtb without coherent");
        assert_eq!(info.pci_host.map(|h| h.dma_coherent), Some(false));
    }

    #[test]
    fn rejects_malformed_duplicate_nested_and_overlapping_pci_hosts() {
        // Truncated ranges fails closed to None.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x8000_0000, 0x1000_0000, true);
        let truncated = &pcie_ranges_la64()[..24];
        emit_pcie_host(&mut tree, 3, truncated, true);
        let info = parse(&tree.finish(&[]), 0x10_0000).unwrap();
        assert_eq!(info.pci_host, None);

        // Wrong #address-cells fails closed to None.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x8000_0000, 0x1000_0000, true);
        emit_pcie_host(&mut tree, 2, &pcie_ranges_la64(), true);
        let info = parse(&tree.finish(&[]), 0x10_0000).unwrap();
        assert_eq!(info.pci_host, None);

        // Duplicate root PCIe host bridges fail closed to None.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x8000_0000, 0x1000_0000, true);
        emit_pcie_host(&mut tree, 3, &pcie_ranges_la64(), true);
        emit_pcie_host(&mut tree, 3, &pcie_ranges_la64(), true);
        let info = parse(&tree.finish(&[]), 0x10_0000).unwrap();
        assert_eq!(info.pci_host, None);

        // RV64-style /soc/pci at depth == 2 is ignored by root PCI host discovery.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x8000_0000, 0x1000_0000, true);
        tree.virtio_bus(2, 2, &[]);
        emit_pcie_host(&mut tree, 3, &pcie_ranges_la64(), true);
        tree.end();
        let info = parse(&tree.finish(&[]), 0x10_0000).unwrap();
        assert_eq!(info.pci_host, None);

        // ECAM or MMIO32 overlapping RAM fails closed to None.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x4000_0000, 0x1000_0000, true);
        emit_pcie_host(&mut tree, 3, &pcie_ranges_la64(), true);
        let info = parse(&tree.finish(&[]), 0x10_0000).unwrap();
        assert_eq!(info.pci_host, None);

        // ECAM overlapping a reserved range fails closed to None.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x8000_0000, 0x1000_0000, true);
        emit_pcie_host(&mut tree, 3, &pcie_ranges_la64(), true);
        let info = parse(&tree.finish(&[(0x2100_0000, 0x1000)]), 0x10_0000).unwrap();
        assert_eq!(info.pci_host, None);
    }

    #[test]
    fn parses_consistent_riscv_cboz_block_size_and_rejects_mismatches() {
        // Consistent 64-byte Zicboz block size across CPUs succeeds.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x8000_0000, 0x1000_0000, true);
        tree.begin(b"cpus");
        tree.begin(b"cpu@0");
        tree.property(b"device_type", b"cpu\0");
        tree.property(b"riscv,cboz-block-size", &64u32.to_be_bytes());
        tree.end();
        tree.begin(b"cpu@1");
        tree.property(b"device_type", b"cpu\0");
        tree.property(b"riscv,cboz-block-size", &64u32.to_be_bytes());
        tree.end();
        tree.end();
        assert_eq!(
            parse(&tree.finish(&[]), 0x8f00_0000)
                .unwrap()
                .cboz_block_size,
            Some(64)
        );

        // Non-power-of-two block size fails closed to None.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x8000_0000, 0x1000_0000, true);
        tree.begin(b"cpus");
        tree.begin(b"cpu@0");
        tree.property(b"device_type", b"cpu\0");
        tree.property(b"riscv,cboz-block-size", &48u32.to_be_bytes());
        tree.end();
        tree.end();
        assert_eq!(
            parse(&tree.finish(&[]), 0x8f00_0000)
                .unwrap()
                .cboz_block_size,
            None
        );

        // Mismatched block sizes across CPUs fail closed to None.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x8000_0000, 0x1000_0000, true);
        tree.begin(b"cpus");
        tree.begin(b"cpu@0");
        tree.property(b"device_type", b"cpu\0");
        tree.property(b"riscv,cboz-block-size", &64u32.to_be_bytes());
        tree.end();
        tree.begin(b"cpu@1");
        tree.property(b"device_type", b"cpu\0");
        tree.property(b"riscv,cboz-block-size", &128u32.to_be_bytes());
        tree.end();
        tree.end();
        assert_eq!(
            parse(&tree.finish(&[]), 0x8f00_0000)
                .unwrap()
                .cboz_block_size,
            None
        );
    }

    #[test]
    fn parses_consistent_riscv_zbb_and_rejects_mismatches() {
        // Advertised via `riscv,isa` across two CPUs.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x8000_0000, 0x1000_0000, true);
        tree.begin(b"cpus");
        tree.begin(b"cpu@0");
        tree.property(b"device_type", b"cpu\0");
        tree.property(b"riscv,isa", b"rv64imafdc_zba_zbb_zbs_sstc\0");
        tree.end();
        tree.begin(b"cpu@1");
        tree.property(b"device_type", b"cpu\0");
        tree.property(b"riscv,isa-extensions", b"i\0m\0a\0c\0zbb\0sstc\0");
        tree.end();
        tree.end();
        let parsed = parse(&tree.finish(&[]), 0x8f00_0000).unwrap();
        assert!(parsed.has_zbb);
        assert!(parsed.has_sstc);

        // One CPU lacks Zbb/Sstc -> fail closed.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x8000_0000, 0x1000_0000, true);
        tree.begin(b"cpus");
        tree.begin(b"cpu@0");
        tree.property(b"device_type", b"cpu\0");
        tree.property(b"riscv,isa", b"rv64imafdc_zbb1p0_sstc1p0\0");
        tree.end();
        tree.begin(b"cpu@1");
        tree.property(b"device_type", b"cpu\0");
        tree.property(b"riscv,isa", b"rv64imafdc_zba\0");
        tree.end();
        tree.end();
        let parsed = parse(&tree.finish(&[]), 0x8f00_0000).unwrap();
        assert!(!parsed.has_zbb);
        assert!(!parsed.has_sstc);

        // Substring like `_zbbx` / `_sstcx` must not false-match.
        let mut tree = Dtb::new(2, 2);
        tree.memory(0x8000_0000, 0x1000_0000, true);
        tree.begin(b"cpus");
        tree.begin(b"cpu@0");
        tree.property(b"device_type", b"cpu\0");
        tree.property(b"riscv,isa", b"rv64imafdc_zbbx_sstcx\0");
        tree.end();
        tree.end();
        let parsed = parse(&tree.finish(&[]), 0x8f00_0000).unwrap();
        assert!(!parsed.has_zbb);
        assert!(!parsed.has_sstc);
    }
}

fn riscv_isa_has_ext(value: &[u8], ext: &[u8]) -> bool {
    let text = match value.iter().position(|&b| b == 0) {
        Some(pos) => &value[..pos],
        None => value,
    };
    // Skip the base ISA token (`rv64...`) and match underscore-separated
    // multi-letter extensions (`_<ext>` or `_<ext><digits>...`).
    text.split(|&b| b == b'_').skip(1).any(|tok| {
        tok.len() >= ext.len()
            && tok[..ext.len()].eq_ignore_ascii_case(ext)
            && (tok.len() == ext.len() || tok[ext.len()].is_ascii_digit())
    })
}

fn riscv_isa_extensions_has_ext(value: &[u8], ext: &[u8]) -> bool {
    value
        .split(|&b| b == 0)
        .any(|tok| tok.eq_ignore_ascii_case(ext))
}
