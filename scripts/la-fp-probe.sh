#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/la-fp-probe.XXXXXXXX)
chmod 755 "$directory"

loongarch64-linux-gnu-gcc -ffreestanding -nostdlib -nostartfiles -static -no-pie \
    -mabi=lp64d -mdouble-float -x assembler-with-cpp -c tests/user/la64-fp-dirty.S \
    -o "$directory/dirty-fault.o"
loongarch64-linux-gnu-ld --build-id=none -z max-page-size=4096 -z common-page-size=4096 \
    -T tests/user/user-la64.ld "$directory/dirty-fault.o" -o "$directory/fp_dirty_fault.elf"

loongarch64-linux-gnu-gcc -ffreestanding -nostdlib -nostartfiles -static -no-pie \
    -mabi=lp64d -mdouble-float -DMODE_TIMEOUT -x assembler-with-cpp -c tests/user/la64-fp-dirty.S \
    -o "$directory/dirty-loop.o"
loongarch64-linux-gnu-ld --build-id=none -z max-page-size=4096 -z common-page-size=4096 \
    -T tests/user/user-la64.ld "$directory/dirty-loop.o" -o "$directory/fp_dirty_loop.elf"

loongarch64-linux-gnu-as -mabi=lp64d tests/user/la64-fp-state.S -o "$directory/state.o"
loongarch64-linux-gnu-ld --build-id=none -z max-page-size=4096 -z common-page-size=4096 \
    -T tests/user/user-la64.ld "$directory/state.o" -o "$directory/fp_state.elf"

loongarch64-linux-gnu-as -mabi=lp64d tests/user/la64-fp-helpers.S -o "$directory/helpers.o"
loongarch64-linux-gnu-gcc -O2 -g -ffreestanding -fno-builtin -fno-stack-protector \
    -nostdlib -nostartfiles -static -no-pie -mabi=lp64d -mdouble-float \
    -c tests/user/la64-fp-fork.c -o "$directory/fork.o"
loongarch64-linux-gnu-ld --build-id=none -z max-page-size=4096 -z common-page-size=4096 \
    -T tests/user/user-la64.ld "$directory/fork.o" "$directory/helpers.o" -o "$directory/fp_fork.elf"

loongarch64-linux-gnu-as -mabi=lp64d tests/user/la64-fp-clean-after.S -o "$directory/clean-after.o"
loongarch64-linux-gnu-ld --build-id=none -z max-page-size=4096 -z common-page-size=4096 \
    -T tests/user/user-la64.ld "$directory/clean-after.o" -o "$directory/fp_clean_after.elf"

loongarch64-linux-gnu-readelf -h "$directory/fp_fork.elf" >"$directory/fp_fork.readelf.txt"
loongarch64-linux-gnu-objdump -d -M no-aliases "$directory/fp_fork.elf" >"$directory/fp_fork.disassembly.txt"
loongarch64-linux-gnu-objdump -d -M no-aliases "$directory/fp_state.elf" >"$directory/fp_state.disassembly.txt"

bash scripts/build.sh loongarch64 release "${FP_FEATURES:-contest}"
image="$PWD/$directory/disk.img"
dd if=/dev/zero of="$image" bs=4096 count=4096 status=none
mke2fs -t ext4 -b 4096 -F "$image" 4096 >"$directory/mkfs.log" 2>&1
{
    echo 'mkdir /musl'
    echo 'mkdir /musl/basic'
    echo "write $directory/fp_dirty_fault.elf /musl/basic/01_fp_dirty_fault"
    echo "write $directory/fp_dirty_loop.elf /musl/basic/02_fp_dirty_loop"
    echo "write $directory/fp_state.elf /musl/basic/03_fp_state"
    echo "write $directory/fp_fork.elf /musl/basic/04_fp_fork"
    echo "write $directory/fp_clean_after.elf /musl/basic/05_fp_clean_after"
} >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
sha256sum kernel-la "$image" \
    "$directory/fp_dirty_fault.elf" "$directory/fp_dirty_loop.elf" \
    "$directory/fp_state.elf" "$directory/fp_fork.elf" "$directory/fp_clean_after.elf" \
    >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 30s bash scripts/run.sh loongarch64 >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-la-fp-probe.py "$directory/serial.log" "$directory/fp_fork.readelf.txt" "$directory/fp_fork.disassembly.txt"
echo "LA64 FP PROBE OK ($directory)"
