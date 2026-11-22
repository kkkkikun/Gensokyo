#!/usr/bin/env bash
# Run the six official basic programs from a disk and judge them with the
# unmodified upstream checkers, and freeze the whole stage in one source
# archive.
#
# The programs are the real programs of the upstream suite, built once with
# the upstream rules and the adapted C options. Every program gets a file
# system of ext4 of its own: the program is put at the same path in a fresh
# image, the bytes of the image are compared with the bytes of the program,
# and the kernel reads the program from the disk and runs it. The runs have no
# initrd: the kernel never falls back to one.
#
# The kernel does not know the names of the programs: it reads one fixed path
# and runs whatever it finds there. The names are the names of the upstream
# suite and they are used by the script and by the upstream checker only.
#
# Each program runs in its own boot: this stage shows that the kernel can
# load and run a program from a disk, not that one system session can run
# many programs.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs

artifact_root=tests-artifacts/official-basic
checker_dir=$artifact_root/basic/user/src/oscomp
programs=${*:-${PROGRAMS:-"write getpid uname brk gettimeofday sleep"}}
blocks=${DISK_ELF_BLOCKS:-4096}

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

# Build a file system of ext4 that holds the program at the path.
make_image() {
    local program=$1
    local elf=$2
    local image=$3
    dd if=/dev/zero of="$image" bs=4096 count="$blocks" status=none
    echo "command: mke2fs -t ext4 -b 4096 -F -L gensokyo $image $blocks"
    mke2fs -t ext4 -b 4096 -F -L gensokyo "$image" "$blocks" \
        >"logs/official-disk-$program-mkfs.log" 2>&1
    echo "command: debugfs -w -R \"write $elf /init\" $image"
    debugfs -w -R "write $elf /init" "$image" \
        >"logs/official-disk-$program-debugfs.log" 2>&1
    echo "command: debugfs -R \"dump /init logs/official-disk-$program-dump.bin\" $image"
    debugfs -R "dump /init logs/official-disk-$program-dump.bin" "$image" \
        >"logs/official-disk-$program-dump.log" 2>&1
    # The bytes of the disk have to be the bytes of the program.
    cmp "logs/official-disk-$program-dump.bin" "$elf"
    local elf_digest dump_digest
    elf_digest=$(sha256sum "$elf" | cut -d' ' -f1)
    dump_digest=$(sha256sum "logs/official-disk-$program-dump.bin" | cut -d' ' -f1)
    if [[ "$elf_digest" != "$dump_digest" ]]; then
        echo "FAIL: the bytes of the disk and the bytes of the program differ" >&2
        exit 1
    fi
    echo "the bytes of the disk are the bytes of the program: $elf_digest"
}

# Check the run of a program that has to succeed.
check_run() {
    local program=$1
    local log=$2
    grep -Fq 'Gensokyo: disk elf: the program was read:' "$log"
    grep -Fq 'Gensokyo: user elf: the image is valid' "$log"
    grep -Fq 'Gensokyo: disk elf program result: Exited(0)' "$log"
    grep -Fq 'Gensokyo: user elf: live processes after the run: 0' "$log"
    grep -Fq 'Gensokyo: boot ok' "$log"
    if grep -Fq 'Gensokyo: PANIC:' "$log"; then
        echo "FAIL: the kernel panicked during the run of $program" >&2
        exit 1
    fi
    if grep -Fq 'Gensokyo: TRAP ' "$log"; then
        echo "FAIL: the kernel took a fatal exception during the run of $program" >&2
        exit 1
    fi
    local free_before free_after
    free_before=$(sed -n 's/.*free frames before=\([0-9]*\) after=\([0-9]*\).*/\1/p' "$log" | tail -1)
    free_after=$(sed -n 's/.*free frames before=\([0-9]*\) after=\([0-9]*\).*/\2/p' "$log" | tail -1)
    echo "free frames before=$free_before after=$free_after"
    if [[ -z "$free_before" || "$free_before" != "$free_after" ]]; then
        echo "FAIL: the frames of the program were not all given back" >&2
        exit 1
    fi
}

echo "== the official programs =="
# Only the adapted variant is built: the exact upstream rules were built and
# judged earlier and they are not repeated here.
VARIANTS=adapted bash scripts/official-basic.sh $programs

export RUSTUP_TOOLCHAIN=nightly-2025-05-20

echo "== the gates of the default build =="
make check

echo "== the lints of the features of this stage =="
for feature in ext4-probe ext4-file-probe disk-elf; do
    echo "-- the feature $feature --"
    cargo clippy --config config/cargo.toml --offline --locked \
        --target riscv64imac-unknown-none-elf --features "$feature" -- -D warnings
