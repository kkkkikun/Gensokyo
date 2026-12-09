#!/usr/bin/env bash
# Run selected official performance suites with in-kernel `perf-profile`
# instrumentation and print the per-group syscall/event/scheduler breakdown.
set -euo pipefail
cd "$(dirname "$0")/.."

suites_arg=${1:-all}
archs_arg=${2:-loongarch64}

if [[ "$suites_arg" == "all" ]]; then
    raw_suites=(iozone libcbench netperf iperf cyclictest lmbench)
else
    IFS=',' read -r -a raw_suites <<<"$suites_arg"
fi
suites=()
for s in "${raw_suites[@]}"; do
    case "$s" in
        net) suites+=(netperf iperf) ;;
        lmbench|iozone|libcbench|iperf|netperf|cyclictest) suites+=("$s") ;;
        *) echo "Unsupported suite: $s" >&2; exit 2 ;;
    esac
done

case "$archs_arg" in
    dual|both) archs=(riscv64 loongarch64) ;;
    riscv64|rv) archs=(riscv64) ;;
    loongarch64|la) archs=(loongarch64) ;;
    *) echo "Unsupported archs: $archs_arg" >&2; exit 2 ;;
esac

mkdir -p logs/perf-profile
evidence="$PWD/logs/perf-profile"
runtime=$(mktemp -d)
cp -- config/boot-plan.conf "$runtime/orig-boot-plan.conf"
cp -- config/boot-plan-la.conf "$runtime/orig-boot-plan-la.conf"
cleanup() {
    cp -- "$runtime/orig-boot-plan.conf" config/boot-plan.conf
    cp -- "$runtime/orig-boot-plan-la.conf" config/boot-plan-la.conf
    rm -rf -- "$runtime"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

generate_plan() {
    local arch=$1 out=$2
    if [[ "$arch" == riscv64 ]]; then
        cat >"$out" <<'PLAN'
bind-optional /lib /glibc/lib
bind-file-optional /lib/ld-musl-riscv64.so.1 /musl/lib/libc.so
bind-file-optional /lib/ld-musl-riscv64-sf.so.1 /musl/lib/libc.so
PLAN
    else
        cat >"$out" <<'PLAN'
bind-optional /lib /glibc/lib
bind-optional /lib64 /glibc/lib
bind-file-optional /lib64/ld-musl-loongarch-lp64d.so.1 /musl/lib/libc.so
PLAN
    fi
    local suite flavor
    for suite in "${suites[@]}"; do
        for flavor in musl glibc; do
            case "$suite" in
                netperf)
                    cat >>"$out" <<PLAN
group-command netperf-$flavor /$flavor 30 /$flavor/busybox sh /$flavor/netperf_testcode.sh
bind-group netperf-$flavor /bin /$flavor
bind-group-file netperf-$flavor /bin/sh /$flavor/busybox
PLAN
                    ;;
                iperf)
                    cat >>"$out" <<PLAN
group-command iperf-$flavor /$flavor 60 /$flavor/busybox sh /$flavor/iperf_testcode.sh
bind-group iperf-$flavor /bin /$flavor
bind-group-file iperf-$flavor /bin/sh /$flavor/busybox
PLAN
                    ;;
                libcbench)
                    cat >>"$out" <<PLAN
group-command libcbench-$flavor /$flavor 90 /$flavor/busybox sh /$flavor/libcbench_testcode.sh
bind-group libcbench-$flavor /bin /$flavor
bind-group-file libcbench-$flavor /bin/sh /$flavor/busybox
PLAN
                    ;;
                iozone)
                    cat >>"$out" <<PLAN
group-command iozone-$flavor /$flavor 300 /$flavor/busybox sh /$flavor/iozone_testcode.sh
bind-group iozone-$flavor /bin /$flavor
bind-group-file iozone-$flavor /bin/sh /$flavor/busybox
PLAN
                    ;;
                cyclictest)
                    cat >>"$out" <<PLAN
group-command cyclictest-$flavor /$flavor 45 /$flavor/busybox sh /$flavor/cyclictest_testcode.sh
bind-group cyclictest-$flavor /bin /$flavor
bind-group-file cyclictest-$flavor /bin/sh /$flavor/busybox
bind-group-file cyclictest-$flavor /bin/sleep /$flavor/busybox
PLAN
                    ;;
                lmbench)
                    cat >>"$out" <<PLAN
group-command lmbench-$flavor /$flavor 1200 /$flavor/busybox sh /$flavor/lmbench_testcode.sh
bind-group lmbench-$flavor /bin /$flavor
bind-group-file lmbench-$flavor /bin/sh /$flavor/busybox
bind-group-file lmbench-$flavor /bin/cp /$flavor/busybox
PLAN
                    ;;
            esac
            if [[ "$arch" == loongarch64 && "$flavor" == glibc && "$suite" != libcbench ]]; then
                cat >>"$out" <<PLAN
bind-group $suite-glibc /usr /glibc
bind-group $suite-glibc /usr/lib64 /glibc/lib
PLAN
            fi
        done
    done
}

status=0
for arch in "${archs[@]}"; do
    case "$arch" in
        riscv64)
            plan_rel=config/boot-plan.conf
            asset=official-rv.img.xz
            digest=2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087
            ;;
        loongarch64)
            plan_rel=config/boot-plan-la.conf
            asset=official-la.img.xz
            digest=3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b
            ;;
    esac
    printf '%s  %s\n' "$digest" "$asset" | sha256sum -c - >"$evidence/$arch.compressed-check.log"
    generate_plan "$arch" "$PWD/$plan_rel"
    bash scripts/build.sh "$arch" release contest,perf-profile
    image="$runtime/disk-$arch.img"
    xz -dc -- "$asset" >"$image"
    chmod 444 "$image"
    out_log="$evidence/$arch.serial.log"
    boot=0
    env DISK="$image" INITRD= QEMU_CONTEST_DEVICES=1 QEMU_DISK_READONLY=1 MEMORY=1G QEMU_SMP=1 \
        timeout --foreground --kill-after=2s 1200s bash scripts/run.sh "$arch" \
        >"$out_log" 2>&1 || boot=$?
    echo "=== perf-profile [$arch]: QEMU=$boot ==="
    awk '/Gensokyo: PERF_PROFILE_BEGIN/,/Gensokyo: PERF_PROFILE_END/' "$out_log" | tee "$evidence/$arch.profile.txt"
    if [[ $boot != 0 ]] || ! grep -q '^Gensokyo: shutdown' "$out_log"; then
        status=1
    fi
    rm -f -- "$image"
done
exit "$status"
