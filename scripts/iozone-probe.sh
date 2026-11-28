#!/usr/bin/env bash
# Observe the focused pair or run the complete Iozone script on the original disks.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} == dual ]]; then
    status=0
    bash "$0" riscv64 official-rv.img.xz "${2:-focused}" || status=1
    bash "$0" loongarch64 official-la.img.xz "${2:-focused}" || status=1
    make all
    exit "$status"
fi
arch=${1:?architecture required}
asset=$(realpath "${2:?official disk required}")
mode=${3:-focused}
case "$mode" in
    focused) results=2; timeout_seconds=360 ;;
    suite) results=1; timeout_seconds=330 ;;
    *) echo 'Expected focused or suite' >&2; exit 2 ;;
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
evidence=$(mktemp -d "logs/iozone-$arch.XXXXXXXX")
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
    printf '%s\n' 'bind /lib /glibc/lib' >"$plan"
    if [[ "$arch" == riscv64 ]]; then
        cat >>"$plan" <<'PLAN'
bind-file-optional /lib/ld-musl-riscv64-sf.so.1 /musl/lib/libc.so
bind-file-optional /lib/ld-musl-riscv64.so.1 /musl/lib/libc.so
PLAN
    else
        cat >>"$plan" <<'PLAN'
bind-optional /lib64 /glibc/lib
bind-optional /usr /glibc
bind-optional /usr/lib64 /glibc/lib
bind-file-optional /lib64/ld-musl-loongarch-lp64d.so.1 /musl/lib/libc.so
PLAN
    fi
    if [[ "$mode" == suite ]]; then
        cat >>"$plan" <<PLAN
group-command iozone-$flavor /$flavor 300 /$flavor/busybox sh /$flavor/iozone_testcode.sh
bind-group iozone-$flavor /bin /$flavor
bind-group-file iozone-$flavor /bin/sh /$flavor/busybox
PLAN
    else
        cat >>"$plan" <<PLAN
group-command iozone-auto /$flavor 180 /$flavor/iozone -a -r 1k -s 4m
group-command iozone-throughput /$flavor 120 /$flavor/iozone -t 4 -i 0 -i 1 -r 1k -s 1m
PLAN
    fi
    cp -- "$plan" "$evidence/$flavor.plan"
    make build ARCH="$arch" FEATURES=contest,syscall-audit-detail
    sha256sum "$kernel" >>"$evidence/kernels.sha256"
    boot=0
    started=$SECONDS
    env DISK="$image" INITRD= QEMU_CONTEST_DEVICES=1 QEMU_DISK_READONLY=1 MEMORY=1G QEMU_SMP=1 \
        timeout --foreground --kill-after=2s "${timeout_seconds}s" bash scripts/run.sh "$arch" \
        >"$evidence/$flavor.serial.log" 2>&1 || boot=$?
    printf '%s\n' "$boot" >"$evidence/$flavor.status"
    elapsed=$((SECONDS - started))
    printf '%s\n' "$elapsed" >"$evidence/$flavor.host-seconds"
    echo "iozone observation: $arch $flavor QEMU=$boot elapsed=${elapsed}s ($evidence)"
    grep -E 'Gensokyo: (boot command:|disk suite result:|disk suite accounting:|user elf: (unsupported|context resumptions)|root namespace (released|frames released):|PANIC:|shutdown)|^#### OS COMP|^iozone |^[[:space:]]*Children see throughput|^Error |^Unable |^ *4096 ' \
        "$evidence/$flavor.serial.log" || true
    if [[ $boot != 0 ]] || ! grep -q '^Gensokyo: shutdown' "$evidence/$flavor.serial.log" ||
        [[ $(grep -c '^Gensokyo: disk suite result:' "$evidence/$flavor.serial.log") != "$results" ]]; then
        status=1
    fi
    if [[ "$mode" == suite ]]; then
        python3 -B scripts/check-iozone-suite.py "$flavor" "$evidence/$flavor.serial.log" \
            "$evidence/$flavor.summary.json" || status=1
    fi
done
sha256sum "$image" | cut -d ' ' -f 1 >"$evidence/disk-after.sha256"
cmp "$evidence/disk-before.sha256" "$evidence/disk-after.sha256"
exit "$status"
