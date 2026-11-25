#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/la-fcc-probe.XXXXXXXX)
chmod 755 "$directory"
for mode in 0 1 2 3; do
    loongarch64-linux-gnu-gcc -O2 -g -ffreestanding -fno-builtin -fno-stack-protector -nostdlib -nostartfiles -static -no-pie -mabi=lp64d -mdouble-float -DMODE="$mode" -Wl,--build-id=none,-z,max-page-size=4096,-z,common-page-size=4096 -T tests/user/user-la64.ld tests/user/la64-fcc.c -o "$directory/fcc-$mode.elf"
done
loongarch64-linux-gnu-objdump -d "$directory/fcc-0.elf" >"$directory/disassembly.txt"
bash scripts/build.sh loongarch64 release contest
image="$PWD/$directory/disk.img"
dd if=/dev/zero of="$image" bs=4096 count=4096 status=none
mke2fs -t ext4 -b 4096 -F "$image" 4096 >"$directory/mkfs.log" 2>&1
printf 'mkdir /musl\nmkdir /musl/basic\nwrite %s /musl/basic/01_fcc_fork\nwrite %s /musl/basic/02_fcc_fault\nwrite %s /musl/basic/03_fcc_fresh\nwrite %s /musl/basic/04_fcc_spin\nwrite %s /musl/basic/05_fcc_fresh\n' "$directory/fcc-0.elf" "$directory/fcc-1.elf" "$directory/fcc-3.elf" "$directory/fcc-2.elf" "$directory/fcc-3.elf" >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
sha256sum kernel-la "$image" "$directory"/*.elf >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 30s bash scripts/run.sh loongarch64 >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-la-fcc-probe.py "$directory/serial.log"
echo "LA64 FCC PROBE OK ($directory)"
