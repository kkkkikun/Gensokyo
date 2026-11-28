#!/usr/bin/env bash
# Verify representative official UnixBench binaries (CPU, FP, syscall,
# context switch, pipe, spawn, fstime, hanoi) for both musl and glibc
# against unmodified pre-20250615 release disks.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} == dual ]]; then
    status=0
    bash "$0" riscv64 official-rv.img.xz || status=1
    bash "$0" loongarch64 official-la.img.xz || status=1
    make all
    exit "$status"
fi
arch=${1:?architecture required}
asset=$(realpath "${2:?official disk required}")
case "$arch" in
    riscv64)
        plan=config/boot-plan.conf; kernel=kernel-rv
        digest=2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087
        ;;
    loongarch64)
        plan=config/boot-plan-la.conf; kernel=kernel-la
        digest=3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b
        ;;
    *) echo 'Expected riscv64 or loongarch64' >&2; exit 2 ;;
esac
mkdir -p logs
evidence=$(mktemp -d "logs/unixbench-$arch.XXXXXXXX")
chmod 755 "$evidence"
runtime=$(mktemp -d)
cp -- "$plan" "$runtime/boot-plan.conf"
cleanup() {
    cp -- "$runtime/boot-plan.conf" "$plan"
    rm -f -- "$runtime/boot-plan.conf" "$runtime/disk.img"
    rmdir -- "$runtime" 2>/dev/null || true
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
image=$asset
if [[ "$asset" == *.xz ]]; then
    printf '%s  %s\n' "$digest" "$asset" | sha256sum -c - >"$evidence/compressed-check.log"
    image="$runtime/disk.img"
    xz -dc -- "$asset" >"$image"
    chmod 444 "$image"
fi
[[ $(stat -c %s "$image") == 4294967296 ]]
sha256sum "$image" | cut -d ' ' -f 1 >"$evidence/disk-before.sha256"

status=0
for flavor in musl glibc; do
    if [[ "$arch" == riscv64 ]]; then
        cat >"$plan" <<PLAN
bind /lib /glibc/lib
bind-file-optional /lib/ld-musl-riscv64-sf.so.1 /musl/lib/libc.so
bind-file-optional /lib/ld-musl-riscv64.so.1 /musl/lib/libc.so
PLAN
    else
        cat >"$plan" <<PLAN
bind-optional /lib64 /glibc/lib
bind-optional /usr /glibc
bind-optional /usr/lib64 /glibc/lib
bind-file-optional /lib64/ld-musl-loongarch-lp64d.so.1 /musl/lib/libc.so
PLAN
    fi
    cat >>"$plan" <<PLAN
group-command ub-dhry /$flavor 15 /$flavor/dhry2reg 1
group-command ub-whet /$flavor 15 /$flavor/whetstone-double 1
group-command ub-sys /$flavor 15 /$flavor/syscall 1
group-command ub-ctx /$flavor 15 /$flavor/context1 1
group-command ub-pipe /$flavor 15 /$flavor/pipe 1
group-command ub-spawn /$flavor 15 /$flavor/spawn 1
group-command ub-fstime /$flavor 20 /$flavor/fstime -w -t 2 -b 256 -m 500
group-command ub-hanoi /$flavor 15 /$flavor/hanoi 1
PLAN
    cp -- "$plan" "$evidence/$flavor.plan"
    make build ARCH="$arch" FEATURES=contest,syscall-audit-detail
    sha256sum "$kernel" >>"$evidence/kernels.sha256"
    boot=0
    env DISK="$image" INITRD= QEMU_CONTEST_DEVICES="${QEMU_CONTEST_DEVICES:-1}" QEMU_DISK_READONLY=1 MEMORY=1G QEMU_SMP=1 \
        timeout --foreground --kill-after=2s 120s bash scripts/run.sh "$arch" \
        >"$evidence/$flavor.serial.log" 2>&1 || boot=$?
    printf '%s\n' "$boot" >"$evidence/$flavor.status"
    echo "unixbench observation: $arch $flavor QEMU=$boot ($evidence)"
    grep -E 'Gensokyo: (boot command:|disk suite result:|user elf: unsupported|root namespace (released|frames released):|PANIC:|shutdown)|COUNT\|' \
        "$evidence/$flavor.serial.log" || true
    if [[ $boot != 0 ]] || ! grep -q '^Gensokyo: shutdown' "$evidence/$flavor.serial.log" ||
        [[ $(grep -c '^Gensokyo: disk suite result:' "$evidence/$flavor.serial.log") != 8 ]]; then
        status=1
    fi
    python3 -B - "$evidence/$flavor.serial.log" "$flavor" <<'PYTHON' || status=1
from pathlib import Path
import re
import sys

sys.path.insert(0, "scripts")
from resource_accounting import namespace_heap_verified

serial = Path(sys.argv[1]).read_text()
flavor = sys.argv[2]
assert "Gensokyo: PANIC:" not in serial
assert namespace_heap_verified(serial)
assert re.search(r"^Gensokyo: root namespace frames released: .*balanced=true$", serial, flags=re.M)
assert serial.count("Gensokyo: user elf: unsupported syscalls count=0 first=0 last=0") == 8
groups = re.split(r"^Gensokyo: boot command: (ub-[\w-]+)$", serial, flags=re.M)
cases = dict(zip(groups[1::2], groups[2::2]))
expected = ["ub-dhry", "ub-whet", "ub-sys", "ub-ctx", "ub-pipe", "ub-spawn", "ub-fstime", "ub-hanoi"]
assert list(cases.keys()) == expected, list(cases.keys())
for name in expected:
    body = cases[name]
    assert re.search(r"^Gensokyo: disk suite result: .*: exited=0$", body, flags=re.M), name
    m = re.search(r"COUNT\|([0-9.]+)\|", body)
    assert m and float(m[1]) > 0, f"{name}: missing positive COUNT"
print(f"PASS: {flavor} unixbench 8/8, unsupported=0, frames & heap balanced")
PYTHON
done
sha256sum "$image" | cut -d ' ' -f 1 >"$evidence/disk-after.sha256"
cmp "$evidence/disk-before.sha256" "$evidence/disk-after.sha256"
exit "$status"
