#!/usr/bin/env bash
# Same-host interleaved A/B performance benchmark runner for Gensokyo.
#
# Builds baseline (base_dir) and candidate (current workspace) kernels with an
# identical minimal perf boot-plan (FEATURES=contest, matching official builds),
# decompresses each official disk once per architecture, runs interleaved A/B
# (or ABBA for rounds >= 2) QEMU measurements, verifies clean shutdown/balance
# and disk immutability, then invokes scripts/perf-score.py for full A/B diff.
set -euo pipefail
cd "$(dirname "$0")/.."

base_dir=${1:?baseline source directory required}
suites_arg=${2:-all}
archs_arg=${3:-dual}
rounds=${4:-1}
base_label=${5:-baseline}
cand_label=${6:-candidate}

[[ -d "$base_dir" ]] || { echo "Baseline directory not found: $base_dir" >&2; exit 2; }
[[ "$rounds" =~ ^[1-5]$ ]] || { echo "Rounds must be 1..5, got: $rounds" >&2; exit 2; }

# Normalize suites list (expand 'all' and 'net' shorthand).
if [[ "$suites_arg" == "all" ]]; then
    raw_suites=(lmbench iozone libcbench iperf netperf cyclictest)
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
# Deduplicate while preserving order.
dedup_suites=()
for s in "${suites[@]}"; do
    found=0
    for d in "${dedup_suites[@]:-}"; do
        if [[ "$d" == "$s" ]]; then found=1; break; fi
    done
    if [[ $found == 0 ]]; then dedup_suites+=("$s"); fi
done
suites=("${dedup_suites[@]}")
norm_suites=$(IFS=','; echo "${suites[*]}")

case "$archs_arg" in
    dual|both) archs=(riscv64 loongarch64) ;;
    riscv64|rv) archs=(riscv64) ;;
    loongarch64|la) archs=(loongarch64) ;;
    *) echo "Unsupported archs: $archs_arg (expected dual|riscv64|loongarch64)" >&2; exit 2 ;;
esac

mkdir -p logs/perf-ab/base logs/perf-ab/cand
evidence="$PWD/logs/perf-ab"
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

# Ensure baseline tree can build offline with vendored crates.
if [[ ! -d "$base_dir/vendor" && -d "$PWD/vendor" ]]; then
    ln -s "$PWD/vendor" "$base_dir/vendor"
fi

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

# Compute conservative host timeout per QEMU invocation based on selected suites.
calc_timeout() {
    local total=60
    for s in "${suites[@]}"; do
        case "$s" in
            lmbench) total=$((total + 600)) ;;
            iozone) total=$((total + 360)) ;;
            libcbench) total=$((total + 120)) ;;
            iperf) total=$((total + 90)) ;;
            netperf) total=$((total + 60)) ;;
            cyclictest) total=$((total + 90)) ;;
        esac
    done
    echo "$total"
}

host_timeout=$(calc_timeout)
status=0

