#!/usr/bin/env python3
"""Check the emitted boot ABI, including integer-only kernel ELF flags."""

import struct
from pathlib import Path


def check(path, machine, abi_mask, abi_value):
    data = Path(path).read_bytes()
    header = struct.unpack_from("<16sHHIQQQIHHHHHH", data)
    ident, kind, actual_machine = header[:3]
    entry, phoff, flags = header[4], header[5], header[7]
    phentsize, phnum = header[9], header[10]
    assert ident[:6] == b"\x7fELF\x02\x01", f"{path}: expected little-endian ELF64"
    assert kind == 2 and actual_machine == machine, f"{path}: wrong executable ABI"
    assert flags & abi_mask == abi_value, f"{path}: unexpected floating-point ABI"
    assert entry == 0x80200000, f"{path}: wrong physical entry"
    executable_entry = False
    writable_data = False
    for index in range(phnum):
        segment = struct.unpack_from("<IIQQQQQQ", data, phoff + index * phentsize)
        seg_type, permissions, offset, virtual, physical, filesz, memsz, align = segment
        if seg_type != 1:  # PT_LOAD
            continue
        assert virtual == physical, f"{path}: bootstrap expects physical addressing"
        assert filesz <= memsz and offset + filesz <= len(data)
        assert permissions & 3 != 3, f"{path}: writable executable LOAD segment"
        assert align >= 4096 and virtual % align == offset % align
        executable_entry |= bool(permissions & 1 and virtual <= entry < virtual + memsz)
        writable_data |= bool(permissions & 2 and memsz > filesz)
    assert executable_entry and writable_data, f"{path}: missing code or BSS/stack"
    print(f"PASS: {path} ELF64, integer ABI, physical entry, separate RX/RW segments")


# RISC-V e_flags bits 1..2: soft=0; LoongArch bits 0..2: LP64S=1.
check("kernel-rv", 243, 0x6, 0)
check("kernel-la", 258, 0x7, 1)
