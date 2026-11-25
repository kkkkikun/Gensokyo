#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/vfat-mount.XXXXXXXX)
chmod 755 "$directory"
loongarch64-linux-gnu-gcc -O2 -g -ffreestanding -fno-builtin -fno-stack-protector \
    -nostdlib -nostartfiles -static -no-pie -mabi=lp64s -msoft-float \
    -Wl,--build-id=none,-z,max-page-size=4096,-z,common-page-size=4096 \
    -T tests/user/user-la64.ld tests/user/vfat-mount.c -o "$directory/probe.elf"
root="$directory/ext4.img"
disk="$PWD/$directory/disk.img"
truncate -s 16M "$root"
mke2fs -t ext4 -b 4096 -F "$root" >"$directory/mkfs.log" 2>&1
printf 'lower\n' >"$directory/lower.txt"
printf 'mkdir /musl\nmkdir /musl/basic\nmkdir /mnt\nmkdir /mnt2\nwrite %s /mnt/lower.txt\nwrite %s /mnt2/lower.txt\nwrite %s /musl/basic/mount_probe\n' \
    "$directory/lower.txt" "$directory/lower.txt" "$directory/probe.elf" >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$root" >"$directory/debugfs.log" 2>&1
python3 scripts/make-vfat-fixture.py "$root" "$disk" --adversarial >"$directory/partitions.log"
bash scripts/build.sh loongarch64 release contest
sha256sum kernel-la "$root" "$disk" "$directory/probe.elf" >"$directory/inputs.sha256"
before=$(sha256sum "$disk" | cut -d' ' -f1)
env DISK="$disk" INITRD= QEMU_SMP=1 MEMORY=1G QEMU_DISK_READONLY=1 \
    timeout --foreground --kill-after=2s 30s bash scripts/run.sh loongarch64 >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$disk" | cut -d' ' -f1)" == "$before" ]]
python3 -B - "$directory/serial.log" <<'PY'
from pathlib import Path
import re
import sys

sys.path.insert(0, "scripts")
from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text()
assert "VFAT FAIL" not in text
assert text.count("VFAT PARTITION READ AND UNMOUNT OK\n") == 1
assert "disk suite result: /musl/basic/mount_probe: exited=0" in text
assert "unsupported syscalls count=0 first=0 last=0" in text
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 1 and all(a == b and live == "0" for a, b, live, _, _ in accounts)
assert namespace_heap_verified(text)
assert "Gensokyo: PANIC:" not in text and "Gensokyo: shutdown" in text
print("PASS: MBR FAT32 mount, file data, namespace rollback, busy and remount")
PY
echo "VFAT MOUNT PROBE OK ($directory)"
