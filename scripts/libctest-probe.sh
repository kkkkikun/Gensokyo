#!/usr/bin/env bash
# Baseline observation of official /musl/libctest_testcode.sh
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
evidence=$(mktemp -d "logs/libctest-$arch.XXXXXXXX")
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

cat >"$plan" <<PLAN
bind /lib /glibc/lib
bind-optional /lib64 /glibc/lib
bind-file-optional /lib/ld-musl-riscv64-sf.so.1 /musl/lib/libc.so
bind-file-optional /lib/ld-musl-riscv64.so.1 /musl/lib/libc.so
bind-file-optional /lib/libc.so /musl/lib/libc.so
bind-file-optional /lib64/ld-musl-loongarch-lp64d.so.1 /musl/lib/libc.so
bind-file-optional /lib64/libc.so /musl/lib/libc.so
bind-group libctest-musl /bin /musl
bind-group-file libctest-musl /bin/sh /musl/busybox
bind-group-file libctest-musl /bin/ls /musl/busybox
bind-group-file libctest-musl /busybox /musl/busybox
group-command libctest-musl /musl 300 /musl/busybox sh /musl/libctest_testcode.sh
PLAN
cp -- "$plan" "$evidence/musl.plan"
make build ARCH="$arch" FEATURES=contest,syscall-audit-detail
sha256sum "$kernel" >"$evidence/kernels.sha256"
boot=0
env DISK="$image" INITRD= QEMU_CONTEST_DEVICES=1 QEMU_DISK_READONLY=1 MEMORY=1G QEMU_SMP=1 \
    timeout --foreground --kill-after=2s 360s bash scripts/run.sh "$arch" \
    >"$evidence/musl.serial.log" 2>&1 || boot=$?
printf '%s\n' "$boot" >"$evidence/musl.status"
echo "libctest observation: $arch musl QEMU=$boot ($evidence)"
python3 -B - "$evidence/musl.serial.log" "$arch" <<'PY'
from pathlib import Path
import re
import sys

text = Path(sys.argv[1]).read_text(errors="replace").replace("\r\n", "\n")
arch = sys.argv[2]
lines = text.splitlines()
static_starts = len(re.findall(r"^========== START entry-static\.exe ", text, re.M))
dynamic_starts = len(re.findall(r"^========== START entry-dynamic\.exe ", text, re.M))
passes = len(re.findall(r"^Pass!$", text, re.M))
fails = len(re.findall(r"^FAIL ", text, re.M))
panics = len(re.findall(r"Gensokyo: (PANIC:|TRAP )", text))
static_pass = static_fail = dynamic_pass = dynamic_fail = 0
mode = None
fail_cases = []
for line in lines:
    if line.startswith("========== START entry-static.exe "):
        mode = "static"
    elif line.startswith("========== START entry-dynamic.exe "):
        mode = "dynamic"
    elif line == "Pass!":
        if mode == "static":
            static_pass += 1
        elif mode == "dynamic":
            dynamic_pass += 1
    elif line.startswith("FAIL "):
        if mode == "static":
            static_fail += 1
        elif mode == "dynamic":
            dynamic_fail += 1
        if len(fail_cases) < 30:
            fail_cases.append(f"{mode or '?'}: {line}")
print(
    f"{arch} libctest-musl summary: static_starts={static_starts} static_pass={static_pass} static_fail={static_fail} "
    f"dynamic_starts={dynamic_starts} dynamic_pass={dynamic_pass} dynamic_fail={dynamic_fail} "
    f"Pass!={passes} FAIL={fails} panics={panics}"
)
for item in fail_cases:
    print(f"FAIL_SAMPLE {arch}: {item}")
for line in lines:
    if any(k in line for k in (
        "Gensokyo: boot command:",
        "Gensokyo: disk suite result:",
        "Gensokyo: disk suite accounting:",
        "Gensokyo: user elf: unsupported",
        "Gensokyo: user elf: timeout thread",
        "Gensokyo: user elf: context resumptions:",
        "Gensokyo: root namespace released:",
        "Gensokyo: root namespace frames released:",
        "Gensokyo: PANIC:",
        "Gensokyo: TRAP ",
        "Gensokyo: shutdown",
    )):
        print(line)
PY

status=0
if [[ $boot != 0 ]] || ! grep -q '^Gensokyo: shutdown' "$evidence/musl.serial.log"; then
    status=1
fi
sha256sum "$image" | cut -d ' ' -f 1 >"$evidence/disk-after.sha256"
cmp "$evidence/disk-before.sha256" "$evidence/disk-after.sha256"
exit "$status"
