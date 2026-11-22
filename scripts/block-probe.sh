#!/usr/bin/env bash
# The focused probe of the block device of the platform.
#
# The probe runs the kernel with the "block-probe" feature. The kernel finds
# the block device behind a slot of the platform, takes it over and reads a
# few sectors of it. It prints the bytes that it read.
#
# Two of the runs use a kernel with an injection, and each of them has its own
# kernel and its own log:
#
#   * the budget run takes a lease of the arena of the memory of the devices,
#     so that its pages or its records run out, and it checks that the driver
#     refuses the request before it builds it and that the arena is usable
#     again after the lease is given back;
#   * the timeout run submits a real request, but the driver does not trust
#     the completion that the device reports, so it takes the path of a
#     request that it did not confirm and keeps the device and the request.
#
# The disk of this script is a file of our own that the script creates in the
# log directory. Every sector of it holds a pattern of its own, so that the
# bytes that the kernel read can be compared with the bytes of the file. It is
# never the disk of the competition, and it is attached with a read only
# backend: the probe never writes a sector.
#
# The script judges every run with the checker of the report. A run that does
# not show what it has to show makes the script fail, so that a successful
# script means that the sectors were really read.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs

fixture=${BLOCK_FIXTURE:-logs/block-probe-disk.img}
fixture_log=logs/block-probe-fixture.txt
memory=${MEMORY:-1G}

echo "== the fixture of our own =="
# The fixture is a raw file of sixty four sectors. Every sector holds a
# pattern of its own: the byte at the place j of the sector i is
# (i * 7 + j * 31) mod 255 plus one, so every byte is different from zero and
# every sector differs from the others.
if [[ ! -f "$fixture" ]]; then
    python3 - "$fixture" <<'PYTHON'
import sys

path = sys.argv[1]
sectors = 64
size = 512
with open(path, "wb") as image:
    for index in range(sectors):
        image.write(bytes(((index * 7 + offset * 31) % 255) + 1 for offset in range(size)))
PYTHON
fi
{
    echo "fixture: $fixture"
    echo "size: $(stat -c %s "$fixture") bytes"
    sha256sum "$fixture"
    echo "first 16 bytes of the first sector:"
    od -An -tx1 -N16 "$fixture"
} | tee "$fixture_log"

export RUSTUP_TOOLCHAIN=nightly-2025-05-20

lint() {
    local features=$1
    echo "== the lint of the code with the features '$features' =="
    cargo clippy --config config/cargo.toml --offline --locked \
        --target riscv64imac-unknown-none-elf --features "$features" -- -D warnings
}

build_kernel() {
    local features=$1
    echo "== the kernel with the features '$features' =="
    bash scripts/build.sh riscv64 release "$features"
}

run_probe() {
    local name=$1
    local mode=$2
    shift 2
    echo "== $name =="
    local log="logs/block-probe-$name.log"
    local status=0
    env "$@" timeout --foreground --kill-after=2s 30s \
        bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
    echo "run status=$status log=$log"
    grep -a -E "QEMU command:" "$log" || true
    if [[ "$status" != 0 ]]; then
        echo "the probe run did not finish normally (status=$status)" >&2
        tail -30 "$log" >&2
        exit "$status"
    fi
    python3 scripts/check-block-probe.py "$log" "$mode" "$fixture"
}

# The plain probe: the kernel reads the sectors of the disk of our own.
lint block-probe
build_kernel block-probe

# The first run attaches the disk of our own as a read only block device. The
# device sits in the first slot of the bus, and the other slots stay empty.
run_probe with-disk with-disk DISK="$PWD/$fixture"

# The second run attaches no disk at all: every slot has to stay empty and
# the kernel has to say so instead of guessing.
run_probe without-disk without-disk DISK=

# The budget of the arena: the driver has to refuse a request that does not
# fit, and the arena has to be usable again afterwards.
lint block-budget
build_kernel block-budget
run_probe budget budget DISK="$PWD/$fixture"

# The request that the driver did not confirm: the driver keeps the device,
# the queue and the request, and it refuses every further request.
lint block-timeout
build_kernel block-timeout
run_probe timeout timeout DISK="$PWD/$fixture"

echo "== the default kernel of both architectures =="
make all

echo "BLOCK PROBE OK"
