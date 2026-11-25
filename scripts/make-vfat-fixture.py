#!/usr/bin/env python3
"""Create an original MBR test disk with an ext4 root and one FAT32 volume."""

import argparse
from pathlib import Path
import shutil
import struct

SECTOR = 512
FAT_TOTAL = 131072
RESERVED = 32
FAT_SECTORS = 1024
DATA = RESERVED + 2 * FAT_SECTORS


def write_at(stream, offset, data):
    stream.seek(offset)
    stream.write(data)


def entry(name, flags, cluster, size=0):
    assert len(name) == 11
    result = bytearray(32)
    result[:11] = name
    result[11] = flags
    struct.pack_into("<H", result, 20, cluster >> 16)
    struct.pack_into("<HI", result, 26, cluster & 0xFFFF, size)
    return result


def write_fat(stream, start, cyclic):
    def put(lba, data):
        write_at(stream, (start + lba) * SECTOR, data)

    def cluster(number, data):
        put(DATA + number - 2, data)

    boot = bytearray(SECTOR)
    boot[:11] = b"\xeb\x58\x90GNSKTEST"
    struct.pack_into("<HBHB", boot, 11, SECTOR, 1, RESERVED, 2)
    boot[21] = 0xF8
    struct.pack_into("<HHIIIHHIHH", boot, 24,
                     63, 255, start, FAT_TOTAL, FAT_SECTORS, 0, 0, 2, 1, 6)
    boot[64:67] = b"\x80\x00\x29"
    struct.pack_into("<I", boot, 67, 0x474E534B)
    boot[71:90] = b"GNSKTEST   FAT32   "
    boot[510:] = b"\x55\xaa"
    put(0, boot)
    put(6, boot)
    info = bytearray(SECTOR)
    struct.pack_into("<I", info, 0, 0x41615252)
    struct.pack_into("<III", info, 484, 0x61417272,
                     FAT_TOTAL - DATA - (8 if cyclic else 7), 10 if cyclic else 8)
    struct.pack_into("<I", info, 508, 0xAA550000)
    put(1, info)
    put(7, info)
    end = 0x0FFFFFFF
    table = bytearray(SECTOR)
    values = [0x0FFFFFF8, end, end, 7, end, end, end, 4, 8 if cyclic else 0, end]
    struct.pack_into("<" + "I" * len(values), table, 0, *values)
    for start_fat in (RESERVED, RESERVED + FAT_SECTORS):
        put(start_fat, table)
    data = bytes(65 + i % 23 for i in range(1123))
    root = (
        entry(b"GNSKTEST   ", 0x08, 0)
        + entry(b"HELLO   TXT", 0x20, 3, len(data))
        + entry(b"SUBDIR     ", 0x10, 5)
        + entry(b"LONGFI~1TXT", 0x20, 9, 6)
    )
    if cyclic:
        root += entry(b"BAD     TXT", 0x20, 8, 1024)
    cluster(2, root)
    cluster(3, data[:512])
    cluster(7, data[512:1024])
    cluster(4, data[1024:])
    cluster(5, entry(b".          ", 0x10, 5) + entry(b"..         ", 0x10, 0)
            + entry(b"INNER   TXT", 0x20, 6, 7))
    cluster(6, b"nested\n")
    cluster(9, b"alias\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ext4", type=Path)
    parser.add_argument("disk", type=Path)
    parser.add_argument("--adversarial", action="store_true")
    args = parser.parse_args()
    root_bytes = args.ext4.stat().st_size
    if not root_bytes or root_bytes % 4096:
        raise ValueError("Expected an aligned ext4 root image")
    root_start = 2048
    root_len = root_bytes // SECTOR
    fat_start = root_start + root_len
    bad_start = fat_start + FAT_TOTAL
    total = bad_start + (2048 if args.adversarial else 0)
    mbr = bytearray(SECTOR)
    partitions = [(0x83, root_start, root_len), (0x0C, fat_start, FAT_TOTAL)]
    if args.adversarial:
        partitions.append((0x0C, bad_start, 2048))
    for index, (kind, start, count) in enumerate(partitions):
        slot = 446 + index * 16
        mbr[slot + 4] = kind
        struct.pack_into("<II", mbr, slot + 8, start, count)
    mbr[510:] = b"\x55\xaa"
    with args.ext4.open("rb") as root, args.disk.open("xb") as disk:
        disk.truncate(total * SECTOR)
        disk.write(mbr)
        disk.seek(root_start * SECTOR)
        shutil.copyfileobj(root, disk, length=1024 * 1024)
        write_fat(disk, fat_start, args.adversarial)
    print(f"MBR ext4 start={root_start} sectors={root_len}; FAT32 start={fat_start} sectors={FAT_TOTAL}")


if __name__ == "__main__":
    main()
