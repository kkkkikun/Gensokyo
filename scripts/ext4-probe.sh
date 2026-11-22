#!/usr/bin/env bash
# The focused probe of the format of ext4.
#
# The script runs the kernel with the "ext4-probe" feature. The kernel takes
# the block device of the platform over, reads the superblock of the file
# system that the device holds, finds the inode of the root directory and
# prints the entries of that directory.
#
# The image of the file system is a file of our own that the script creates in
# the log directory with the tools of the image. It is never mounted: the
# entries are put into it with debugfs, which edits the image as a plain file.
# The image is attached with a read only backend, so the guest cannot change
# it even by accident, and the script compares the digest of the image before
# and after the run.
#
# The script judges the run with the checker of the report. The checker
# compares the entries that the kernel printed with the enumeration of the
# same image that debugfs makes, and it compares the values of the superblock
# that the kernel printed with the values that dumpe2fs reports. The names of
# the entries are not written into the parser of the kernel: the checker is
# the only place that knows what the image holds.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs

image=${EXT4_IMAGE:-logs/ext4-probe-disk.img}
image_log=logs/ext4-probe-image.txt
memory=${MEMORY:-1G}
# The size of the image in blocks of 4096 bytes.
blocks=${EXT4_BLOCKS:-16384}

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
mke2fs -t ext4 -b 4096 -F -L gensokyo "$image" "$blocks" >logs/ext4-probe-mkfs.log 2>&1

echo "== the content of the image =="
mkdir -p logs/ext4-probe-content
printf 'hello from the ext4 probe\n' >logs/ext4-probe-content/hello.txt
# The root directory has to hold more than one block, so that the reader has
# to walk more than one block of the data of a directory. Every entry holds a
# name of twelve bytes, so a block holds about two hundred of them.
entries=${EXT4_ROOT_ENTRIES:-500}
{
    echo "mkdir /subdir"
    echo "write logs/ext4-probe-content/hello.txt /hello.txt"
    for number in $(seq 1 "$entries"); do
        printf 'write logs/ext4-probe-content/hello.txt /entry-%06d\n' "$number"
    done
} >logs/ext4-probe-commands.txt
echo "the commands of the population: $(wc -l <logs/ext4-probe-commands.txt) line(s)"
debugfs -w -f logs/ext4-probe-commands.txt "$image" >logs/ext4-probe-debugfs.log 2>&1

{
    echo "sha256_before: $(sha256sum "$image" | cut -d' ' -f1)"
    echo "size: $(stat -c %s "$image")"
    echo "path: $image"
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
# The enumeration of the root directory, as the tool of the image makes it.
debugfs -R "ls -l /" "$image" 2>/dev/null | awk '
    { name = $NF; if (name == "" || name == "." || name == "..") next; print "root_entry: " name }
' >>"$image_log"
cat "$image_log"

echo "== the bytes of the superblock =="
# The raw bytes of the superblock, so that the offsets of the parser of
# the kernel can be compared with the bytes of the disk.
od -An -tx1 -j 1024 -N 128 "$image" | tee logs/ext4-probe-superblock.hex

echo "== the header of the format in the image =="
# The header of the format is the one of e2fsprogs. The script prints the
# lines of the structures that the parser of the kernel uses, so that the
# offsets of the parser can be compared with the source of the format.
header=""
candidates=(
    /usr/include/ext2fs/ext2_fs.h
    /usr/include/ext2fs/ext2_ext_attr.h
    /usr/include/ext4/ext4.h
    /usr/include/linux/ext4.h
    /usr/src/linux-headers-*/include/linux/ext4.h
    /usr/src/kernels/*/include/linux/ext4.h
)
{
    echo "e2fsprogs: $(mke2fs -V 2>&1 | head -1)"
    echo "== the candidates of the header of the format =="
    for candidate in "${candidates[@]}"; do
        if [ -f "$candidate" ]; then
            echo "found: $candidate ($(wc -l <"$candidate") line(s))"
            if [ -z "$header" ]; then
                header=$candidate
            fi
        else
            echo "missing: $candidate"
        fi
    done
    echo "header: ${header:-not found}"
    if [ -n "$header" ]; then
        echo "== the first lines of the header =="
        head -20 "$header"
        echo "== the fields of the superblock that the parser uses =="
        grep -n -E "s_inodes_count|s_blocks_count_lo|s_first_data_block|s_log_block_size|s_blocks_per_group|s_inodes_per_group|s_magic|s_state|s_inode_size|s_feature_compat|s_feature_incompat|s_feature_ro_compat|s_desc_size|s_blocks_count_hi" "$header" | head -30 || true
        echo "== the fields of the group descriptor and of the inode =="
        grep -n -E "bg_inode_table|i_mode|i_size_lo|i_flags|i_block\[|i_size_high" "$header" | head -30 || true
        echo "== the structure of the superblock =="
        grep -n -A 60 "struct ext4_super_block {" "$header" | head -70 || true
    fi
} >logs/ext4-probe-header.txt
head -60 logs/ext4-probe-header.txt

export RUSTUP_TOOLCHAIN=nightly-2025-05-20

echo "== the gates of the default build =="
make check

echo "== the lint of the code with the feature 'ext4-probe' =="
cargo clippy --config config/cargo.toml --offline --locked \
    --target riscv64imac-unknown-none-elf --features ext4-probe -- -D warnings

echo "== the kernel with the feature 'ext4-probe' =="
bash scripts/build.sh riscv64 release ext4-probe

echo "== the run with the image of the file system =="
log=logs/ext4-probe-run.log
status=0
env DISK="$image" timeout --foreground --kill-after=2s 30s \
    bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
echo "run status=$status log=$log"
grep -a -E "QEMU command:" "$log" || true
if [[ "$status" != 0 ]]; then
    echo "the probe run did not finish normally (status=$status)" >&2
    tail -30 "$log" >&2
    exit "$status"
fi

echo "== the checker of the report =="
python3 scripts/check-ext4-probe.py "$log" "$image_log"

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

echo "EXT4 PROBE OK"
