#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/metadata-probe.XXXXXXXX)
chmod 755 "$directory"
riscv64-linux-gnu-gcc -O2 -g -ffreestanding -fno-builtin -fno-stack-protector \
    -nostdlib -nostartfiles -static -no-pie -march=rv64imac -mabi=lp64 -mno-relax -msmall-data-limit=0 \
    -Wl,--no-relax,--build-id=none -T tests/user/user.ld tests/user/metadata.c -o "$directory/probe.elf"
riscv64-linux-gnu-objdump -d "$directory/probe.elf" >"$directory/disassembly.txt"
bash scripts/build.sh riscv64 release contest
image="$PWD/$directory/disk.img"
dd if=/dev/zero of="$image" bs=4096 count=4096 status=none
mke2fs -t ext4 -b 4096 -F "$image" 4096 >"$directory/mkfs.log" 2>&1
python3 - "$directory/metadata.bin" <<'PY'
from pathlib import Path
import sys
Path(sys.argv[1]).write_bytes(b'Q'*4096+b'\0'*4096+b'z'*4096)
PY
{
    echo 'mkdir /musl'; echo 'mkdir /musl/basic'; echo 'mkdir /listing'
    echo "write $directory/metadata.bin /metadata.bin"
    echo 'ln /metadata.bin /metadata-two'
    echo 'ln /metadata.bin /metadata-three'
    echo "write $directory/metadata.bin /listing/alpha"
    echo 'mkdir /listing/subdir'
    echo "write $directory/probe.elf /musl/basic/metadata_probe"
    echo 'set_inode_field /metadata.bin mode 0100640'
    echo 'set_inode_field /metadata.bin uid 65537'
    echo 'set_inode_field /metadata.bin gid 131074'
    echo 'set_inode_field /metadata.bin links_count 3'
    echo 'set_inode_field /metadata.bin extra_isize 32'
    echo 'set_inode_field /metadata.bin atime @2147483649'
    echo 'set_inode_field /metadata.bin atime_extra 1777777777'
    # debugfs accepts positive @seconds only. Store the low all-one word,
    # then clear its extra epoch to represent signed -1 in the ext4 format.
    echo 'set_inode_field /metadata.bin mtime @4294967295'
    echo 'set_inode_field /metadata.bin mtime_extra 0'
    echo 'set_inode_field /metadata.bin ctime @2147483647'
    echo 'set_inode_field /metadata.bin ctime_extra 3999999996'
} >"$directory/debugfs.commands"
env TZ=UTC debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
env TZ=UTC debugfs -R 'stat /metadata.bin' "$image" >"$directory/stat.log" 2>&1
python3 - "$directory/debugfs.log" "$directory/stat.log" <<'PY'
from pathlib import Path
import re
import sys
commands, stat = (Path(p).read_text() for p in sys.argv[1:])
assert "Couldn't parse" not in commands, commands
for key, words in {'atime':'80000001:69f6bc71', 'mtime':'ffffffff:00000000', 'ctime':'7fffffff:ee6b27fc'}.items():
    assert re.search(key+r':\s+0x'+words, stat), stat
assert re.search(r'Links:\s+3\s+Blockcount:\s+16', stat), stat
PY
debugfs -R 'ls -l /listing' "$image" >"$directory/listing.log" 2>&1
sha256sum kernel-rv "$image" "$directory/probe.elf" "$directory/metadata.bin" >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 30s bash scripts/run.sh riscv64 >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-metadata-probe.py "$directory/serial.log" "$directory/stat.log"
echo "METADATA PROBE OK ($directory)"
