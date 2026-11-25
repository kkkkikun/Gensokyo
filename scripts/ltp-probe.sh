#!/usr/bin/env bash
# Early mechanism discovery: untouched release ELFs on a documented subset FS.
# This is not the platform's whole LTP environment or an LTP pass classifier.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs tests-artifacts
directory=$(mktemp -d logs/ltp-probe.XXXXXXXX)
runtime=$(mktemp -d tests-artifacts/ltp-runtime.XXXXXXXX)
chmod 755 "$directory" "$runtime"
cleanup() {
    if [[ -f "$directory/boot-plan.original" ]]; then
        cp "$directory/boot-plan.original" "$plan"
    fi
    chmod -R u+w "$runtime" 2>/dev/null || true
    rm -rf -- "$runtime"
}
trap cleanup EXIT
profile=${1:-core}
arch=${2:-riscv64}
mode=${3:-normal}
case "$mode" in
    normal) features=contest ;;
    audit) features=contest,syscall-audit-detail ;;
    *) echo 'Choose normal or audit' >&2; exit 2 ;;
esac
case "$arch" in
    riscv64)
        asset=${GENSOKYO_PLATFORM_ASSET:-official-rv.img.xz}
        compressed_sha=2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087
        raw_sha=95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8
        kernel=kernel-rv
        plan=config/boot-plan.conf
        ;;
    loongarch64)
        asset=${GENSOKYO_PLATFORM_ASSET:-official-la.img.xz}
        compressed_sha=3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b
        raw_sha=1aa79d03cf41e2a80ae4ed43771101c1e67ec8db41c3c20b77792fe6b1b85b50
        kernel=kernel-la
        plan=config/boot-plan-la.conf
        ;;
    *) echo 'Choose riscv64 or loongarch64' >&2; exit 2 ;;
esac
python3 scripts/ltp-profile.py "$profile" "$directory/selection.json" >"$directory/programs.txt"
budget=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["case_budget_seconds"])' \
    "$directory/selection.json")
mapfile -t programs <"$directory/programs.txt"
printf '%s  %s\n' "$compressed_sha" "$asset" | sha256sum -c - >"$directory/asset-check.log"
original="$PWD/$runtime/original.img"
xz --decompress --stdout "$asset" >"$original"
printf '%s  %s\n' "$raw_sha" "$original" | sha256sum -c - >"$directory/raw-check.log"
chmod 444 "$original"
tree="$PWD/$runtime/tree"
mkdir -p "$tree"
for flavor in musl glibc; do
    mkdir -p "$tree/$flavor/ltp/testcases/bin"
    debugfs -R "ls -l /$flavor" "$original" >"$directory/$flavor-root.log" 2>&1
    debugfs -R "ls -l /$flavor/ltp/testcases/bin" "$original" >"$directory/$flavor-cases.log" 2>&1
    # Preserve actual runtime library bytes/symlinks without rebuilding them.
    debugfs -R "rdump /$flavor/lib $tree/$flavor" "$original" >"$directory/$flavor-libraries.log" 2>&1
    for name in "${programs[@]}"; do
        origin="/$flavor/ltp/testcases/bin/$name"
        destination="$tree$origin"
        debugfs -R "dump -p $origin $destination" "$original" >"$directory/$flavor-$name.dump.log" 2>&1
        if [[ ! -s "$destination" ]]; then
            printf 'NOT_RUN missing original ELF %s\n' "$origin" | tee -a "$directory/missing.log"
            continue
        fi
        sha256sum "$destination" >>"$directory/elf-inputs.sha256"
        stat -c '%s %n' "$destination" >>"$directory/elf-sizes.txt"
        "${arch}-linux-gnu-readelf" -h -l -d -A -W "$destination" >"$directory/$flavor-$name.readelf.log"
    done
done
[[ -s "$directory/elf-inputs.sha256" ]] || { echo 'No selected original LTP ELF found; inspect inventory'; exit 2; }
# The raw image has libc directories below /musl and /glibc, but no root /lib.
# Build an explicit probe runtime directory. Preserve glibc bytes and expose
# the original musl libc under the PT_INTERP spelling, without changing any ELF.
# This is a documented fixture adaptation, not a claim about platform setup.
if [[ "$arch" == loongarch64 ]]; then
    cp -a "$tree/glibc/lib" "$tree/lib64"
    cp "$tree/musl/lib/libc.so" "$tree/lib64/ld-musl-loongarch-lp64d.so.1"
    mkdir -p "$tree/usr"
    printf 'derived /lib64 from original /glibc/lib; /lib64/ld-musl-loongarch-lp64d.so.1 is a byte copy of original /musl/lib/libc.so; /lib and /usr/lib64 are read-only bindings to /glibc/lib\n' >"$directory/runtime-adaptation.txt"
else
    cp -a "$tree/glibc/lib" "$tree/lib"
    cp "$tree/musl/lib/libc.so" "$tree/lib/ld-musl-riscv64.so.1"
    printf 'derived /lib from original /glibc/lib; /lib/ld-musl-riscv64.so.1 is byte copy of original /musl/lib/libc.so\n' >"$directory/runtime-adaptation.txt"
fi
(cd "$tree"; find . -type f -print0 | sort -z | xargs -0 sha256sum) >"$directory/runtime-files.sha256"
(cd "$tree"; find . -type l -printf '%p -> %l\n' | sort) >"$directory/runtime-symlinks.txt"
image="$PWD/$runtime/subset.img"
dd if=/dev/zero of="$image" bs=1M count=128 status=none
mke2fs -t ext4 -b 4096 -F -d "$tree" "$image" >"$directory/mkfs.log" 2>&1
cp "$plan" "$directory/boot-plan.original"
{
    if [[ "$arch" == loongarch64 ]]; then
        printf 'bind /lib /glibc/lib\nbind /usr/lib64 /glibc/lib\n'
    fi
    printf 'group ltp-musl-probe /musl/ltp/testcases/bin %s\ngroup ltp-glibc-probe /glibc/ltp/testcases/bin %s\n' \
        "$budget" "$budget"
} >"$plan"
cp "$plan" "$directory/boot-plan.probe"
bash scripts/build.sh "$arch" release "$features"
cp "$kernel" "$directory/$kernel.probe"
sha256sum "$kernel" "$asset" "$original" "$image" "$directory/boot-plan.probe" "$directory/boot-plan.original" >"$directory/inputs.sha256"
{ "qemu-system-$arch" --version; rustc +nightly-2025-05-20 --version; } >"$directory/versions.log"
before=$(sha256sum "$image" | cut -d' ' -f1)
status=0
env DISK="$image" INITRD= QEMU_DISK_READONLY=1 timeout --foreground --kill-after=2s 120s bash scripts/run.sh "$arch" >"$directory/serial.log" 2>&1 || status=$?
after=$(sha256sum "$image" | cut -d' ' -f1)
python3 scripts/report-ltp-probe.py "$directory" "$status" "$before" "$after" "$arch" "$compressed_sha"
cleanup
trap - EXIT
make all
echo "LTP SMALL-PROBE OBSERVATIONS COMPLETE ($directory; no LTP/platform pass claim)"
