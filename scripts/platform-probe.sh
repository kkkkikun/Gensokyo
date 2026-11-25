#!/usr/bin/env bash
# Audit and boot an unmodified official pre-20250615 filesystem. No
# recompiled replacement ELF, initrd, image repair, privileged mount or write.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs tests-artifacts
directory=$(mktemp -d logs/platform-probe.XXXXXXXX)
runtime_root=${GENSOKYO_PLATFORM_RUNTIME_ROOT:-tests-artifacts}
mkdir -p "$runtime_root"
runtime=$(mktemp -d "$runtime_root/platform-runtime.XXXXXXXX")
chmod 755 "$directory" "$runtime"
cleanup() {
    chmod -R u+w "$runtime" 2>/dev/null || true
    rm -rf -- "$runtime"
}
trap cleanup EXIT
arch=${1:-riscv64}
layout=${2:-raw}
if [[ "$layout" != raw && ! ( "$arch" == loongarch64 && "$layout" == vfat-fixture ) ]]; then
    echo 'Expected a raw disk or a LoongArch vfat-fixture' >&2
    exit 2
fi
case "$arch" in
    riscv64)
        asset=${GENSOKYO_PLATFORM_ASSET:-official-rv.img.xz}
        digest=2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087
        ;;
    loongarch64)
        asset=${GENSOKYO_PLATFORM_ASSET:-official-la.img.xz}
        digest=3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b
        ;;
    *) echo 'Choose riscv64 or loongarch64' >&2; exit 2 ;;
esac
printf '%s  %s\n' "$digest" "$asset" | sha256sum -c - >"$directory/asset-check.log"
xz --robot --list "$asset" >"$directory/xz-info.tsv"
python3 - "$directory/xz-info.tsv" <<'PY'
from pathlib import Path
import sys
rows=[line.split('\t') for line in Path(sys.argv[1]).read_text().splitlines()]
files=[row for row in rows if row[0]=='file']
assert len(files)==1 and 0<int(files[0][4])<=8*1024**3, rows
print('Official raw image bytes:',files[0][4])
PY
image="$(cd "$runtime" && pwd)/official-$arch.img"
xz --decompress --stdout "$asset" >"$image"
chmod 444 "$image"
make all
{
    "qemu-system-$arch" --version
    rustc +nightly-2025-05-20 --version
    xz --version
} >"$directory/versions.log"
dumpe2fs -h "$image" >"$directory/superblock.log" 2>&1
debugfs -R 'ls -l /' "$image" >"$directory/root.log" 2>&1
for flavor in musl glibc; do
    debugfs -R "ls -l /$flavor/basic" "$image" >"$directory/$flavor-basic.log" 2>&1
    debugfs -R "stat /$flavor/basic" "$image" >"$directory/$flavor-directory.log" 2>&1
    for program in write getpid uname brk gettimeofday sleep; do
        destination="$directory/$flavor-$program.elf"
        debugfs -R "dump /$flavor/basic/$program $destination" "$image" >"$directory/$flavor-$program.dump.log" 2>&1
        if [[ -s "$destination" ]]; then
            status=0
            "${arch}-linux-gnu-readelf" -h -l -A "$destination" >"$directory/$flavor-$program.readelf.log" 2>&1 || status=$?
            echo "$status" >"$directory/$flavor-$program.readelf.status"
            sha256sum "$destination" >>"$directory/elf-inputs.sha256"
        fi
    done
done
sha256sum kernel-rv kernel-la "$asset" "$image" >"$directory/inputs.sha256"
boot_disk=$image
if [[ "$layout" == vfat-fixture ]]; then
    # Separate disk artifact: byte-identical official ext4 in slot 1 and
    # original test FAT32 data in slot 2. Never write into the release image.
    boot_disk="$runtime/partitioned-la.img"
    python3 scripts/make-vfat-fixture.py "$image" "$boot_disk" >"$directory/partitions.log"
    chmod 444 "$boot_disk"
    root_bytes=$(stat -c %s "$image")
    embedded_digest=$(dd if="$boot_disk" bs=1M skip=1 iflag=count_bytes count="$root_bytes" status=none | sha256sum | cut -d' ' -f1)
    root_digest=$(sha256sum "$image" | cut -d' ' -f1)
    [[ "$embedded_digest" == "$root_digest" ]]
    printf '%s\n' "$embedded_digest" >"$directory/embedded-root.sha256"
    sha256sum "$boot_disk" >>"$directory/inputs.sha256"
fi
before=$(sha256sum "$boot_disk" | cut -d' ' -f1)
set +e
env DISK="$boot_disk" INITRD= QEMU_CONTEST_DEVICES=1 QEMU_DISK_READONLY=1 \
    timeout --foreground --kill-after=2s 400s bash scripts/run.sh "$arch" 2>&1 | tee "$directory/serial.log"
pipeline_status=("${PIPESTATUS[@]}")
set -e
status=${pipeline_status[0]}
if [[ "${pipeline_status[1]}" != 0 ]]; then status=${pipeline_status[1]}; fi
after=$(sha256sum "$boot_disk" | cut -d' ' -f1)
python3 scripts/report-platform-probe.py "$directory" "$status" "$before" "$after" "$arch" "$digest" "$layout"
echo "OFFICIAL PLATFORM OBSERVATION COMPLETE ($directory; upstream verdicts not yet applied)"
