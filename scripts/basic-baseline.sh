#!/usr/bin/env bash
# Execute the fixed 32-case source set plus execve's auxiliary ELF in one
# configured group. Failures are baseline data, not a reason to stop judging
# later cases. This is not a full contest image or a platform score.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/basic-baseline.XXXXXXXX)
chmod 755 "$directory"
selected=$(python3 scripts/regression.py --group all --list)
read -ra programs <<<"$selected"
[[ "${#programs[@]}" == 32 ]]
VARIANTS=adapted bash scripts/official-basic.sh "${programs[@]}" test_echo >"$directory/program-build.log" 2>&1
make all
image="$PWD/$directory/basic.img"
dd if=/dev/zero of="$image" bs=4096 count=8192 status=none
mke2fs -t ext4 -b 4096 -F "$image" 8192 >"$directory/mkfs.log" 2>&1
{
    echo 'mkdir /musl'
    echo 'mkdir /musl/basic'
    echo 'mkdir /musl/basic/mnt'
    echo 'write tests-artifacts/official-basic/basic/user/src/oscomp/text.txt /musl/basic/text.txt'
    for program in "${programs[@]}" test_echo; do
        echo "write tests-artifacts/official-basic/out/$program-adapted.elf /musl/basic/$program"
    done
} >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
sha256sum kernel-rv kernel-la "$image" tests-artifacts/official-basic/basic/user/src/oscomp/text.txt tests-artifacts/official-basic/out/*-adapted.elf >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
status=0
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 210s \
    bash scripts/run.sh riscv64 >"$directory/serial.log" 2>&1 || status=$?
echo "BASELINE BOOT status=$status directory=$directory"
[[ "$status" == 0 ]] || { tail -30 "$directory/serial.log"; exit 1; }
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/report-basic-group.py "$directory/serial.log" tests-artifacts/official-basic/basic/user/src/oscomp
