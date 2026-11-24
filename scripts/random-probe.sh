#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/random-probe.XXXXXXXX)
chmod 755 "$directory"
for mode in 0 1 2 3; do
 riscv64-linux-gnu-gcc -O2 -g -ffreestanding -fno-builtin -fno-stack-protector \
  -nostdlib -nostartfiles -static -no-pie -march=rv64imac -mabi=lp64 -mno-relax -msmall-data-limit=0 \
  -DMODE="$mode" -Wl,--no-relax,--build-id=none -T tests/user/user.ld tests/user/random.c -o "$directory/probe-$mode.elf"
done
bash scripts/build.sh riscv64 release contest
for mode in seeded unseeded; do
 image="$PWD/$directory/$mode.img"
 dd if=/dev/zero of="$image" bs=4096 count=4096 status=none
 mke2fs -t ext4 -b 4096 -F "$image" 4096 >"$directory/$mode-mkfs.log" 2>&1
 printf 'mkdir /musl\nmkdir /musl/basic\n' >"$directory/$mode.commands"
 if [[ "$mode" == seeded ]]; then
  printf 'write %s /musl/basic/random_probe\n' "$directory/probe-0.elf" >>"$directory/$mode.commands"
 else
  printf 'write %s /musl/basic/a_probe\nwrite %s /musl/basic/b_wait\nwrite %s /musl/basic/c_after\n' "$directory/probe-1.elf" "$directory/probe-2.elf" "$directory/probe-3.elf" >>"$directory/$mode.commands"
 fi
 debugfs -w -f "$directory/$mode.commands" "$image" >"$directory/$mode-debugfs.log" 2>&1
 before=$(sha256sum "$image" | cut -d' ' -f1)
 if [[ "$mode" == seeded ]]; then
  env DISK="$image" INITRD= timeout --foreground --kill-after=2s 30s bash scripts/run.sh riscv64 >"$directory/seeded.serial.log" 2>&1
 else
  dtb="$PWD/$directory/no-entropy.dtb"
  timeout --foreground --kill-after=2s 20s qemu-system-riscv64 -machine "virt,dumpdtb=$dtb" -m 1G -smp 1 -nographic -bios default \
   -drive "file=$image,if=none,format=raw,id=virtio0,readonly=on" -device virtio-blk-device,drive=virtio0,bus=virtio-mmio-bus.0 -nic none >"$directory/dumpdtb.log" 2>&1
  python3 scripts/probe-no-entropy-dtb.py "$dtb" >"$directory/dtb-sanitize.log"
  env DISK="$image" INITRD= QEMU_DTB="$dtb" timeout --foreground --kill-after=2s 40s bash scripts/run.sh riscv64 >"$directory/unseeded.serial.log" 2>&1
 fi
 [[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
done
sha256sum kernel-rv "$directory"/*.elf "$directory"/*.img "$directory"/*.dtb >"$directory/inputs.sha256"
python3 scripts/check-random-probe.py "$directory"
echo "RANDOM PROBE OK ($directory)"
