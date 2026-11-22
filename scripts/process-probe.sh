#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/process-probe.XXXXXXXX)
chmod 755 "$directory"
riscv64-linux-gnu-gcc -O2 -g -ffreestanding -fno-builtin -fno-stack-protector \
    -nostdlib -nostartfiles -static -no-pie -march=rv64imac -mabi=lp64 -mno-relax -msmall-data-limit=0 \
    -Wl,--no-relax,--build-id=none -T tests/user/user.ld tests/user/process.c -o "$directory/probe.elf"
riscv64-linux-gnu-objdump -d "$directory/probe.elf" >"$directory/disassembly.txt"
riscv64-linux-gnu-as -march=rv64imac -mabi=lp64 tests/user/process-loop.S -o "$directory/loop.o"
riscv64-linux-gnu-ld --no-relax --build-id=none -T tests/user/user.ld "$directory/loop.o" -o "$directory/loop.elf"
riscv64-linux-gnu-objdump -d "$directory/loop.elf" >"$directory/loop.disassembly.txt"
bash scripts/build.sh riscv64 release contest
image="$PWD/$directory/disk.img"
dd if=/dev/zero of="$image" bs=4096 count=4096 status=none
mke2fs -t ext4 -b 4096 -F "$image" 4096 >"$directory/mkfs.log" 2>&1
printf 'mkdir /musl\nmkdir /musl/basic\nwrite %s /musl/basic/process_loop\nwrite %s /musl/basic/process_probe\n' "$directory/loop.elf" "$directory/probe.elf" >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
before=$(sha256sum "$image" | cut -d' ' -f1)
sha256sum kernel-rv "$image" "$directory/probe.elf" "$directory/loop.elf" >"$directory/inputs.sha256"
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 30s bash scripts/run.sh riscv64 >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-process-probe.py "$directory/serial.log"
echo "PROCESS PROBE OK ($directory)"
