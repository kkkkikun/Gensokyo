#!/usr/bin/env bash
# A single real user ELF yields twice, including SP=0, and prints captured
# integer state. This directed probe is not an official-case score.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/resume-probe.XXXXXXXX)
chmod 755 "$directory"
riscv64-linux-gnu-as -march=rv64imac -mabi=lp64 tests/user/resume.S -o "$directory/probe.o"
riscv64-linux-gnu-ld --no-relax --build-id=none -T tests/user/user.ld "$directory/probe.o" -o "$directory/probe.elf"
riscv64-linux-gnu-nm -n "$directory/probe.elf" >"$directory/symbols.txt"
riscv64-linux-gnu-objdump -d "$directory/probe.elf" >"$directory/disassembly.txt"
riscv64-linux-gnu-as -march=rv64imac -mabi=lp64 tests/user/yield-loop.S -o "$directory/yield-loop.o"
riscv64-linux-gnu-ld --no-relax --build-id=none -T tests/user/user.ld "$directory/yield-loop.o" -o "$directory/yield-loop.elf"
bash scripts/build.sh riscv64 release contest
image="$PWD/$directory/disk.img"
dd if=/dev/zero of="$image" bs=4096 count=4096 status=none
mke2fs -t ext4 -b 4096 -F "$image" 4096 >"$directory/mkfs.log" 2>&1
{
    echo 'mkdir /musl'
    echo 'mkdir /musl/basic'
    echo "write $directory/yield-loop.elf /musl/basic/yield_loop"
    echo "write $directory/probe.elf /musl/basic/resume_probe"
} >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
sha256sum kernel-rv "$image" "$directory/probe.elf" "$directory/yield-loop.elf" >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 20s bash scripts/run.sh riscv64 >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-resume-probe.py "$directory/serial.log" "$directory/symbols.txt"
echo "RESUME PROBE OK ($directory)"
