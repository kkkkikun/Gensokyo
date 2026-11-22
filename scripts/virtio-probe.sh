#!/usr/bin/env bash
# The focused probe of the memory mapped VirtIO slots of the platform.
#
# The probe runs the kernel with the "virtio-probe" feature. The kernel maps
# the slots that the device tree describes, reads the four identity registers
# of every slot and reports what it found. It writes no register, it starts no
# queue and it moves no data.
#
# The disk of this script is a file of our own that the script creates in the
# log directory. It is never the disk of the competition, it is attached with
# a read only backend, and the probe does not read a sector of it at all: the
# probe only looks at the identity registers of the device.
#
# The script judges every run with the checker of the report. A run that does
# not show what it has to show makes the script fail, so that a successful
# script means a successful observation and not only a kernel that did not
# panic.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs

fixture=${VIRTIO_FIXTURE:-logs/virtio-probe-disk.img}
fixture_log=logs/virtio-probe-fixture.txt
memory=${MEMORY:-1G}

echo "== the fixture of our own =="
if [[ ! -f "$fixture" ]]; then
    # A small raw disk with a known pattern in its first sector. The sector is
    # not an ext4 super block and is never read as one.
    dd if=/dev/zero of="$fixture" bs=1M count=1 status=none
    printf 'Gensokyo virtio probe fixture, not an ext4 image\n' \
        | dd of="$fixture" bs=1 seek=0 conv=notrunc status=none
fi
{
    echo "fixture: $fixture"
    echo "size: $(stat -c %s "$fixture") bytes"
    sha256sum "$fixture"
    echo "first 64 bytes:"
    od -An -tx1 -N64 "$fixture"
} | tee "$fixture_log"

echo "== the checker of the report =="
# The checker is proved with reports that have to fail, without a machine.
bash scripts/virtio-probe-selftest.sh

echo "== the device tree of the machine =="
# The device tree is dumped with the same machine, the same memory and the
# same devices as the runs below, so that the tree belongs to the run.
#
# The dump does not boot anything: it has no kernel and no initrd, so the tree
# it writes is the layout of the devices of the machine and not the bytes that
# a booting kernel would read. It is evidence of the layout of the platform,
# and the runs below are the evidence of the behaviour.
dump_dtb() {
    local name=$1
    local dtb="logs/virtio-probe-$name.dtb"
    shift
    local status=0
    printf 'QEMU command: timeout --foreground --kill-after=2s 30s qemu-system-riscv64 -machine virt,dumpdtb=%s -display none -nic none' "$dtb" >&2
    printf ' %q' "$@" >&2
    printf '\n' >&2
    timeout --foreground --kill-after=2s 30s \
        qemu-system-riscv64 -machine "virt,dumpdtb=$dtb" -display none -nic none "$@" \
        >"logs/virtio-probe-$name-dtb.log" 2>&1 || status=$?
    if [[ "$status" != 0 || ! -f "$dtb" ]]; then
        echo "the device tree of the run '$name' could not be written (status=$status)" >&2
        cat "logs/virtio-probe-$name-dtb.log" >&2
        exit 1
    fi
    echo "the device tree of the run '$name' was written to $dtb ($(stat -c %s "$dtb") bytes)"
    echo "the tree shows the layout of the devices of the machine, not the tree of a boot"
    grep -a -o 'virtio_mmio@[0-9a-f]*' "$dtb" | sort -u | head -12 || true
}
dump_dtb with-disk -m "$memory" -smp 1 -bios default \
    -drive "file=$PWD/$fixture,if=none,format=raw,id=virtio0,readonly=on" \
    -device virtio-blk-device,drive=virtio0,bus=virtio-mmio-bus.0
dump_dtb without-disk -m "$memory" -smp 1 -bios default

echo "== the lint of the code with the probe =="
export RUSTUP_TOOLCHAIN=nightly-2025-05-20
cargo clippy --config config/cargo.toml --offline --locked \
    --target riscv64imac-unknown-none-elf --features virtio-probe -- -D warnings

echo "== the kernel with the probe =="
bash scripts/build.sh riscv64 release virtio-probe

run_probe() {
    local name=$1
    local mode=$2
    shift 2
    echo "== $name =="
    local log="logs/virtio-probe-$name.log"
    local status=0
    env "$@" timeout --foreground --kill-after=2s 30s \
        bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
    echo "run status=$status log=$log"
    grep -a -E "QEMU command:" "$log" || true
    if [[ "$status" != 0 ]]; then
        echo "the probe run did not finish normally (status=$status)" >&2
        tail -20 "$log" >&2
        exit "$status"
    fi
    python3 scripts/check-virtio-probe.py "$log" "$mode"
}

# The first run attaches the disk of our own as a read only block device. The
# device sits in the first slot of the bus, and the other slots stay empty.
run_probe with-disk with-disk DISK="$PWD/$fixture"

# The second run attaches no disk at all: every slot has to stay empty and
# the kernel has to say so instead of guessing.
run_probe without-disk without-disk DISK=

echo "VIRTIO PROBE OK"
