#!/usr/bin/env bash
# Early mechanism discovery: untouched release ELFs on a documented subset FS.
# This is not the platform's whole LTP environment or an LTP pass classifier.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs tests-artifacts
directory=$(mktemp -d logs/ltp-probe.XXXXXXXX)
runtime=$(mktemp -d tests-artifacts/ltp-runtime.XXXXXXXX)
chmod 755 "$directory" "$runtime"
profile=${1:-core}
python3 scripts/ltp-profile.py "$profile" "$directory/selection.json" >"$directory/programs.txt"
mapfile -t programs <"$directory/programs.txt"
asset=${GENSOKYO_PLATFORM_ASSET:-official-rv.img.xz}
printf '%s  %s\n' 2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087 "$asset" | sha256sum -c - >"$directory/asset-check.log"
original="$PWD/$runtime/original.img"
xz --decompress --stdout "$asset" >"$original"
printf '%s  %s\n' 95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8 "$original" | sha256sum -c - >"$directory/raw-check.log"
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
        riscv64-linux-gnu-readelf -h -l -A "$destination" >"$directory/$flavor-$name.readelf.log"
    done
done
[[ -s "$directory/elf-inputs.sha256" ]] || { echo 'No selected original LTP ELF found; inspect inventory'; exit 2; }
# The raw image has libc directories below /musl and /glibc, but no root /lib.
# Build an explicit probe runtime directory. Preserve glibc bytes and expose
# the original musl libc under the PT_INTERP spelling, without changing any ELF.
# This is a documented fixture adaptation, not a claim about platform setup.
cp -a "$tree/glibc/lib" "$tree/lib"
cp "$tree/musl/lib/libc.so" "$tree/lib/ld-musl-riscv64.so.1"
printf 'derived /lib from original /glibc/lib; /lib/ld-musl-riscv64.so.1 is byte copy of original /musl/lib/libc.so\n' >"$directory/runtime-adaptation.txt"
find "$tree" -type f -print0 | sort -z | xargs -0 sha256sum >"$directory/runtime-files.sha256"
find "$tree" -type l -printf '%p -> %l\n' >"$directory/runtime-symlinks.txt"
image="$PWD/$runtime/subset.img"
dd if=/dev/zero of="$image" bs=1M count=128 status=none
mke2fs -t ext4 -b 4096 -F -d "$tree" "$image" >"$directory/mkfs.log" 2>&1
cp config/boot-plan.conf "$directory/boot-plan.original"
restore_plan() { cp "$directory/boot-plan.original" config/boot-plan.conf; }
trap restore_plan EXIT
printf 'group ltp-musl-probe /musl/ltp/testcases/bin 5\ngroup ltp-glibc-probe /glibc/ltp/testcases/bin 5\n' >config/boot-plan.conf
cp config/boot-plan.conf "$directory/boot-plan.probe"
bash scripts/build.sh riscv64 release contest
cp kernel-rv "$directory/kernel-rv.probe"
sha256sum kernel-rv "$image" "$directory/boot-plan.probe" "$directory/boot-plan.original" >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
status=0
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 120s bash scripts/run.sh riscv64 >"$directory/serial.log" 2>&1 || status=$?
after=$(sha256sum "$image" | cut -d' ' -f1)
python3 scripts/report-ltp-probe.py "$directory" "$status" "$before" "$after"
restore_plan
trap - EXIT
make all
echo "LTP SMALL-PROBE OBSERVATIONS COMPLETE ($directory; no LTP/platform pass claim)"
