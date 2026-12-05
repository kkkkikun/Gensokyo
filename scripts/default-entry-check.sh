#!/usr/bin/env bash
# Verify the unmodified default build and default boot-plan*.conf on both
# official pre-20250615 disks (all 12 suites: Basic, LTP, BusyBox, Lua,
# Netperf, iperf3, libc-bench, libctest, iozone, UnixBench, cyclictest, lmbench).
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ "${SKIP_BUILD:-0}" != 1 ]]; then
    make all
fi

mkdir -p logs
if [[ -n "${EVIDENCE_DIR:-}" ]]; then
    evidence=$EVIDENCE_DIR
    mkdir -p "$evidence"
else
    evidence=$(mktemp -d logs/default-entry.XXXXXXXX)
fi
chmod 755 "$evidence"
runtime=$(mktemp -d)
cleanup() {
    rm -f -- "$runtime/disk.img"
    rmdir -- "$runtime" 2>/dev/null || true
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

read -r -a archs <<<"${ARCHS:-riscv64 loongarch64}"
kernel_files=()
for arch in "${archs[@]}"; do
    case "$arch" in
        riscv64) kernel_files+=(kernel-rv) ;;
        loongarch64) kernel_files+=(kernel-la) ;;
        *) echo "Unsupported ARCHS entry: $arch" >&2; exit 2 ;;
    esac
done
sha256sum "${kernel_files[@]}" >"$evidence/kernels.sha256"
{
    qemu-system-riscv64 --version || true
    qemu-system-loongarch64 --version || true
    rustc +nightly-2025-05-20 --version || true
    xz --version
} >"$evidence/versions.log"

checkers=tests-artifacts/official-basic/basic/user/src/oscomp
status=0
for arch in "${archs[@]}"; do
    case "$arch" in
        riscv64)
            asset=official-rv.img.xz
            digest=2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087
            ;;
        loongarch64)
            asset=official-la.img.xz
            digest=3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b
            ;;
    esac
    printf '%s  %s\n' "$digest" "$asset" | sha256sum -c - >"$evidence/$arch-asset.sha256"
    image="$runtime/disk.img"
    xz -dc -- "$asset" >"$image"
    chmod 444 "$image"
    [[ $(stat -c %s "$image") == 4294967296 ]]
    before=$(sha256sum "$image" | cut -d ' ' -f 1)
    printf '%s\n' "$before" >"$evidence/$arch-disk-before.sha256"

    boot=0
    started=$SECONDS
    env DISK="$image" INITRD= QEMU_CONTEST_DEVICES=1 QEMU_DISK_READONLY=1 MEMORY=1G QEMU_SMP=1 \
        timeout --foreground --kill-after=2s 3600s bash scripts/run.sh "$arch" \
        >"$evidence/$arch.serial.log" 2>&1 || boot=$?
    printf '%s\n' "$boot" >"$evidence/$arch.status"
    elapsed=$((SECONDS - started))
    printf '%s\n' "$elapsed" >"$evidence/$arch.host-seconds"

    after=$(sha256sum "$image" | cut -d ' ' -f 1)
    printf '%s\n' "$after" >"$evidence/$arch-disk-after.sha256"
    rm -f -- "$image"

    echo "Default entry observation: $arch QEMU=$boot elapsed=${elapsed}s ($evidence)"
    grep -E 'Gensokyo: (boot ok|boot plan finished|root namespace (active|released|frames released)|PANIC:|shutdown)|^#### OS COMP TEST GROUP |^testcase (busybox|lua) |^(Mem|Swap):|^/dev/vda ' \
        "$evidence/$arch.serial.log" || true

    python3 -B scripts/check-default-entry.py \
        --arch "$arch" \
        --log "$evidence/$arch.serial.log" \
        --qemu-status "$boot" \
        --disk-before "$before" \
        --disk-after "$after" \
        --asset-sha256 "$digest" \
        --basic-checkers "$checkers" \
        --out "$evidence/$arch.summary.json" || status=1
done

echo "DEFAULT ENTRY CHECK COMPLETE ($evidence, status=$status)"
exit "$status"
