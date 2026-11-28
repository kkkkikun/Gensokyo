#!/usr/bin/env bash
# Check the release wrapper or observe standalone musl case scripts.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} == dual ]]; then
    status=0
    bash "$0" riscv64 official-rv.img.xz "${2:-observe}" || status=1
    bash "$0" loongarch64 official-la.img.xz "${2:-observe}" || status=1
    make all
    exit "$status"
fi
arch=${1:?architecture required}
asset=$(realpath "${2:?official disk required}")
mode=${3:-observe}
case "$mode" in
    observe|suite|cases) ;;
    *) echo 'Expected observe, suite, or cases' >&2; exit 2 ;;
esac
case "$arch" in
    riscv64)
        plan=config/boot-plan.conf; kernel=kernel-rv
        interpreter=/lib/ld-musl-riscv64-sf.so.1
        digest=2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087
        ;;
    loongarch64)
        plan=config/boot-plan-la.conf; kernel=kernel-la
        interpreter=/lib64/ld-musl-loongarch-lp64d.so.1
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

if [[ "$mode" != observe ]]; then
    status=0
    host_timeout=330
    if [[ "$mode" == cases ]]; then host_timeout=630; fi
    for flavor in musl glibc; do
        cat >"$plan" <<PLAN
bind /lib /$flavor/lib
bind-optional /lib64 /$flavor/lib
bind /bin /$flavor
bind-file-optional /bin/sh /$flavor/busybox
PLAN
        if [[ "$mode" == suite ]]; then
            cat >>"$plan" <<PLAN
group-command libctest-$flavor /$flavor 300 /$flavor/busybox sh /$flavor/libctest_testcode.sh
PLAN
        else
            cat >>"$plan" <<PLAN
group-command libctest-$flavor-static /$flavor 300 /$flavor/busybox sh /$flavor/run-static.sh
group-command libctest-$flavor-dynamic /$flavor 300 /$flavor/busybox sh /$flavor/run-dynamic.sh
PLAN
        fi
        if [[ "$flavor" == musl ]]; then
            printf 'bind-file-optional %s /musl/lib/libc.so\n' "$interpreter" >>"$plan"
        elif [[ "$arch" == loongarch64 ]]; then
            cat >>"$plan" <<'PLAN'
bind-optional /usr /glibc
bind-optional /usr/lib64 /glibc/lib
PLAN
        fi
        for entry in static dynamic; do
            debugfs -R "cat /$flavor/run-$entry.sh" "$image" \
                >"$evidence/$flavor.$entry.sh" 2>"$evidence/$flavor.$entry.debugfs.log"
        done
        cp -- "$plan" "$evidence/$flavor.plan"
        make build ARCH="$arch" FEATURES=contest,syscall-audit-detail
        sha256sum "$kernel" >>"$evidence/kernels.sha256"
        boot=0
        started=$SECONDS
        env DISK="$image" INITRD= QEMU_CONTEST_DEVICES="${QEMU_CONTEST_DEVICES:-1}" \
            QEMU_DISK_READONLY=1 MEMORY=1G QEMU_SMP=1 \
            timeout --foreground --kill-after=2s "${host_timeout}s" bash scripts/run.sh "$arch" \
            >"$evidence/$flavor.serial.log" 2>&1 || boot=$?
        elapsed=$((SECONDS - started))
        printf '%s\n' "$boot" >"$evidence/$flavor.status"
        printf '%s\n' "$elapsed" >"$evidence/$flavor.host-seconds"
        echo "libctest observation: $arch $flavor QEMU=$boot elapsed=${elapsed}s ($evidence)"
        if [[ "$boot" != 0 ]]; then status=1; fi
        python3 -B scripts/check-libctest-suite.py "$flavor" "$evidence" --mode "$mode" || status=1
    done
    sha256sum "$image" | cut -d ' ' -f 1 >"$evidence/disk-after.sha256"
    cmp "$evidence/disk-before.sha256" "$evidence/disk-after.sha256"
    exit "$status"
