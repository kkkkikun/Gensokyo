#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/msync-probe.XXXXXXXX)
chmod 755 "$directory"

if [[ $# == 0 ]]; then
    set -- riscv64 loongarch64
fi
for arch in "$@"; do
    [[ "$arch" == riscv64 || "$arch" == loongarch64 ]] || exit 2
    output="$directory/$arch"
    mkdir "$output"
    if [[ "$arch" == riscv64 ]]; then
        flags=(-march=rv64imac -mabi=lp64 -mno-relax -msmall-data-limit=0 -Wl,--no-relax)
        script=tests/user/user.ld
        kernel=kernel-rv
    else
        flags=(-mabi=lp64s -msoft-float -Wl,-z,max-page-size=4096,-z,common-page-size=4096)
        script=tests/user/user-la64.ld
        kernel=kernel-la
    fi
    "${arch}-linux-gnu-gcc" -O2 -ffreestanding -fno-builtin -fno-stack-protector \
        -nostdlib -nostartfiles -static -no-pie "${flags[@]}" -Wl,--build-id=none \
        -T "$script" tests/user/msync.c -o "$output/probe.elf"
    bash scripts/build.sh "$arch" release contest
    image="$PWD/$output/disk.img"
    truncate -s 16M "$image"
    mke2fs -t ext4 -b 4096 -F "$image" >"$output/mkfs.log" 2>&1
    printf 'mkdir /musl\nmkdir /musl/basic\nwrite %s /musl/basic/msync_probe\n' \
        "$output/probe.elf" >"$output/debugfs.commands"
    debugfs -w -f "$output/debugfs.commands" "$image" >"$output/debugfs.log" 2>&1
    sha256sum "$kernel" "$output/probe.elf" "$image" >"$output/inputs.sha256"
    before=$(sha256sum "$image" | cut -d' ' -f1)
    env DISK="$image" INITRD= QEMU_SMP=1 MEMORY=1G QEMU_DISK_READONLY=1 \
        timeout --foreground --kill-after=2s 30s bash scripts/run.sh "$arch" >"$output/serial.log" 2>&1
    [[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
    python3 -B - "$output/serial.log" "$arch" <<'PY'
from pathlib import Path
import re
import sys

sys.path.insert(0, "scripts")
from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text()
arch = sys.argv[2]
assert "MSYNC FAIL" not in text and "Gensokyo: PANIC:" not in text
assert text.count("MSYNC RANGE AND SHARED DATA OK\n") == 1
assert text.count("SYSINFO ABI AND FRAME ACCOUNTING OK\n") == 1
assert "disk suite result: /musl/basic/msync_probe: exited=0" in text
assert "process family children=1 reaped=2" in text
assert "unsupported syscalls count=0 first=0 last=0" in text
assert namespace_heap_verified(text)
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 1 and accounts[0][0] == accounts[0][1] and accounts[0][2] == "0"
assert f"boot ok (arch={arch})" in text and "Gensokyo: shutdown" in text
print(f"PASS: {arch} sysinfo memory/ABI and msync shared/private/fork aliases and cleanup")
PY
done
echo "MSYNC PROBE OK ($directory)"
