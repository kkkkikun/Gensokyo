#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
arch=${1:-riscv64}
case "$arch" in
    riscv64)
        flags=(-march=rv64imac -mabi=lp64 -mno-relax -msmall-data-limit=0 -Wl,--no-relax)
        linker_script=tests/user/user.ld
        kernel=kernel-rv
        ;;
    loongarch64)
        flags=(-mabi=lp64s -msoft-float -Wl,-z,max-page-size=4096,-z,common-page-size=4096)
        linker_script=tests/user/user-la64.ld
        kernel=kernel-la
        ;;
    *) echo "Unsupported architecture: $arch" >&2; exit 2 ;;
esac
mkdir -p logs
directory=$(mktemp -d logs/pipe-probe.XXXXXXXX)
chmod 755 "$directory"
for mode in normal deadlock; do
    extra=(); [[ "$mode" != deadlock ]] || extra=(-DDEADLOCK)
    "${arch}-linux-gnu-gcc" -O2 -g "${extra[@]}" -ffreestanding -fno-builtin -fno-stack-protector \
        -nostdlib -nostartfiles -static -no-pie "${flags[@]}" \
        -Wl,--build-id=none -T "$linker_script" tests/user/pipe.c -o "$directory/$mode.elf"
done
bash scripts/build.sh "$arch" release contest
image="$PWD/$directory/disk.img"
dd if=/dev/zero of="$image" bs=4096 count=4096 status=none
mke2fs -t ext4 -b 4096 -F "$image" 4096 >"$directory/mkfs.log" 2>&1
printf 'mkdir /musl\nmkdir /musl/basic\nwrite %s /musl/basic/pipe_normal\nwrite %s /musl/basic/pipe_deadlock\n' "$directory/normal.elf" "$directory/deadlock.elf" >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
sha256sum "$kernel" "$image" "$directory/normal.elf" "$directory/deadlock.elf" >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
env DISK="$image" INITRD= QEMU_SMP=1 MEMORY=1G QEMU_DISK_READONLY=1 timeout --foreground --kill-after=2s 30s bash scripts/run.sh "$arch" >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-pipe-probe.py "$directory/serial.log"
echo "PIPE USER PROBE OK ($directory)"
