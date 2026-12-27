#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/exec-stack.XXXXXXXX)
chmod 755 "$directory"

for arch in riscv64 loongarch64; do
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
        -nostdlib -nostartfiles -static -no-pie "${flags[@]}" \
        -Wl,--build-id=none -T "$script" tests/user/exec-stack.c -o "$output/stack.elf"
    bash scripts/build.sh "$arch" release contest
    image="$PWD/$output/disk.img"
    truncate -s 16M "$image"
    mke2fs -t ext4 -b 4096 -F "$image" >"$output/mkfs.log" 2>&1
    printf 'mkdir /musl\nmkdir /musl/basic\nwrite %s/stack.elf /musl/basic/exec_stack\n' "$output" >"$output/debugfs.commands"
    debugfs -w -f "$output/debugfs.commands" "$image" >"$output/debugfs.log" 2>&1
    sha256sum "$kernel" "$output/"*.elf "$image" >"$output/inputs.sha256"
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
assert "STACK FAIL" not in text and "Gensokyo: PANIC:" not in text
assert namespace_heap_verified(text)
assert "HEAP ZERO OK" in text
assert "STACK FORK OK" in text and "STACK EXEC OK" in text
assert "disk suite result: /musl/basic/exec_stack: exited=0" in text
assert f"boot ok (arch={arch})" in text and "Gensokyo: shutdown" in text
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+)", text)
assert len(accounts) == 1 and accounts[0][0] == accounts[0][1] and accounts[0][2] == "0"
print(f"PASS ({arch}): heap zeroing, initial stack, fork isolation and multi-page exec arguments")
PY
done
echo "DUAL STACK PROBE OK ($directory)"
