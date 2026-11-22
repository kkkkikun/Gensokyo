#!/usr/bin/env bash
# Build the official basic programs and check the resulting images with the
# in-tree ELF validator.
#
# The third-party sources are a snapshot of the upstream test suite taken from
# a fixed commit. They live in the ignored artifact directory, so no upstream
# source, test binary or log enters the project repository.
#
# The build follows the upstream rules: cmake with ARCH=riscv64, CHAPTER=7 and
# a release configuration, the upstream linker script and the upstream startup
# code. Only the requested programs are built, but they use the same flags as
# the upstream chapter 7 build.
#
# Two images are produced per program. The first uses the upstream rules
# exactly as they are written. The second repeats the build with the link
# options that the upstream rules assume but do not spell out, because the
# toolchain of the competition image defaults to position independent
# executables while the upstream toolchain does not.
#
# The programs are named by the caller. The names are upstream target names
# and upstream source names; the kernel never sees them.
set -euo pipefail
cd "$(dirname "$0")/.."
python3 scripts/prepare-vendor.py

artifact_root=tests-artifacts/official-basic
source_dir=$artifact_root/basic/user
out_dir=$artifact_root/out
mkdir -p "$out_dir"

if [[ ! -d "$source_dir" ]]; then
    echo "missing official test snapshot: $source_dir" >&2
    exit 2
fi

# The programs to build, separated by spaces. The caller may pass them as
# arguments or through the environment.
programs=${*:-${PROGRAMS:-"write getpid"}}

report_image() {
    local image=$1
    local label=$2
    if [[ ! -f "$image" ]]; then
        echo "-- $label was not built, skipped"
        return 0
    fi
    echo "== $label =="
    sha256sum "$image"
    stat -c 'size=%s bytes' "$image"
    riscv64-linux-gnu-readelf -h "$image" | grep -E "Class|Data|Type:|Machine|Entry point|Flags"
    echo "-- program headers --"
    riscv64-linux-gnu-readelf -lW "$image" | sed -n '/Program Headers/,/Section to Segment/p'
    echo "-- relocations --"
    riscv64-linux-gnu-readelf -rW "$image" | head -20
    echo "-- floating point instructions actually used --"
    riscv64-linux-gnu-objdump -d "$image" \
        | awk -F'\t' 'NF >= 3 { split($3, parts, " "); print parts[1] }' \
        | grep -E '^(f[a-z0-9]+(\.[a-z0-9]+)?)$' | grep -v '^fence' | sort | uniq -c \
        || echo "no floating point instruction found"
    echo "-- validator verdict --"
    # The validator is a test of the host, and it reads the crates of the
    # build from the local vendor directory, like every other build of this
    # project.
    GENSOKYO_ELF_UNDER_TEST="$PWD/$image" \
        cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked -- --nocapture \
        real_official_elf_verdict 2>&1 | grep -E "VERDICT|load vaddr|SKIP|test result"
}

# The variants to build, separated by spaces. The default builds all three, so
# the rejected ones keep their evidence.
wanted=${VARIANTS:-"upstream static adapted"}

build_variant() {
    local name=$1
    local link_flags=$2
    case " $wanted " in
        *" $name "*) ;;
        *) echo "-- variant $name is not requested, skipped"; return 0 ;;
    esac
    local build_dir=$artifact_root/build-$name
    rm -rf "$build_dir"
    cmake -S "$source_dir" -B "$build_dir" -DARCH=riscv64 -DCHAPTER=7 \
        -DCMAKE_BUILD_TYPE=Release -DLINK_FLAGS="$link_flags"
    local targets=()
    for program in $programs; do
        targets+=(--target "$program")
    done
    cmake --build "$build_dir" "${targets[@]}" -j "$(nproc)"
    for program in $programs; do
        local elf
        elf=$(find "$build_dir" -maxdepth 3 -type f -name "$program" | head -1)
        if [[ -z "$elf" ]]; then
            echo "the official $program image was not produced for $name" >&2
            exit 1
        fi
        cp "$elf" "$out_dir/$program-$name.elf"
    done
}

echo "== build with the upstream rules unchanged =="
build_variant upstream ""
for program in $programs; do
    report_image "$out_dir/$program-upstream.elf" "$program, upstream rules unchanged"
done

echo "== build with the fixed address link options added =="
build_variant static "-static -no-pie"
for program in $programs; do
    report_image "$out_dir/$program-static.elf" "$program, upstream rules plus -static -no-pie"
done

echo "== build with the explicit build adaptation =="
build_variant adapted "-static -no-pie -Wl,--build-id=none"
for program in $programs; do
    report_image "$out_dir/$program-adapted.elf" "$program, upstream rules plus -static -no-pie --build-id=none"
done

echo "OFFICIAL BUILD AND CHECK FLOW COMPLETE (the kernel did not run any of these images)"
