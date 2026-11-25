#!/usr/bin/env bash
# Stage 2 LoongArch64 PCIe ECAM, VirtIO-PCI block driver, and read-only ext4 probe suite.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs

python3 scripts/check-la-pci-probe.py --selftest

work_dir=$(mktemp -d logs/la-pci.XXXXXXXX)
chmod 755 "$work_dir"
export RUSTUP_TOOLCHAIN=nightly-2025-05-20

echo "== dump QEMU loongarch64 virt DTBs =="
fixture="$PWD/$work_dir/block-fixture.img"
python3 - "$fixture" <<'PY'
import sys
with open(sys.argv[1], "wb") as f:
    for sector in range(64):
        f.write(bytes(((sector * 7 + off * 31) % 255) + 1 for off in range(512)))
PY
fixture2="$PWD/$work_dir/block-fixture-second.img"
cp -- "$fixture" "$fixture2"
fixture_sha=$(sha256sum "$fixture" | cut -d' ' -f1)
fixture2_sha=$(sha256sum "$fixture2" | cut -d' ' -f1)

dump_dtb() {
    local name=$1
    shift
    local dtb="$work_dir/$name.dtb"
    local dts="$work_dir/$name.dts"
    timeout --foreground --kill-after=2s 30s \
        qemu-system-loongarch64 -machine "virt,dumpdtb=$dtb" -display none "$@" \
        >"$work_dir/$name-dtb.log" 2>&1
    [[ -f "$dtb" ]] || { echo "missing dumped DTB: $dtb" >&2; exit 1; }
    echo "dtb $name bytes=$(stat -c %s "$dtb")"
    if command -v dtc >/dev/null 2>&1; then
        dtc -I dtb -O dts -o "$dts" "$dtb" 2>"$work_dir/$name-dtc.err" || true
        grep -A 18 -E 'pcie@|compatible = "pci-host-ecam-generic"' "$dts" || true
    else
        grep -a -o -E 'pcie@[0-9a-f]+|pci-host-ecam-generic|dma-coherent' "$dtb" | sort -u || true
    fi
}
dump_dtb without-disk -m 1G -smp 1 -nic none
dump_dtb with-contest-devices -m 1G -smp 1 \
    -drive "file=$fixture,if=none,format=raw,id=x0,readonly=on" \
    -device virtio-blk-pci,drive=x0 \
    -device virtio-net-pci,netdev=net0 -netdev user,id=net0 -rtc base=utc

echo "== LoongArch64 virtio-probe (zero virtio-drivers dependency) =="
bash scripts/build.sh loongarch64 release virtio-probe
! grep -q virtio_drivers kernel-la

run_virtio() {
    local name=$1
    local mode=$2
    shift 2
    local log="$work_dir/virtio-$name.log"
    env "$@" timeout --foreground --kill-after=2s 30s \
        bash scripts/run.sh loongarch64 >"$log" 2>&1
    python3 scripts/check-la-pci-probe.py "$log" "$mode"
}
run_virtio without-disk without-disk DISK= QEMU_CONTEST_DEVICES=0
run_virtio with-disk with-disk DISK="$fixture" QEMU_CONTEST_DEVICES=0
run_virtio contest-devices contest-devices DISK="$fixture" QEMU_CONTEST_DEVICES=1

echo "== LoongArch64 block-probe =="
bash scripts/build.sh loongarch64 release block-probe
grep -q virtio_drivers kernel-la

run_block() {
    local name=$1
    local mode=$2
    shift 2
    local log="$work_dir/block-$name.log"
    env "$@" timeout --foreground --kill-after=2s 30s \
        bash scripts/run.sh loongarch64 >"$log" 2>&1
    python3 scripts/check-block-probe.py "$log" "$mode" "$fixture" loongarch64
    if [[ "$mode" == "with-disk" || "$mode" == "budget" ]]; then
        python3 scripts/check-la-pci-probe.py "$log" block-location
    fi
}
run_block with-disk with-disk DISK="$fixture" QEMU_CONTEST_DEVICES=0
run_block without-disk without-disk DISK= QEMU_CONTEST_DEVICES=0
run_block contest-devices with-disk DISK="$fixture" QEMU_CONTEST_DEVICES=1

echo "== LoongArch64 negative two-disk check =="
multi_log="$work_dir/block-multi-disk.log"
multi_status=0
timeout --foreground --kill-after=2s 30s qemu-system-loongarch64 \
    -machine virt -kernel kernel-la -m 1G -smp 1 -nographic -no-reboot -nic none \
    -drive "file=$fixture,if=none,format=raw,id=d0,readonly=on" -device virtio-blk-pci,drive=d0 \
    -drive "file=$fixture2,if=none,format=raw,id=d1,readonly=on" -device virtio-blk-pci,drive=d1 \
    >"$multi_log" 2>&1 || multi_status=$?
