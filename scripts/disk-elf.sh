#!/usr/bin/env bash
# Run an official basic program from a disk and judge it with the unmodified
# upstream checker.
#
# The program is the real program of the upstream suite, built with the
# upstream rules. It is put into a fresh file system of ext4 with debugfs and
# the kernel reads it from the disk through the generic reader of the format.
# The run has no initrd: the kernel never falls back to one.
#
# The script also runs the program from the initrd with the same loader, so
# that the regression of the initrd path is part of the same evidence.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs

artifact_root=tests-artifacts/official-basic
checker_dir=$artifact_root/basic/user/src/oscomp
program=${PROGRAM:-write}
elf=$artifact_root/out/$program-adapted.elf
image=logs/disk-elf-disk.img
image_log=logs/disk-elf-image.txt

# The image is a file of our own inside of the log directory. The path is
# resolved before it is used, so that neither a `..` nor a link can lead out
# of the log directory, and a file that exists is never written and never
# formatted.
logs_root=$(realpath logs)
resolve_image() {
    local target=$1
    local directory
    directory=$(realpath -m "$(dirname "$target")")
    target="$directory/$(basename "$target")"
    case "$target" in
        "$logs_root"/*) ;;
        *)
            echo "The image has to be inside of the log directory: $target" >&2
            exit 2
            ;;
    esac
    if [[ -e "$target" || -L "$target" ]]; then
        echo "The image exists and is never overwritten: $target" >&2
        exit 2
    fi
    printf '%s' "$target"
}

echo "== the official program =="
bash scripts/official-basic.sh "$program"
if [[ ! -f "$elf" ]]; then
    echo "missing the built image: $elf" >&2
    exit 2
fi

echo "== the image of the file system =="
image=$(resolve_image "$image")
blocks=${DISK_ELF_BLOCKS:-16384}
dd if=/dev/zero of="$image" bs=4096 count="$blocks" status=none
echo "command: mke2fs -t ext4 -b 4096 -F -L gensokyo $image $blocks"
mke2fs -t ext4 -b 4096 -F -L gensokyo "$image" "$blocks" >logs/disk-elf-mkfs.log 2>&1
echo "command: debugfs -w -R \"write $elf /init\" $image"
debugfs -w -R "write $elf /init" "$image" >logs/disk-elf-debugfs.log 2>&1
echo "command: debugfs -R \"dump /init logs/disk-elf-init.bin\" $image"
debugfs -R "dump /init logs/disk-elf-init.bin" "$image" >logs/disk-elf-dump.log 2>&1
# The bytes of the disk have to be the bytes of the program.
cmp logs/disk-elf-init.bin "$elf"
echo "the bytes of the disk are the bytes of the program"

{
    echo "sha256_before: $(sha256sum "$image" | cut -d' ' -f1)"
    echo "path: $image"
    echo "elf: $elf"
    echo "elf_sha256: $(sha256sum "$elf" | cut -d' ' -f1)"
    echo "elf_size: $(stat -c %s "$elf")"
    echo "dump_sha256: $(sha256sum logs/disk-elf-init.bin | cut -d' ' -f1)"
} >"$image_log"
dumpe2fs -h "$image" 2>/dev/null | awk -F: '
    /^Block size:/ { gsub(/[ \t]+/, "", $2); print "block_size: " $2 }
    /^Inode size:/ { gsub(/[ \t]+/, "", $2); print "inode_size: " $2 }
    /^Block count:/ { gsub(/[ \t]+/, "", $2); print "blocks_count: " $2 }
    /^Inode count:/ { gsub(/[ \t]+/, "", $2); print "inodes_count: " $2 }
    /^Filesystem state:/ { gsub(/[ \t]+/, "", $2); print "state: " $2 }
    /^Filesystem features:/ { sub(/^[ \t]+/, "", $2); print "features: " $2 }
' >>"$image_log"
cat "$image_log"

export RUSTUP_TOOLCHAIN=nightly-2025-05-20

echo "== the gates of the default build =="
make check

echo "== the lint of the code with the feature 'disk-elf' =="
cargo clippy --config config/cargo.toml --offline --locked \
    --target riscv64imac-unknown-none-elf --features disk-elf -- -D warnings

echo "== the kernel with the feature 'disk-elf' =="
bash scripts/build.sh riscv64 release disk-elf

echo "== the run from the disk =="
log=logs/disk-elf-run.log
status=0
env DISK="$image" timeout --foreground --kill-after=2s 30s \
    bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
echo "run status=$status log=$log"
grep -a -E "QEMU command:" "$log" || true
if [[ "$status" != 0 ]]; then
    echo "the run did not finish normally (status=$status)" >&2
    tail -30 "$log" >&2
    exit "$status"
fi

echo "== the kernel side evidence =="
grep -Fq 'Gensokyo: disk elf: the program was read:' "$log"
grep -Fq 'Gensokyo: user elf: the image is valid' "$log"
grep -Fq 'Gensokyo: disk elf program result: Exited(0)' "$log"
grep -Fq 'Gensokyo: user elf: live processes after the run: 0' "$log"
if grep -Fq 'Gensokyo: PANIC:' "$log"; then
    echo "the kernel panicked during the run" >&2
    exit 1
fi
if grep -Fq 'Gensokyo: TRAP ' "$log"; then
    echo "the kernel took a fatal exception during the run" >&2
    exit 1
fi
# The frames of the program have to be back in the pool after the run.
free_before=$(sed -n 's/.*free frames before=\([0-9]*\) after=\([0-9]*\).*/\1/p' "$log" | tail -1)
free_after=$(sed -n 's/.*free frames before=\([0-9]*\) after=\([0-9]*\).*/\2/p' "$log" | tail -1)
echo "free frames before=$free_before after=$free_after"
if [[ -z "$free_before" || "$free_before" != "$free_after" ]]; then
    echo "FAIL: the frames of the program were not all given back" >&2
    exit 1
fi
echo "the program exited with code 0, no process is left and every frame is back"

echo "== the upstream checker =="
python3 scripts/official-check.py "$log" "$checker_dir" "$program"

echo "== the image after the run =="
after=$(sha256sum "$image" | cut -d' ' -f1)
before=$(grep '^sha256_before:' "$image_log" | cut -d' ' -f2)
if [[ "$before" != "$after" ]]; then
    echo "the image changed during the run: $before -> $after" >&2
    exit 1
fi
echo "the image did not change: $after"

echo "== the negative cases =="
# The negative cases are control runs of the same kernel with disks of their
# own. They are not the official program and they are not judged by the
# upstream checker: they show that a disk without a program and a program
# that is not an ELF image are refused before the user mode is entered.
echo "-- a file system without the program --"
missing_image=$(resolve_image logs/disk-elf-missing.img)
dd if=/dev/zero of="$missing_image" bs=4096 count="$blocks" status=none
mke2fs -t ext4 -b 4096 -F -L gensokyo "$missing_image" "$blocks" \
    >logs/disk-elf-missing-mkfs.log 2>&1
missing_log=logs/disk-elf-missing-run.log
status=0
env DISK="$missing_image" timeout --foreground --kill-after=2s 30s \
    bash scripts/run.sh riscv64 >"$missing_log" 2>&1 || status=$?
echo "run status=$status log=$missing_log"
if [[ "$status" != 0 ]]; then
    echo "the negative run did not finish normally (status=$status)" >&2
    tail -20 "$missing_log" >&2
    exit "$status"
fi
grep -Fq 'Gensokyo: disk elf: the path /init was refused' "$missing_log"
grep -Fq 'Gensokyo: disk elf: the program was not loaded' "$missing_log"
if grep -Fq 'Gensokyo: user elf: the image is valid' "$missing_log"; then
    echo "FAIL: the kernel entered the user mode without a program" >&2
    exit 1
fi
if grep -Fq 'disk elf program result' "$missing_log"; then
    echo "FAIL: the kernel reported a result of a program that does not exist" >&2
    exit 1
fi
echo "the missing program was refused and the user mode was not entered"

echo "-- a program that is not an ELF image --"
plain_image=$(resolve_image logs/disk-elf-plain.img)
dd if=/dev/zero of="$plain_image" bs=4096 count="$blocks" status=none
mke2fs -t ext4 -b 4096 -F -L gensokyo "$plain_image" "$blocks" \
    >logs/disk-elf-plain-mkfs.log 2>&1
printf 'this is not an ELF image\n' >logs/disk-elf-plain.txt
debugfs -w -R "write logs/disk-elf-plain.txt /init" "$plain_image" \
    >logs/disk-elf-plain-debugfs.log 2>&1
plain_log=logs/disk-elf-plain-run.log
status=0
env DISK="$plain_image" timeout --foreground --kill-after=2s 30s \
    bash scripts/run.sh riscv64 >"$plain_log" 2>&1 || status=$?
echo "run status=$status log=$plain_log"
if [[ "$status" != 0 ]]; then
    echo "the negative run did not finish normally (status=$status)" >&2
    tail -20 "$plain_log" >&2
    exit "$status"
fi
grep -Fq 'Gensokyo: user elf: the image was rejected' "$plain_log"
grep -Fq 'Gensokyo: disk elf: the program was not loaded' "$plain_log"
if grep -Fq 'Gensokyo: user elf: the image is valid' "$plain_log"; then
    echo "FAIL: the kernel entered the user mode with an image that is not an ELF" >&2
    exit 1
fi
if grep -Fq 'disk elf program result' "$plain_log"; then
    echo "FAIL: the kernel reported a result of a program that is not an ELF" >&2
    exit 1
fi
echo "the image that is not an ELF was refused and the user mode was not entered"

echo "== the regression of the initrd loader =="
bash scripts/build.sh riscv64 release user-elf
initrd_log=logs/disk-elf-initrd-regression.log
status=0
INITRD="$PWD/$elf" timeout --foreground --kill-after=2s 30s \
    bash scripts/run.sh riscv64 >"$initrd_log" 2>&1 || status=$?
echo "run status=$status log=$initrd_log"
if [[ "$status" != 0 ]]; then
    echo "the initrd run did not finish normally (status=$status)" >&2
    tail -30 "$initrd_log" >&2
    exit "$status"
fi
grep -Fq 'Gensokyo: user elf program result: Exited(0)' "$initrd_log"
python3 scripts/official-check.py "$initrd_log" "$checker_dir" "$program"
echo "the program still runs from the initrd with the same loader"

echo "== the default kernel of both architectures =="
make all

echo "DISK ELF OK"
