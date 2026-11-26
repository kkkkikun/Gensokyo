#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/positioned-vector-probe.XXXXXXXX)
chmod 755 "$directory"

for arch in riscv64 loongarch64; do
    output="$directory/$arch"
    mkdir "$output"
    if [[ "$arch" == riscv64 ]]; then
        flags=(-march=rv64imac -mabi=lp64 -mno-relax -msmall-data-limit=0 -Wl,--no-relax)
        linker_script=tests/user/user.ld
        kernel=kernel-rv
    else
        flags=(-mabi=lp64s -msoft-float -Wl,-z,max-page-size=4096,-z,common-page-size=4096)
        linker_script=tests/user/user-la64.ld
        kernel=kernel-la
    fi
    "${arch}-linux-gnu-gcc" -O2 -g -ffreestanding -fno-builtin -fno-stack-protector \
        -nostdlib -nostartfiles -static -no-pie "${flags[@]}" -Wl,--build-id=none \
        -T "$linker_script" tests/user/positioned-vector.c -o "$output/probe.elf"
    bash scripts/build.sh "$arch" release contest
    image="$PWD/$output/disk.img"
    truncate -s 16M "$image"
    mke2fs -t ext4 -b 4096 -F "$image" >"$output/mkfs.log" 2>&1
    printf abcdef >"$output/sample.bin"
    printf 'mkdir /musl\nmkdir /musl/basic\nwrite %s /sample.bin\nwrite %s /musl/basic/positioned-vector_probe\n' \
        "$output/sample.bin" "$output/probe.elf" >"$output/debugfs.commands"
    debugfs -w -f "$output/debugfs.commands" "$image" >"$output/debugfs.log" 2>&1
    sha256sum "$kernel" "$image" "$output/probe.elf" >"$output/inputs.sha256"
    before=$(sha256sum "$image" | cut -d' ' -f1)
    env DISK="$image" INITRD= QEMU_SMP=1 MEMORY=1G QEMU_DISK_READONLY=1 \
        timeout --foreground --kill-after=2s 30s bash scripts/run.sh "$arch" >"$output/serial.log" 2>&1
    [[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
    python3 -B scripts/check-positioned-vector-probe.py "$output/serial.log" "$arch"
done
echo "POSITIONED VECTOR USER PROBE OK ($directory)"
