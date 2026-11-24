#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/pipe-probe.XXXXXXXX)
chmod 755 "$directory"
for mode in normal deadlock; do
    extra=(); [[ "$mode" != deadlock ]] || extra=(-DDEADLOCK)
    riscv64-linux-gnu-gcc -O2 -g "${extra[@]}" -ffreestanding -fno-builtin -fno-stack-protector \
        -nostdlib -nostartfiles -static -no-pie -march=rv64imac -mabi=lp64 -mno-relax -msmall-data-limit=0 \
        -Wl,--no-relax,--build-id=none -T tests/user/user.ld tests/user/pipe.c -o "$directory/$mode.elf"
done
bash scripts/build.sh riscv64 release contest
image="$PWD/$directory/disk.img"
dd if=/dev/zero of="$image" bs=4096 count=4096 status=none
mke2fs -t ext4 -b 4096 -F "$image" 4096 >"$directory/mkfs.log" 2>&1
printf 'mkdir /musl\nmkdir /musl/basic\nwrite %s /musl/basic/pipe_normal\nwrite %s /musl/basic/pipe_deadlock\n' "$directory/normal.elf" "$directory/deadlock.elf" >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
sha256sum kernel-rv "$image" "$directory/normal.elf" "$directory/deadlock.elf" >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 30s bash scripts/run.sh riscv64 >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-pipe-probe.py "$directory/serial.log"
echo "PIPE USER PROBE OK ($directory)"