for arch in "${archs[@]}"; do
    case "$arch" in
        riscv64)
            plan_rel=config/boot-plan.conf
            kernel=kernel-rv
            asset=official-rv.img.xz
            digest=2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087
            ;;
        loongarch64)
            plan_rel=config/boot-plan-la.conf
            kernel=kernel-la
            asset=official-la.img.xz
            digest=3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b
            ;;
    esac

    [[ -f "$asset" ]] || { echo "Missing official disk archive: $asset" >&2; exit 2; }
    printf '%s  %s\n' "$digest" "$asset" | sha256sum -c - >"$evidence/$arch.compressed-check.log"

    generate_plan "$arch" "$runtime/$arch.plan"
    cp -- "$runtime/$arch.plan" "$evidence/$arch.plan"
    cp -- "$runtime/$arch.plan" "$PWD/$plan_rel"
    cp -- "$runtime/$arch.plan" "$base_dir/$plan_rel"

    echo "=== Building baseline ($base_label) & candidate ($cand_label) for $arch ==="
    (cd "$base_dir" && bash scripts/build.sh "$arch" release contest)
    cp -- "$base_dir/$kernel" "$runtime/base-$arch.elf"
    bash scripts/build.sh "$arch" release contest
    cp -- "$PWD/$kernel" "$runtime/cand-$arch.elf"

    {
        printf 'base %s ' "$arch"; sha256sum "$runtime/base-$arch.elf" | cut -d ' ' -f 1
        printf 'cand %s ' "$arch"; sha256sum "$runtime/cand-$arch.elf" | cut -d ' ' -f 1
    } >>"$evidence/kernels.sha256"

    echo "=== Decompressing $asset once for $arch ==="
    image="$runtime/disk-$arch.img"
    xz -dc -- "$asset" >"$image"
    chmod 444 "$image"
    [[ $(stat -c %s "$image") == 4294967296 ]]
    sha256sum "$image" | cut -d ' ' -f 1 >"$evidence/$arch.disk-before.sha256"

    for ((r = 1; r <= rounds; r++)); do
        if (( r % 2 == 1 )); then
            order=(base cand)
        else
            order=(cand base)
        fi
        for side in "${order[@]}"; do
            cp -- "$runtime/${side}-${arch}.elf" "$PWD/$kernel"
            out_log="$evidence/$side/r${r}-${arch}.serial.log"
            t0=$(date +%s)
            boot=0
            env DISK="$image" INITRD= QEMU_CONTEST_DEVICES=1 QEMU_DISK_READONLY=1 MEMORY=1G QEMU_SMP=1 \
                timeout --foreground --kill-after=2s "${host_timeout}s" bash scripts/run.sh "$arch" \
                >"$out_log" 2>&1 || boot=$?
            t1=$(date +%s)
            elapsed=$((t1 - t0))
            printf '%s\n' "$boot" >"$evidence/$side/r${r}-${arch}.status"
            printf '%s\n' "$elapsed" >"$evidence/$side/r${r}-${arch}.seconds"
            echo "perf-ab [$arch round $r/$rounds $side]: QEMU=$boot elapsed=${elapsed}s"
            if [[ $boot != 0 ]] || ! grep -q '^Gensokyo: shutdown' "$out_log" || grep -q '^Gensokyo: PANIC:' "$out_log"; then
                echo "ERROR: $arch round $r $side failed clean shutdown (QEMU=$boot)" >&2
                status=1
            fi
            for suite in "${suites[@]}"; do
                for flavor in musl glibc; do
                    label="$suite-$flavor"
                    if [[ $(grep -Fc "#### OS COMP TEST GROUP START $label ####" "$out_log") != 1 ||
                          $(grep -Fc "#### OS COMP TEST GROUP END $label ####" "$out_log") != 1 ]]; then
                        echo "ERROR: $arch round $r $side missing/duplicate group $label" >&2
                        status=1
                    fi
                done
                if [[ $suite == cyclictest ]] &&
                    [[ $(grep -Fc '====== kill hackbench: success ======' "$out_log") != 2 ||
                       $(grep -Fc 'Running in process mode with 10 groups using 40 file descriptors each (== 400 tasks)' "$out_log") != 2 ]]; then
                    echo "ERROR: $arch round $r $side incomplete stress workload" >&2
                    status=1
                fi
            done
            if ! grep -Eq $'^Gensokyo: root namespace frames released: .*balanced=true\r?$' "$out_log" ||
               ! grep -Eq $'^Gensokyo: root namespace released: heap=.*balanced=true\r?$' "$out_log" ||
               grep -q 'balanced=false' "$out_log"; then
                echo "ERROR: $arch round $r $side missing heap/frame balance" >&2
                status=1
            fi
        done
    done

    sha256sum "$image" | cut -d ' ' -f 1 >"$evidence/$arch.disk-after.sha256"
    cmp "$evidence/$arch.disk-before.sha256" "$evidence/$arch.disk-after.sha256"
    rm -f -- "$image"
done

echo ""
echo "=== Computing A/B Performance Score Report ==="
python3 -B scripts/perf-score.py \
    --base "$evidence/base" \
    --cand "$evidence/cand" \
    --base-label "$base_label" \
    --cand-label "$cand_label" \
    --expect-rounds "$rounds" --expect-archs "${archs[@]}" \
    --suites "$norm_suites" \
    --md-out "$evidence/report.md" \
    --json-out "$evidence/report.json" || status=1

exit "$status"