if [[ "$multi_status" != 0 && "$multi_status" != 1 ]]; then
    tail -30 "$multi_log" >&2
    exit 1
fi
python3 scripts/check-la-pci-probe.py "$multi_log" multi-disk
[[ "$(sha256sum "$fixture" | cut -d' ' -f1)" == "$fixture_sha" ]]
[[ "$(sha256sum "$fixture2" | cut -d' ' -f1)" == "$fixture2_sha" ]]

echo "== LoongArch64 block-budget & block-timeout =="
bash scripts/build.sh loongarch64 release block-budget
run_block budget budget DISK="$fixture" QEMU_CONTEST_DEVICES=0

bash scripts/build.sh loongarch64 release block-timeout
timeout_log="$work_dir/block-timeout.log"
env DISK="$fixture" QEMU_CONTEST_DEVICES=0 timeout --foreground --kill-after=2s 30s \
    bash scripts/run.sh loongarch64 >"$timeout_log" 2>&1
python3 scripts/check-block-probe.py "$timeout_log" timeout "$fixture" loongarch64
python3 scripts/check-la-pci-probe.py "$timeout_log" block-location

echo "== LoongArch64 ext4-probe =="
ext4_img="$PWD/$work_dir/ext4-root.img"
ext4_meta="$work_dir/ext4-root.meta"
dd if=/dev/zero of="$ext4_img" bs=4096 count=16384 status=none
mke2fs -t ext4 -b 4096 -F -L gensokyo "$ext4_img" 16384 >"$work_dir/ext4-mkfs.log" 2>&1
mkdir -p "$work_dir/content"
printf 'hello from la64 ext4 probe\n' >"$work_dir/content/hello.txt"
{
    echo "mkdir /subdir"
    echo "write $work_dir/content/hello.txt /hello.txt"
    for n in $(seq 1 500); do
        printf 'write %s /entry-%06d\n' "$work_dir/content/hello.txt" "$n"
    done
} >"$work_dir/ext4-debugfs.commands"
debugfs -w -f "$work_dir/ext4-debugfs.commands" "$ext4_img" >"$work_dir/ext4-debugfs.log" 2>&1
ext4_sha=$(sha256sum "$ext4_img" | cut -d' ' -f1)
{
    echo "sha256_before: $ext4_sha"
    echo "size: $(stat -c %s "$ext4_img")"
    echo "path: $ext4_img"
} >"$ext4_meta"
dumpe2fs -h "$ext4_img" 2>/dev/null | awk -F: '
    /^Block size:/ { gsub(/[ \t]+/, "", $2); print "block_size: " $2 }
    /^Inode size:/ { gsub(/[ \t]+/, "", $2); print "inode_size: " $2 }
    /^Block count:/ { gsub(/[ \t]+/, "", $2); print "blocks_count: " $2 }
    /^Inode count:/ { gsub(/[ \t]+/, "", $2); print "inodes_count: " $2 }
    /^Blocks per group:/ { gsub(/[ \t]+/, "", $2); print "blocks_per_group: " $2 }
    /^Inodes per group:/ { gsub(/[ \t]+/, "", $2); print "inodes_per_group: " $2 }
    /^Group descriptor size:/ { gsub(/[ \t]+/, "", $2); print "desc_size: " $2 }
    /^Filesystem state:/ { gsub(/[ \t]+/, "", $2); print "state: " $2 }
    /^Filesystem features:/ { sub(/^[ \t]+/, "", $2); print "features: " $2 }
    /^Filesystem magic number:/ { gsub(/[ \t]+/, "", $2); print "magic: " $2 }
' >>"$ext4_meta"
debugfs -R "ls -l /" "$ext4_img" 2>/dev/null | awk '
    { name = $NF; if (name == "" || name == "." || name == "..") next; print "root_entry: " name }
' >>"$ext4_meta"

bash scripts/build.sh loongarch64 release ext4-probe
ext4_log="$work_dir/ext4-probe.log"
env DISK="$ext4_img" QEMU_CONTEST_DEVICES=1 timeout --foreground --kill-after=2s 30s \
    bash scripts/run.sh loongarch64 >"$ext4_log" 2>&1
python3 scripts/check-ext4-probe.py "$ext4_log" "$ext4_meta"
[[ "$(sha256sum "$ext4_img" | cut -d' ' -f1)" == "$ext4_sha" ]]

