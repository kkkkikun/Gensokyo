#!/usr/bin/env bash
# Single-boot LoongArch64 disk-suite check: real PCIe virtio-blk ext4 media,
# core-timer watchdog preemption (TCFG/ECFG.TI/TICLR/PRMD.PIE), illegal &
# malformed ELFs, and self-adapted LoongArch64 basic programs judged by the
# unmodified upstream checkers (including fstat via SYS_statx = 291).
set -euo pipefail
cd "$(dirname "$0")/.."
programs=(write getpid uname brk gettimeofday sleep fstat)
artifact=tests-artifacts/official-basic
mkdir -p logs
directory=$(mktemp -d logs/la-disk-suite.XXXXXXXX)
chmod 755 "$directory"
image="$PWD/$directory/suite.img"

bash scripts/la-basic-build.sh "$directory/bin" "${programs[@]}" >"$directory/program-build.log" 2>&1
bash scripts/build.sh loongarch64 release disk-suite

dd if=/dev/zero of="$image" bs=4096 count=8192 status=none
mke2fs -t ext4 -b 4096 -F "$image" 8192 >"$directory/mkfs.log" 2>&1
printf '\177ELFmalformed\n' >"$directory/rejected.elf"

assemble_bin() {
    local asm_src=$1 out_bin=$2
    local obj="$directory/$(basename "$out_bin").o"
    loongarch64-linux-gnu-as -mabi=lp64d -o "$obj" - <<<"$asm_src"
    loongarch64-linux-gnu-objcopy -O binary -j .text "$obj" "$out_bin"
}

printf '\0\0\0\0' >"$directory/fault.bin"
assemble_bin $'.text\n1: b 1b\n' "$directory/spinning.bin"
assemble_bin $'.text\n  move $sp, $zero\n1: b 1b\n' "$directory/zero-sp.bin"
assemble_bin $'.text\n  addi.d $sp, $sp, -16\n  li.d $t0, 60\n  st.d $t0, $sp, 0\n  st.d $zero, $sp, 8\n  move $a0, $sp\n  move $a1, $zero\n  li.d $a7, 101\n  syscall 0\n1: b 1b\n' "$directory/long-sleep.bin"

python3 - "$directory/bin/write.elf" "$directory" <<'PY'
from pathlib import Path
import struct
import sys

base = bytearray(Path(sys.argv[1]).read_bytes())
out_dir = Path(sys.argv[2])
entry, phoff = struct.unpack_from('<QQ', base, 24)
phentsize, phnum = struct.unpack_from('<HH', base, 54)
for index in range(phnum):
    kind, flags, offset, vaddr, _, filesz, _, _ = struct.unpack_from('<IIQQQQQQ', base, phoff + index * phentsize)
    if kind == 1 and flags & 1 and vaddr <= entry and entry + 64 <= vaddr + filesz:
        start = offset + entry - vaddr
        break
else:
    raise RuntimeError('entry is not inside an executable file-backed segment')

for name, bin_name in [
    ('fault.elf', 'fault.bin'),
    ('spinning.elf', 'spinning.bin'),
    ('zero-sp.elf', 'zero-sp.bin'),
    ('long-sleep.elf', 'long-sleep.bin'),
]:
    payload = (out_dir / bin_name).read_bytes()
    patched = bytearray(base)
    patched[start:start + len(payload)] = payload
    (out_dir / name).write_bytes(patched)
PY

loongarch64-linux-gnu-objdump -d "$directory/spinning.elf" >"$directory/spinning.disassembly"
loongarch64-linux-gnu-objdump -d "$directory/zero-sp.elf" >"$directory/zero-sp.disassembly"
loongarch64-linux-gnu-objdump -d "$directory/long-sleep.elf" >"$directory/long-sleep.disassembly"
printf 'ordinary data, not executable\n' >"$directory/plain.txt"
: >"$directory/empty"
{
    echo 'mkdir /musl'
    echo 'mkdir /musl/basic'
    echo "write $directory/rejected.elf /musl/basic/rejected"
    echo "write $directory/fault.elf /musl/basic/faulted"
    echo "write $directory/spinning.elf /musl/basic/spinning"
    echo "write $directory/zero-sp.elf /musl/basic/zero-sp"
    echo "write $directory/long-sleep.elf /musl/basic/long-sleep"
    echo "write $directory/bin/text.txt /musl/basic/text.txt"
    echo "write $directory/plain.txt /musl/basic/plain.txt"
    echo "write $directory/empty /musl/basic/empty"
    for program in "${programs[@]}"; do
        echo "write $directory/bin/$program.elf /musl/basic/$program"
    done
} >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
before=$(sha256sum "$image" | cut -d' ' -f1)
sha256sum kernel-la "$image" "$directory/bin/"*.elf "$directory/"*.elf >"$directory/inputs.sha256"
log="$directory/serial.log"
status=0
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 45s \
    bash scripts/run.sh loongarch64 >"$log" 2>&1 || status=$?
echo "LA64 disk suite boot status=$status log=$log"
[[ "$status" == 0 ]] || { tail -35 "$log"; exit 1; }
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-disk-suite.py --arch loongarch64 "$log" "$artifact/basic/user/src/oscomp" "${programs[@]}"

for mode in no-disk bad-filesystem; do
    bad_log="$directory/$mode.log"
    if [[ "$mode" == no-disk ]]; then disk=; else
        disk="$PWD/$directory/bad.img"
        dd if=/dev/zero of="$disk" bs=4096 count=32 status=none
    fi
    env DISK="$disk" INITRD= timeout --foreground --kill-after=2s 15s \
        bash scripts/run.sh loongarch64 >"$bad_log" 2>&1
    grep -Fq 'Gensokyo: disk suite unavailable:' "$bad_log"
    grep -Fq 'Gensokyo: boot ok (arch=loongarch64)' "$bad_log"
    grep -Fq 'Gensokyo: shutdown' "$bad_log"
    if grep -Eq 'Gensokyo: (PANIC:|TRAP |disk suite begin:)' "$bad_log"; then exit 1; fi
done
echo "LA64 DISK SUITE OK ($directory)"
