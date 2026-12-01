#!/usr/bin/env python3
"""Create a deterministic standalone FAT32 auxiliary disk image offline.

Layout follows Microsoft's FAT32 specification (fatgen103) and matches the
validation rules of kernel/src/fs/fat32.rs (>= 65525 data clusters).
Uses truncate() so the raw image stays sparse on Linux/ext4 (~16 KiB used).
"""

import argparse
from pathlib import Path
import struct

SECTOR = 512
# 67584 sectors = 33 MiB; with reserved=32 and 2 * 520 FAT sectors, data
# area holds 66512 clusters (>= 65525 minimum for FAT32, <= 520 * 128 - 2).
FAT_TOTAL = 67584
RESERVED = 32
FAT_SECTORS = 520
DATA = RESERVED + 2 * FAT_SECTORS


def write_at(stream, offset: int, data: bytes) -> None:
    stream.seek(offset)
    stream.write(data)


def build_fat32(output: Path) -> None:
    tmp = output.with_suffix(output.suffix + ".tmp")
    with tmp.open("wb") as stream:
        stream.truncate(FAT_TOTAL * SECTOR)

        def put(lba: int, data: bytes) -> None:
            write_at(stream, lba * SECTOR, data)

        boot = bytearray(SECTOR)
        boot[:11] = b"\xeb\x58\x90GNSKAUX "
        struct.pack_into("<HBHB", boot, 11, SECTOR, 1, RESERVED, 2)
        boot[21] = 0xF8
        struct.pack_into(
            "<HHIIIHHIHH",
            boot,
            24,
            63,
            255,
            0,
            FAT_TOTAL,
            FAT_SECTORS,
            0,
            0,
            2,
            1,
            6,
        )
        boot[64:67] = b"\x80\x00\x29"
        struct.pack_into("<I", boot, 67, 0x474E5341)
        boot[71:90] = b"GNSKAUX    FAT32   "
        boot[510:] = b"\x55\xaa"
        put(0, boot)
        put(6, boot)

        info = bytearray(SECTOR)
        struct.pack_into("<I", info, 0, 0x41615252)
        struct.pack_into(
            "<III",
            info,
            484,
            0x61417272,
            FAT_TOTAL - DATA - 1,
            3,
        )
        struct.pack_into("<I", info, 508, 0xAA550000)
        put(1, info)
        put(7, info)

        table = bytearray(SECTOR)
        struct.pack_into("<III", table, 0, 0x0FFFFFF8, 0x0FFFFFFF, 0x0FFFFFFF)
        put(RESERVED, table)
        put(RESERVED + FAT_SECTORS, table)

        # Root directory (cluster 2): volume label entry only.
        root = bytearray(32)
        root[:11] = b"GNSKAUX    "
        root[11] = 0x08
        put(DATA, root)

    tmp.replace(output)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="Destination raw FAT32 image path")
    args = parser.parse_args()
    build_fat32(args.output)


if __name__ == "__main__":
    main()
