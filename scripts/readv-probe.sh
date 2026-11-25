#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/readv-probe.XXXXXXXX)
chmod 755 "$directory"
for mode in normal deadlock; do
    extra=(); [[ "$mode" != deadlock ]] || extra=(-DDEADLOCK)
    riscv64-linux-gnu-gcc -O2 -g "${extra[@]}" -ffreestanding -fno-builtin -fno-stack-protector \
        -nostdlib -nostartfiles -static -no-pie -march=rv64imac -mabi=lp64 -mno-relax -msmall-data-limit=0 \
        -Wl,--no-relax,--build-id=none -T tests/user/user.ld tests/user/readv.c -o "$directory/$mode.elf"
done
bash scripts/build.sh riscv64 release contest
image="$PWD/$directory/disk.img"
dd if=/dev/zero of="$image" bs=4096 count=4096 status=none
mke2fs -t ext4 -b 4096 -F "$image" 4096 >"$directory/mkfs.log" 2>&1
printf abcdef >"$directory/sample.bin"
printf 'mkdir /musl\nmkdir /musl/basic\nwrite %s /sample.bin\nwrite %s /musl/basic/readv_normal\nwrite %s /musl/basic/readv_deadlock\n' \
    "$directory/sample.bin" "$directory/normal.elf" "$directory/deadlock.elf" >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
sha256sum kernel-rv "$image" "$directory/normal.elf" "$directory/deadlock.elf" >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 30s bash scripts/run.sh riscv64 >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-readv-probe.py "$directory/serial.log"
echo "READV USER PROBE OK ($directory)"