echo "== LoongArch64 ext4-file-probe (dense & sparse) =="
bash scripts/build.sh loongarch64 release ext4-file-probe
for sparse in 0 1; do
    label=dense
    if [[ "$sparse" == 1 ]]; then label=sparse; fi
    img="$PWD/$work_dir/ext4-file-$label.img"
    meta="$work_dir/ext4-file-$label.meta"
    fcontent="$work_dir/content/data-$label.bin"
    fdump="$work_dir/content/dump-$label.bin"
    empty_file="$work_dir/content/empty.bin"
    : >"$empty_file"
    python3 - "$fcontent" "$sparse" <<'PY'
from pathlib import Path
import sys
out = Path(sys.argv[1])
sparse = int(sys.argv[2])
size = 13568
buf = bytearray(((i % 251) + (i // 251) % 251 + 1) & 0xff for i in range(size))
if sparse:
    buf[4096:8192] = bytes(4096)
out.write_bytes(buf)
PY
    dd if=/dev/zero of="$img" bs=4096 count=16384 status=none
    mke2fs -t ext4 -b 4096 -F -L gensokyo "$img" 16384 >"$work_dir/ext4-file-$label-mkfs.log" 2>&1
    {
        for n in $(seq 1 500); do
            printf 'write %s /entry-%06d\n' "$work_dir/content/hello.txt" "$n"
        done
        echo "mkdir /subdir"
        echo "mkdir /subdir/nested"
        echo "write $fcontent /subdir/data.bin"
        echo "write $fcontent /subdir/nested/inner.bin"
        echo "write $empty_file /subdir/empty.bin"
        echo "symlink /subdir/link data.bin"
    } >"$work_dir/ext4-file-$label-debugfs.commands"
    debugfs -w -f "$work_dir/ext4-file-$label-debugfs.commands" "$img" >"$work_dir/ext4-file-$label-debugfs.log" 2>&1
    debugfs -R "stat /subdir/data.bin" "$img" >"$work_dir/ext4-file-$label-stat.log" 2>&1
    if [[ "$sparse" == 1 ]]; then
        python3 - "$work_dir/ext4-file-$label-stat.log" <<'PY'
from pathlib import Path
import re, sys
text = Path(sys.argv[1]).read_text().split("EXTENTS:", 1)[1]
ranges = [(int(a), int(b or a)) for a, b in re.findall(r"\((\d+)(?:-(\d+))?\):", text)]
assert ranges and any(a == 0 for a, _ in ranges)
assert not any(a <= 1 <= b for a, b in ranges)
assert any(b >= 2 for _, b in ranges)
PY
    fi
    debugfs -R "dump /subdir/data.bin $fdump" "$img" >"$work_dir/ext4-file-$label-dump.log" 2>&1
    sha=$(sha256sum "$img" | cut -d' ' -f1)
    {
        echo "sha256_before: $sha"
        echo "size: $(stat -c %s "$img")"
        echo "path: $img"
        echo "content: $fcontent"
        echo "content_size: $(stat -c %s "$fcontent")"
        echo "content_sha256: $(sha256sum "$fcontent" | cut -d' ' -f1)"
        echo "dump: $fdump"
        echo "dump_size: $(stat -c %s "$fdump")"
        echo "sparse_fixture: $sparse"
    } >"$meta"
    dumpe2fs -h "$img" 2>/dev/null | awk -F: '
        /^Block size:/ { gsub(/[ \t]+/, "", $2); print "block_size: " $2 }
        /^Inode size:/ { gsub(/[ \t]+/, "", $2); print "inode_size: " $2 }
        /^Block count:/ { gsub(/[ \t]+/, "", $2); print "blocks_count: " $2 }
        /^Inode count:/ { gsub(/[ \t]+/, "", $2); print "inodes_count: " $2 }
        /^Blocks per group:/ { gsub(/[ \t]+/, "", $2); print "blocks_per_group: " $2 }
        /^Inodes per group:/ { gsub(/[ \t]+/, "", $2); print "inodes_per_group: " $2 }
        /^Group descriptor size:/ { gsub(/[ \t]+/, "", $2); print "desc_size: " $2 }
        /^Filesystem state:/ { gsub(/[ \t]+/, "", $2); print "state: " $2 }
        /^Filesystem features:/ { sub(/^[ \t]+/, "", $2); print "features: " $2 }
        /^Filesystem magic number:/ { gsub(/[ \t]+/, "", $2); print "magic: " $2 }
    ' >>"$meta"
    run_log="$work_dir/ext4-file-$label-run.log"
    env DISK="$img" QEMU_CONTEST_DEVICES=1 timeout --foreground --kill-after=2s 60s \
        bash scripts/run.sh loongarch64 >"$run_log" 2>&1
    python3 scripts/check-ext4-file-probe.py "$run_log" "$meta"
    [[ "$(sha256sum "$img" | cut -d' ' -f1)" == "$sha" ]]
done

make all
echo "LA PCI PROBE OK ($work_dir)"
