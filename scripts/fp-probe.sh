#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/fp-probe.XXXXXXXX)
chmod 755 "$directory"

riscv64-linux-gnu-gcc -ffreestanding -nostdlib -nostartfiles -static -no-pie \
    -march=rv64gc -mabi=lp64d -x assembler-with-cpp -c tests/user/fp-dirty.S -o "$directory/dirty-fault.o"
riscv64-linux-gnu-ld --no-relax --build-id=none -T tests/user/user.ld "$directory/dirty-fault.o" -o "$directory/fp_dirty_fault.elf"

riscv64-linux-gnu-gcc -ffreestanding -nostdlib -nostartfiles -static -no-pie \
    -march=rv64gc -mabi=lp64d -DMODE_TIMEOUT -x assembler-with-cpp -c tests/user/fp-dirty.S -o "$directory/dirty-loop.o"
riscv64-linux-gnu-ld --no-relax --build-id=none -T tests/user/user.ld "$directory/dirty-loop.o" -o "$directory/fp_dirty_loop.elf"

riscv64-linux-gnu-as -march=rv64gc -mabi=lp64d tests/user/fp-state.S -o "$directory/state.o"
riscv64-linux-gnu-ld --no-relax --build-id=none -T tests/user/user.ld "$directory/state.o" -o "$directory/fp_state.elf"

riscv64-linux-gnu-as -march=rv64gc -mabi=lp64d tests/user/fp-helpers.S -o "$directory/helpers.o"
riscv64-linux-gnu-gcc -O2 -g -ffreestanding -fno-builtin -fno-stack-protector \
    -nostdlib -nostartfiles -static -no-pie -march=rv64gc -mabi=lp64d -mno-relax -msmall-data-limit=0 \
    -c tests/user/fp-fork.c -o "$directory/fork.o"
riscv64-linux-gnu-ld --no-relax --build-id=none -T tests/user/user.ld "$directory/fork.o" "$directory/helpers.o" -o "$directory/fp_fork.elf"

riscv64-linux-gnu-as -march=rv64gc -mabi=lp64d tests/user/fp-clean-after.S -o "$directory/clean-after.o"
riscv64-linux-gnu-ld --no-relax --build-id=none -T tests/user/user.ld "$directory/clean-after.o" -o "$directory/fp_clean_after.elf"

riscv64-linux-gnu-readelf -h "$directory/fp_fork.elf" >"$directory/fp_fork.readelf.txt"
riscv64-linux-gnu-objdump -d -M no-aliases "$directory/fp_fork.elf" >"$directory/fp_fork.disassembly.txt"
riscv64-linux-gnu-objdump -d -M no-aliases "$directory/fp_state.elf" >"$directory/fp_state.disassembly.txt"

bash scripts/build.sh riscv64 release "${FP_FEATURES:-contest}"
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
sha256sum kernel-rv "$image" \
    "$directory/fp_dirty_fault.elf" "$directory/fp_dirty_loop.elf" \
    "$directory/fp_state.elf" "$directory/fp_fork.elf" "$directory/fp_clean_after.elf" \
    >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 30s bash scripts/run.sh riscv64 >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-fp-probe.py "$directory/serial.log" "$directory/fp_fork.readelf.txt" "$directory/fp_fork.disassembly.txt"
echo "FP PROBE OK ($directory)"
