#!/usr/bin/env bash
# Run against the two existing contest kernels after make all. Only the
# newly created test images are written. No release images are required.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
work=$(mktemp -d "$PWD/logs/ramfs-path.XXXXXXXX")
chmod 755 "$work"
for arch in rv la; do
    if [[ $arch == rv ]]; then
        cc=riscv64-linux-gnu-gcc
        flags=(-march=rv64imac -mabi=lp64 -mno-relax -msmall-data-limit=0
               -Wl,--no-relax -T tests/user/user.ld)
        qemu=qemu-system-riscv64
        firmware=(-bios default)
        dev=virtio-blk-device,drive=x0,bus=virtio-mmio-bus.0
    else
        cc=loongarch64-linux-gnu-gcc
        flags=(-mabi=lp64d -mdouble-float -T tests/user/user-la64.ld)
        qemu=qemu-system-loongarch64
        firmware=()
        dev=virtio-blk-pci,drive=x0
    fi
    image=$work/$arch.img
    elf=$work/$arch.elf
    serial=$work/$arch.log
    "$cc" -O2 -ffreestanding -fno-builtin -fno-stack-protector -nostdlib \
        -nostartfiles -static -no-pie "${flags[@]}" -Wl,--build-id=none,-z,max-page-size=4096 \
        tests/user/ramfs-path.c -o "$elf"
    truncate -s 16M "$image"
    mke2fs -q -t ext4 -b 4096 -F "$image" 4096
    printf 'mkdir /musl\nmkdir /musl/basic\nwrite "%s" /musl/basic/pathcheck\n' "$elf" \
        | debugfs -w "$image" >"$work/$arch.debugfs" 2>&1
    sha256sum "kernel-$arch" "$image" "$elf" >"$work/$arch.sha256"
    timeout 40 "$qemu" -machine virt -kernel "kernel-$arch" -m 1G -smp 1 \
        -nographic -no-reboot "${firmware[@]}" \
        -drive "file=$image,if=none,format=raw,id=x0,readonly=on" -device "$dev" \
        -icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm -nic none >"$serial" 2>&1
    grep -aFq 'PATH PASS' "$serial"
    grep -aFq '/musl/basic/pathcheck: exited=0' "$serial"
    grep -aFq 'Gensokyo: boot ok' "$serial"
    sha256sum --check "$work/$arch.sha256"
done
echo "RAMFS PATH PASS ($work)"
