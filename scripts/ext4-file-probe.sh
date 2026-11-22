#!/usr/bin/env bash
# The focused probe of the files of a file system of ext4.
#
# The script runs the kernel with the "ext4-file-probe" feature. The kernel
# takes the block device of the platform over, looks a path up in the file
# system that the device holds and reads a regular file of it through the
# generic reader of the format.
#
# The image of the file system is a file of our own that the script creates in
# the log directory with the tools of the image. It is never mounted: the
# files are put into it with debugfs, which edits the image as a plain file.
# The image is attached with a read only backend, so the guest cannot change
# it even by accident, and the script compares the digest of the image before
# and after the run.
#
# The script judges the run with the checker of the report. The checker
# compares the bytes that the kernel read with the file that the host put
# into the image and with the file that debugfs takes out of the image again.
# The checker is the only place that knows what the image holds: the parser of
# the kernel is not written for the names of this image.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs

image=${EXT4_FILE_IMAGE:-logs/ext4-file-probe-disk.img}
image_log=logs/ext4-file-probe-image.txt
memory=${MEMORY:-1G}
# The size of the image in blocks of 4096 bytes.
blocks=${EXT4_FILE_BLOCKS:-16384}

# The image is a file of our own inside of the log directory. The path is
# resolved before it is used, so that neither a `..` nor a link can lead out
# of the log directory, and a file that exists is never written and never
# formatted.
logs_root=$(realpath logs)
image_dir=$(realpath -m "$(dirname "$image")")
image="$image_dir/$(basename "$image")"
case "$image" in
    "$logs_root"/*) ;;
    *)
        echo "The image has to be inside of the log directory: $image" >&2
        exit 2
        ;;
esac
if [[ -e "$image" || -L "$image" ]]; then
    echo "The image exists and is never overwritten: $image" >&2
    exit 2
fi

echo "== the image of the file system =="
dd if=/dev/zero of="$image" bs=4096 count="$blocks" status=none
echo "command: mke2fs -t ext4 -b 4096 -F -L gensokyo $image $blocks"
mke2fs -t ext4 -b 4096 -F -L gensokyo "$image" "$blocks" >logs/ext4-file-probe-mkfs.log 2>&1

echo "== the content of the image =="
mkdir -p logs/ext4-file-probe-content
# The file is longer than twelve kibibytes and its last block is not full.
# The bytes of the file depend on their position, so that a reader that
# reads the wrong block or the wrong offset is caught.
size=${EXT4_FILE_SIZE:-13568}
LC_ALL=C awk -v size="$size" 'BEGIN {
    for (i = 0; i < size; i++) {
        printf "%c", (i % 251) + int(i / 251) % 251 + 1
    }
}' >logs/ext4-file-probe-content/data.bin
case "${EXT4_FILE_SPARSE:-0}" in
    0) ;;
    1)
        python3 - <<'PY'
from pathlib import Path
path = Path('logs/ext4-file-probe-content/data.bin')
data = bytearray(path.read_bytes())
assert len(data) > 3 * 4096
data[4096:8192] = bytes(4096)
path.write_bytes(data)
PY
        ;;
    *) echo 'EXT4_FILE_SPARSE must be 0 or 1' >&2; exit 2 ;;
esac
# An empty file, so that a read of a file without bytes is exercised.
: >logs/ext4-file-probe-content/empty.bin
echo "the size of the file: $(stat -c %s logs/ext4-file-probe-content/data.bin) byte(s)"
echo "the size of the empty file: $(stat -c %s logs/ext4-file-probe-content/empty.bin) byte(s)"

# The root directory has to hold more than one block, so that the reader has
# to walk more than one block of the data of a directory. Every entry holds a
# name of twelve bytes, so a block holds about two hundred of them. The
# entries hold a small file, so that the population of the image stays quick.
entries=${EXT4_FILE_ROOT_ENTRIES:-500}
printf 'hello from the ext4 file probe\n' >logs/ext4-file-probe-content/hello.txt
{
    for number in $(seq 1 "$entries"); do
        printf 'write logs/ext4-file-probe-content/hello.txt /entry-%06d\n' "$number"
    done
    echo "mkdir /subdir"
    echo "mkdir /subdir/nested"
    echo "write logs/ext4-file-probe-content/data.bin /subdir/data.bin"
    echo "write logs/ext4-file-probe-content/data.bin /subdir/nested/inner.bin"
    echo "write logs/ext4-file-probe-content/empty.bin /subdir/empty.bin"
    echo "symlink /subdir/link data.bin"
} >logs/ext4-file-probe-commands.txt
echo "the commands of the population: $(wc -l <logs/ext4-file-probe-commands.txt) line(s)"
debugfs -w -f logs/ext4-file-probe-commands.txt "$image" >logs/ext4-file-probe-debugfs.log 2>&1
debugfs -R 'stat /subdir/data.bin' "$image" >logs/ext4-file-probe-stat.log 2>&1
if [[ "${EXT4_FILE_SPARSE:-0}" == 1 ]]; then
    # Require an actual hole, not just physically allocated zero data.
    python3 - <<'PY'
from pathlib import Path
import re
text = Path('logs/ext4-file-probe-stat.log').read_text().split('EXTENTS:', 1)[1]
ranges = [(int(a), int(b or a)) for a, b in re.findall(r'\((\d+)(?:-(\d+))?\):', text)]
assert ranges and any(a == 0 for a, _ in ranges)
assert not any(a <= 1 <= b for a, b in ranges)
assert any(b >= 2 for _, b in ranges)
PY
fi

# The file that debugfs takes out of the image again, so that the checker can
# compare the bytes of the disk with the bytes that the host wrote.
debugfs -R "dump /subdir/data.bin logs/ext4-file-probe-dump.bin" "$image" \
    >logs/ext4-file-probe-dump.log 2>&1

{
    echo "sha256_before: $(sha256sum "$image" | cut -d' ' -f1)"
    echo "size: $(stat -c %s "$image")"
    echo "path: $image"
    echo "content: logs/ext4-file-probe-content/data.bin"
    echo "content_size: $(stat -c %s logs/ext4-file-probe-content/data.bin)"
    echo "content_sha256: $(sha256sum logs/ext4-file-probe-content/data.bin | cut -d' ' -f1)"
    echo "dump: logs/ext4-file-probe-dump.bin"
    echo "dump_size: $(stat -c %s logs/ext4-file-probe-dump.bin)"
    echo "sparse_fixture: ${EXT4_FILE_SPARSE:-0}"
} >"$image_log"
dumpe2fs -h "$image" 2>/dev/null | awk -F: '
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
' >>"$image_log"
cat "$image_log"

export RUSTUP_TOOLCHAIN=nightly-2025-05-20

echo "== the gates of the default build =="
make check

echo "== the lint of the code with the feature 'ext4-file-probe' =="
cargo clippy --config config/cargo.toml --offline --locked \
    --target riscv64imac-unknown-none-elf --features ext4-file-probe -- -D warnings

echo "== the kernel with the feature 'ext4-file-probe' =="
bash scripts/build.sh riscv64 release ext4-file-probe

echo "== the run with the image of the file system =="
log=logs/ext4-file-probe-run.log
status=0
env DISK="$image" timeout --foreground --kill-after=2s 60s \
    bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
echo "run status=$status log=$log"
grep -a -E "QEMU command:" "$log" || true
if [[ "$status" != 0 ]]; then
    echo "the probe run did not finish normally (status=$status)" >&2
    tail -30 "$log" >&2
    exit "$status"
fi

echo "== the checker of the report =="
python3 scripts/check-ext4-file-probe.py "$log" "$image_log"

echo "== the image after the run =="
after=$(sha256sum "$image" | cut -d' ' -f1)
before=$(grep '^sha256_before:' "$image_log" | cut -d' ' -f2)
if [[ "$before" != "$after" ]]; then
    echo "the image changed during the run: $before -> $after" >&2
    exit 1
fi
echo "the image did not change: $after"

echo "== the default kernel of both architectures =="
make all

echo "EXT4 FILE PROBE OK"