done

echo "== the kernel with the feature 'disk-elf' =="
bash scripts/build.sh riscv64 release disk-elf

for program in $programs; do
    elf=$artifact_root/out/$program-adapted.elf
    if [[ ! -f "$elf" ]]; then
        echo "missing the built image: $elf" >&2
        exit 2
    fi
    echo "== the program $program from a disk =="
    image=$(resolve_image "logs/official-disk-$program.img")
    make_image "$program" "$elf" "$image"
    log=logs/official-disk-$program-run.log
    status=0
    env DISK="$image" timeout --foreground --kill-after=2s 30s \
        bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
    echo "run status=$status log=$log"
    grep -a -E "QEMU command:" "$log" || true
    if [[ "$status" != 0 ]]; then
        echo "the run of $program did not finish normally (status=$status)" >&2
        tail -30 "$log" >&2
        exit "$status"
    fi
    check_run "$program" "$log"
    python3 scripts/official-check.py "$log" "$checker_dir" "$program"
    after=$(sha256sum "$image" | cut -d' ' -f1)
    echo "the image after the run: $after"
    if [[ "$program" == "getpid" ]]; then
        kernel_pid=$(sed -n 's/^Gensokyo: user elf: the program runs as pid=\([0-9]*\) .*/\1/p' "$log" | head -1)
        program_pid=$(sed -n 's/^pid = \([0-9]*\)$/\1/p' "$log" | head -1)
        echo "kernel pid=$kernel_pid program pid=$program_pid"
        if [[ -z "$kernel_pid" || "$kernel_pid" != "$program_pid" ]]; then
            echo "FAIL: the kernel and the program disagree about the process identifier" >&2
            exit 1
        fi
    fi
done

echo "== the negative cases =="
# The negative cases run once, with the same kernel and with disks of their
# own. They are control runs: they show that the kernel refuses a disk
# without a program and a program that is not an ELF image, and that it
# refuses them before the user mode, without a panic and with a boot that
# finishes.
echo "-- a file system without the program --"
missing_image=$(resolve_image logs/official-disk-missing.img)
dd if=/dev/zero of="$missing_image" bs=4096 count="$blocks" status=none
mke2fs -t ext4 -b 4096 -F -L gensokyo "$missing_image" "$blocks" \
    >logs/official-disk-missing-mkfs.log 2>&1
missing_log=logs/official-disk-missing-run.log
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
grep -Fq 'Gensokyo: boot ok' "$missing_log"
grep -Fq 'Gensokyo: shutdown' "$missing_log"
for forbidden in 'Gensokyo: PANIC:' 'Gensokyo: TRAP ' 'Gensokyo: user elf: the image is valid' \
    'disk elf program result' 'the program runs as pid=' 'user mode returned' 'START test_'; do
    if grep -Fq "$forbidden" "$missing_log"; then
        echo "FAIL: the run of the missing program shows $forbidden" >&2
        exit 1
    fi
done
echo "the missing program was refused, the user mode was not entered and the boot finished"

echo "-- a program that is not an ELF image --"
plain_image=$(resolve_image logs/official-disk-plain.img)
dd if=/dev/zero of="$plain_image" bs=4096 count="$blocks" status=none
mke2fs -t ext4 -b 4096 -F -L gensokyo "$plain_image" "$blocks" \
    >logs/official-disk-plain-mkfs.log 2>&1
printf 'this is not an ELF image\n' >logs/official-disk-plain.txt
debugfs -w -R "write logs/official-disk-plain.txt /init" "$plain_image" \
    >logs/official-disk-plain-debugfs.log 2>&1
plain_log=logs/official-disk-plain-run.log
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
grep -Fq 'Gensokyo: boot ok' "$plain_log"
grep -Fq 'Gensokyo: shutdown' "$plain_log"
for forbidden in 'Gensokyo: PANIC:' 'Gensokyo: TRAP ' 'Gensokyo: user elf: the image is valid' \
    'disk elf program result' 'the program runs as pid=' 'user mode returned' 'START test_'; do
    if grep -Fq "$forbidden" "$plain_log"; then
        echo "FAIL: the run of the plain file shows $forbidden" >&2
        exit 1
    fi
done
echo "the image that is not an ELF was refused, the user mode was not entered and the boot finished"

echo "== the initrd regression of the six programs =="
bash scripts/official-run.sh $programs

echo "== the smoke of the machine =="
make smoke

echo "== the default kernel of both architectures =="
make all

echo "OFFICIAL DISK OK"
