#!/usr/bin/env bash
# Run the original drivers with their matching BusyBox and an unmodified disk.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} == dual ]]; then
    make check
    status=0
    bash "$0" riscv64 official-rv.img.xz || status=1
    bash "$0" loongarch64 official-la.img.xz || status=1
    bash scripts/exec-probe.sh || status=1
    bash scripts/contest-boot.sh || status=1
    bash scripts/vfat-mount-probe.sh || status=1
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
evidence=$(mktemp -d "logs/busybox-lua-$arch.XXXXXXXX")
chmod 755 "$evidence"
runtime=$(mktemp -d)
cp -- "$plan" "$runtime/boot-plan.conf"
cleanup() {
    cp -- "$runtime/boot-plan.conf" "$plan"
    rm -f -- "$runtime/boot-plan.conf" "$runtime/disk.img"
    rmdir -- "$runtime"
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
{
    "qemu-system-$arch" --version
    rustc +nightly-2025-05-20 --version
} >"$evidence/versions.log"
status=0
for flavor in musl glibc; do
    cat >"$plan" <<PLAN
bind /bin /$flavor
bind-file-optional /bin/ls /$flavor/busybox
bind-file-optional /busybox /$flavor/busybox
group-command busybox-$flavor /$flavor 90 /$flavor/busybox sh /$flavor/busybox_testcode.sh
group-command lua-$flavor /$flavor 90 /$flavor/busybox sh /$flavor/lua_testcode.sh
PLAN
    cp -- "$plan" "$evidence/$flavor.plan"
    make build ARCH="$arch" FEATURES=contest,syscall-audit-detail
    sha256sum "$kernel" >>"$evidence/kernels.sha256"
    boot=0
    env DISK="$image" INITRD= QEMU_CONTEST_DEVICES=1 QEMU_DISK_READONLY=1 MEMORY=1G QEMU_SMP=1 \
        timeout --foreground --kill-after=2s 200s bash scripts/run.sh "$arch" \
        >"$evidence/$flavor.serial.log" 2>&1 || boot=$?
    printf '%s\n' "$boot" >"$evidence/$flavor.status"
    echo "Official observation: $arch $flavor QEMU=$boot ($evidence)"
    grep -E 'Gensokyo: (boot command:|disk suite result:|user elf: unsupported syscalls count=|root namespace released:|PANIC:|shutdown)|^#### OS COMP TEST GROUP|^testcase (busybox|lua) ' \
        "$evidence/$flavor.serial.log" || true
    if grep -q '^testcase busybox df success[[:space:]]*$' "$evidence/$flavor.serial.log" \
        && ! grep -Eq '^/dev/vda[[:space:]]+[1-9][0-9]*[[:space:]]+[0-9]+[[:space:]]+[0-9]+[[:space:]]+[0-9]+%[[:space:]]+/[[:space:]]*$' "$evidence/$flavor.serial.log"; then
        echo "df exited successfully without reporting the root filesystem: $arch $flavor" >&2
        status=1
    fi
    if [[ $boot != 0 ]] || ! grep -q '^Gensokyo: shutdown' "$evidence/$flavor.serial.log"; then
        status=1
    fi
done
sha256sum "$image" | cut -d ' ' -f 1 >"$evidence/disk-after.sha256"
cmp "$evidence/disk-before.sha256" "$evidence/disk-after.sha256"
exit "$status"