fi

# The original wrapper execs two scripts without shebangs. Invoke each
# through BusyBox sh and keep the original case lists and working directory.
cat >"$plan" <<PLAN
bind /lib /musl/lib
bind /lib64 /musl/lib
bind-file-optional $interpreter /musl/lib/libc.so
bind /bin /musl
bind-file-optional /bin/sh /musl/busybox
group-command libctest-musl-static /musl 300 /musl/busybox sh /musl/run-static.sh
group-command libctest-musl-dynamic /musl 300 /musl/busybox sh /musl/run-dynamic.sh
PLAN
cp -- "$plan" "$evidence/musl.plan"
make build ARCH="$arch" FEATURES=contest,syscall-audit-detail
sha256sum "$kernel" >"$evidence/kernels.sha256"
boot=0
env DISK="$image" INITRD= QEMU_CONTEST_DEVICES=1 QEMU_DISK_READONLY=1 MEMORY=1G QEMU_SMP=1 \
    timeout --foreground --kill-after=2s 660s bash scripts/run.sh "$arch" \
    >"$evidence/musl.serial.log" 2>&1 || boot=$?
printf '%s\n' "$boot" >"$evidence/musl.status"
echo "libctest observation: $arch musl QEMU=$boot ($evidence)"
status=0
python3 -B - "$evidence/musl.serial.log" "$arch" <<'PY' || status=1
from collections import Counter
from pathlib import Path
import re
import sys

text = Path(sys.argv[1]).read_text(errors="replace")
arch = sys.argv[2]
lines = text.splitlines()
marker = re.compile(r"========== (START|END) entry-(static|dynamic)\.exe (.+) ==========")
failure = re.compile(r"FAIL .+ \[(?:internal|status -?\d+|timed out|signal .+|unknown)\]")
completed = re.findall(
    r"^Gensokyo: disk suite result: /musl/busybox: (?:exited=0|Exited\(-?\d+\))$",
    text,
    re.M,
)
panics = len(re.findall(r"Gensokyo: (PANIC:|TRAP )", text))
starts = Counter()
ends = Counter()
passes = Counter()
fails = Counter()
wait_errors = Counter()
mode = None
fail_cases = []
for line in lines:
    if match := marker.fullmatch(line):
        event, entry, case = match.groups()
        if event == "START":
            starts[(entry, case)] += 1
            mode = entry
        else:
            ends[(entry, case)] += 1
            mode = None
    elif mode and line == "Pass!":
        passes[mode] += 1
    elif mode and failure.fullmatch(line):
        fails[mode] += 1
        if len(fail_cases) < 30:
            fail_cases.append(f"{mode}: {line}")
    elif mode and "sigtimedwait failed:" in line:
        wait_errors[mode] += 1

counts = Counter()
for (entry, _), count in starts.items():
    counts[entry] += count
print(
    f"{arch} libctest-musl summary: "
    f"static_starts={counts['static']} static_pass={passes['static']} static_fail={fails['static']} "
    f"static_wait_errors={wait_errors['static']} "
    f"dynamic_starts={counts['dynamic']} dynamic_pass={passes['dynamic']} dynamic_fail={fails['dynamic']} "
    f"dynamic_wait_errors={wait_errors['dynamic']} panics={panics}"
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

# The runner can close a case after a harness error without a pass/fail line.
# Match every original case boundary and report outcomes separately.
if counts != {"static": 107, "dynamic": 110} or ends != starts or panics or len(completed) != 2:
    print(f"{arch} libctest-musl observation incomplete", file=sys.stderr)
    sys.exit(1)
PY

if [[ $boot != 0 ]] || ! grep -q '^Gensokyo: shutdown' "$evidence/musl.serial.log"; then
    status=1
fi
sha256sum "$image" | cut -d ' ' -f 1 >"$evidence/disk-after.sha256"
cmp "$evidence/disk-before.sha256" "$evidence/disk-after.sha256"
exit "$status"
