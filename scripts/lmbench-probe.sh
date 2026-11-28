#!/usr/bin/env bash
# Observe official lmbench_testcode.sh for both libc variants
# against unmodified pre-20250615 release disks. Focused mode runs file read
# and context-switch subtests in independently budgeted process families.
# Context mode gives automatic calibration its own budget and checks each row.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} == dual ]]; then
    status=0
    bash "$0" riscv64 official-rv.img.xz "${2:-suite}" || status=1
    bash "$0" loongarch64 official-la.img.xz "${2:-suite}" || status=1
    make all
    exit "$status"
fi
arch=${1:?architecture required}
asset=$(realpath "${2:?official disk required}")
mode=${3:-suite}
case "$mode" in
    suite) results=1; budget=300 ;;
    focused) results=5; budget=210 ;;
    context) results=1; budget=270; context_sizes=(2 4 8 16 24 32 64 96) ;;
    *) echo 'Expected suite, focused, or context' >&2; exit 2 ;;
esac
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
evidence=$(mktemp -d "logs/lmbench-$arch.XXXXXXXX")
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
    if [[ "$mode" == focused ]]; then
        cat >>"$plan" <<PLAN
group-command lmbench-seed /$flavor 15 /$flavor/lmbench_all lmdd label=fixture-write of=/tmp/lmbench-read-data move=1m fsync=1 print=3
group-command lmbench-io-only /$flavor 40 /$flavor/lmbench_all bw_file_rd -P 1 -N 3 512k io_only /tmp/lmbench-read-data
group-command lmbench-open-close /$flavor 40 /$flavor/lmbench_all bw_file_rd -P 1 -N 3 512k open2close /tmp/lmbench-read-data
group-command lmbench-ctx-pair /$flavor 20 /$flavor/lmbench_all lat_ctx -P 1 -N 1 -s 32 2
group-command lmbench-ctx-original /$flavor 60 /$flavor/lmbench_all lat_ctx -P 1 -s 32 2 4 8 16 24 32 64 96
PLAN
    elif [[ "$mode" == context ]]; then
        cat >>"$plan" <<PLAN
group-command lmbench-context /$flavor 240 /$flavor/lmbench_all lat_ctx -P 1 -N 1 -s 32 ${context_sizes[*]}
PLAN
    else
        cat >>"$plan" <<PLAN
group-command lmbench-$flavor /$flavor 240 /$flavor/busybox sh /$flavor/lmbench_testcode.sh
bind-group lmbench-$flavor /bin /$flavor
bind-group-file lmbench-$flavor /bin/sh /$flavor/busybox
bind-group-file lmbench-$flavor /bin/cp /$flavor/busybox
PLAN
    fi
    cp -- "$plan" "$evidence/$flavor.plan"
    make build ARCH="$arch" FEATURES=contest,syscall-audit-detail
    sha256sum "$kernel" >>"$evidence/kernels.sha256"
    boot=0
    env DISK="$image" INITRD= QEMU_CONTEST_DEVICES="${QEMU_CONTEST_DEVICES:-1}" QEMU_DISK_READONLY=1 MEMORY=1G QEMU_SMP=1 \
        timeout --foreground --kill-after=2s "${budget}s" bash scripts/run.sh "$arch" \
        >"$evidence/$flavor.serial.log" 2>&1 || boot=$?
    printf '%s\n' "$boot" >"$evidence/$flavor.status"
    echo "lmbench observation: $arch $flavor QEMU=$boot ($evidence)"
    grep -E 'Gensokyo: (boot command:|disk suite result:|disk suite accounting:|user elf: (unsupported|context resumptions)|root namespace (released|frames released):|PANIC:|shutdown)|^#### OS COMP|^fixture-write|^0\.524288 |microseconds|MB/sec|Select|Signal|Pipe|Process|Mmap|size=|File /var/tmp|Pagefaults' \
        "$evidence/$flavor.serial.log" || true
    if [[ $boot != 0 ]] || ! grep -q '^Gensokyo: shutdown' "$evidence/$flavor.serial.log" ||
        [[ $(grep -c '^Gensokyo: disk suite result:' "$evidence/$flavor.serial.log") != "$results" ]]; then
        status=1
    fi
    if [[ "$mode" == focused ]]; then
        python3 -B - "$evidence/$flavor.serial.log" <<'PYTHON' || status=1
from pathlib import Path
import re
import sys

sys.path.insert(0, "scripts")
from resource_accounting import namespace_heap_verified

serial = Path(sys.argv[1]).read_text()
groups = re.split(r"^Gensokyo: boot command: (lmbench-[\w-]+)$", serial, flags=re.M)
cases = dict(zip(groups[1::2], groups[2::2]))
assert len(cases) == 5 and namespace_heap_verified(serial)
assert re.search(r"fixture-write\s*:?\s*[1-9][0-9]* KB/sec", cases["lmbench-seed"])
for group in ("lmbench-io-only", "lmbench-open-close"):
    row = re.search(r"^0\.524288 ([0-9.]+)$", cases[group], flags=re.M)
    assert row and float(row[1]) > 0, group
for group in ("lmbench-seed", "lmbench-io-only", "lmbench-open-close"):
    assert "disk suite result:" in cases[group] and ": exited=0" in cases[group], group
PYTHON
    elif [[ "$mode" == context ]]; then
        python3 -B - "$evidence/$flavor.serial.log" "${context_sizes[@]}" <<'PYTHON' || status=1
from pathlib import Path
import re
import sys

sys.path.insert(0, "scripts")
from resource_accounting import namespace_heap_verified

serial = Path(sys.argv[1]).read_text()
expected = sys.argv[2:]
rows = re.findall(r"^(\d+)[ \t]+(\d+(?:\.\d+)?)$", serial, flags=re.M)
assert re.search(r'^"size=32k ovr=\d+(?:\.\d+)?$', serial, flags=re.M), "missing lat_ctx header"
assert [count for count, _ in rows] == expected, f"expected {expected}, got {rows}"
assert all(float(latency) > 0 for _, latency in rows), "lat_ctx returned zero latency"
assert re.search(r"^Gensokyo: disk suite result: .*: exited=0$", serial, flags=re.M)
assert "Gensokyo: user elf: unsupported syscalls count=0 first=0 last=0" in serial
assert re.search(r"^Gensokyo: root namespace frames released: .*balanced=true$", serial, flags=re.M)
assert re.search(r"^Gensokyo: user elf: live processes after the run: 0$", serial, flags=re.M)
assert namespace_heap_verified(serial)
print("lat_ctx (processes, microseconds): " + " ".join(f"{count}={latency}" for count, latency in rows))
PYTHON
    fi
done
sha256sum "$image" | cut -d ' ' -f 1 >"$evidence/disk-after.sha256"
cmp "$evidence/disk-before.sha256" "$evidence/disk-after.sha256"
exit "$status"
